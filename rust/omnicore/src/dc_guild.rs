//! Discord servers: what the gateway says about them (names, icons, channels, roles), which
//! of their text channels become chats, and mentions both ways (`<@id>` ↔ "@Name").

use std::collections::HashMap;

use serde_json::Value;

/// Discord's epoch (snowflakes count from it).
const EPOCH_MS: i64 = 1_420_070_400_000;
const ADMINISTRATOR: u64 = 1 << 3;
const VIEW_CHANNEL: u64 = 1 << 10;

/// Text channels shown as chats: text (0) and announcement (5).
pub(crate) fn is_text(kind: i64) -> bool {
    kind == 0 || kind == 5
}

#[derive(Clone, Default, Debug)]
pub(crate) struct Guild {
    pub name: String,
    pub icon: String,
    pub owner: String,
    /// Role ID → its name, permissions, colour and rank. The @everyone role has the server's ID.
    pub roles: HashMap<String, Role>,
    /// The user's roles here (None: not known, every channel is taken as visible).
    pub my_roles: Option<Vec<String>>,
    /// The server's own default: 0 every message, 1 mentions only.
    pub default_level: i64,
    /// The user's notification settings for this server (`user_guild_settings`).
    pub notif: Notif,
    pub suppress_everyone: bool,
    pub suppress_roles: bool,
    /// Per channel (or category) overrides.
    pub overrides: HashMap<String, Notif>,
    /// The user turned this server's phone notifications off (`mobile_push: false`).
    pub no_push: bool,
    /// When the user joined, as a snowflake: a channel without a read state counts as read up
    /// to there (as Discord does), 0 when not known.
    pub joined: u64,
}

/// A notification setting: Discord's level (0 all messages, 1 mentions only, 2 nothing,
/// 3 as the level above) and until when it is muted (0 not muted, -1 for good).
#[derive(Clone, Debug)]
pub(crate) struct Notif {
    pub level: i64,
    pub muted_until: i64,
}

impl Default for Notif {
    fn default() -> Self {
        Self { level: 3, muted_until: 0 }
    }
}

impl Notif {
    fn of(v: &Value) -> Self {
        let muted_until = if v["muted"].as_bool() == Some(true) {
            match v.pointer("/mute_config/end_time").and_then(Value::as_str) {
                Some(t) => crate::dc::parse_time(t).unwrap_or(-1),
                None => -1,
            }
        } else {
            0
        };
        Self { level: v["message_notifications"].as_i64().unwrap_or(3), muted_until }
    }

    /// What an update says; what it leaves out stays.
    fn update(&mut self, v: &Value) {
        let new = Self::of(v);
        if v.get("message_notifications").is_some() {
            self.level = new.level;
        }
        if v.get("muted").is_some() {
            self.muted_until = new.muted_until;
        }
    }

    fn muted(&self, now: i64) -> bool {
        self.muted_until < 0 || self.muted_until > now
    }
}

/// What a server message is to the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Interest {
    /// Nothing: shown in its chat, the chat doesn't move up.
    Quiet,
    /// For the user (named, a reply to them, one of their roles, @everyone let through):
    /// the chat moves up, counts it, notifies.
    Mention,
    /// A channel the user follows for every message (set so in Discord): like a group.
    All,
}

#[derive(Clone, Default, Debug)]
pub(crate) struct Role {
    pub name: String,
    pub perms: u64,
    /// 0xRRGGBB, 0 for none.
    pub color: u32,
    pub position: i64,
}

#[derive(Clone, Default, Debug)]
pub(crate) struct Chan {
    pub guild: String,
    pub name: String,
    pub kind: i64,
    pub last: u64,
    /// The category (or, for a thread, the channel) it is in.
    pub parent: String,
    /// Its place in the server's list.
    pub position: i64,
    /// (ID, type 0 role / 1 member, allow, deny).
    pub overwrites: Vec<(String, i64, u64, u64)>,
}

#[derive(Default)]
pub(crate) struct Guilds {
    pub guilds: HashMap<String, Guild>,
    pub chans: HashMap<String, Chan>,
    /// Channel → the last message the user read (Discord's read state).
    pub read: HashMap<String, u64>,
    /// Channel → unread mentions, as Discord counted them.
    pub mention_counts: HashMap<String, i64>,
    /// Server → its place in the user's own server list (Discord's folders, top to bottom).
    pub order: HashMap<String, i64>,
}

/// The servers in the order the user arranged them on Discord, from the user's settings
/// (`user_settings_proto`, base64): field 14 holds the folders, each listing its servers;
/// a server outside any folder is a folder of its own. None when the settings have no folders.
pub(crate) fn guild_order(settings: &[u8]) -> Option<Vec<String>> {
    let folders = proto_fields(settings).into_iter().filter(|(f, _)| *f == 14).filter_map(|(_, v)| v).last()?;
    let mut ids = Vec::new();
    for (field, folder) in proto_fields(folders) {
        if field != 1 {
            continue;
        }
        for (f, list) in proto_fields(folder.unwrap_or_default()) {
            if f == 1 {
                // Packed fixed64 server IDs.
                ids.extend(list.unwrap_or_default().chunks_exact(8).map(|b| u64::from_le_bytes(b.try_into().unwrap()).to_string()));
            }
        }
    }
    Some(ids)
}

/// A protobuf message's fields: (number, bytes for a length-delimited one). Stops at the first
/// malformed field (what came before is kept).
fn proto_fields(mut b: &[u8]) -> Vec<(u64, Option<&[u8]>)> {
    fn varint(b: &mut &[u8]) -> Option<u64> {
        let mut v = 0u64;
        for i in 0..10 {
            let (&x, rest) = b.split_first()?;
            *b = rest;
            v |= ((x & 0x7f) as u64) << (7 * i);
            if x & 0x80 == 0 {
                return Some(v);
            }
        }
        None
    }
    let mut out = Vec::new();
    while !b.is_empty() {
        let Some(key) = varint(&mut b) else { break };
        let field = key >> 3;
        match key & 7 {
            0 => {
                if varint(&mut b).is_none() {
                    break;
                }
                out.push((field, None));
            }
            1 | 5 => {
                let n = if key & 7 == 1 { 8 } else { 4 };
                if b.len() < n {
                    break;
                }
                b = &b[n..];
                out.push((field, None));
            }
            2 => {
                let Some(n) = varint(&mut b).map(|n| n as usize).filter(|n| *n <= b.len()) else { break };
                out.push((field, Some(&b[..n])));
                b = &b[n..];
            }
            _ => break,
        }
    }
    out
}

pub(crate) fn snowflake(v: &Value) -> u64 {
    match v {
        Value::String(s) => s.parse().unwrap_or(0),
        Value::Number(n) => n.as_u64().unwrap_or(0),
        _ => 0,
    }
}

pub(crate) fn snowflake_ms(id: u64) -> i64 {
    (id >> 22) as i64 + EPOCH_MS
}

fn perms(v: &Value) -> u64 {
    snowflake(v)
}

/// A field of a server as the user's READY sends it: in `properties` (newer gateway) or on
/// the server itself.
/// A role as READY, GUILD_CREATE and GUILD_ROLE_* events send it: its ID and what is kept.
pub(crate) fn role_of(r: &Value) -> Option<(String, Role)> {
    let role = Role {
        name: r["name"].as_str().unwrap_or_default().to_string(),
        perms: perms(&r["permissions"]),
        color: r["color"].as_u64().unwrap_or(0) as u32,
        position: r["position"].as_i64().unwrap_or(0),
    };
    Some((r["id"].as_str()?.to_string(), role))
}

fn gfield<'a>(g: &'a Value, k: &str) -> &'a Value {
    match g.pointer(&format!("/properties/{k}")) {
        Some(v) if !v.is_null() => v,
        _ => &g[k],
    }
}

impl Guilds {
    /// A server from READY or GUILD_CREATE (`members`: the user's own member entry, if any).
    pub fn add_guild(&mut self, g: &Value, my_member: Option<&Value>) {
        let Some(id) = g["id"].as_str() else { return };
        let mut guild = self.guilds.remove(id).unwrap_or_default();
        if let Some(n) = gfield(g, "name").as_str() {
            guild.name = n.to_string();
        }
        if g.get("properties").is_some() || g.get("icon").is_some() {
            guild.icon = gfield(g, "icon").as_str().unwrap_or_default().to_string();
        }
        if let Some(o) = gfield(g, "owner_id").as_str() {
            guild.owner = o.to_string();
        }
        if let Some(n) = gfield(g, "default_message_notifications").as_i64() {
            guild.default_level = n;
        }
        if let Some(ms) = gfield(g, "joined_at").as_str().and_then(crate::dc::parse_time).filter(|ms| *ms > EPOCH_MS) {
            guild.joined = ((ms - EPOCH_MS) as u64) << 22;
        }
        if let Some(roles) = g["roles"].as_array() {
            guild.roles = roles.iter().filter_map(role_of).collect();
        }
        if let Some(m) = my_member {
            guild.my_roles = Some(m["roles"].as_array().map(|r| r.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default());
        }
        self.guilds.insert(id.to_string(), guild);
        for c in g["channels"].as_array().into_iter().flatten() {
            self.add_channel(c, id);
        }
    }

    pub fn add_channel(&mut self, c: &Value, guild: &str) {
        let Some(id) = c["id"].as_str() else { return };
        let guild = c["guild_id"].as_str().unwrap_or(guild);
        let old_last = self.chans.get(id).map(|c| c.last).unwrap_or(0);
        let chan = Chan {
            guild: guild.to_string(),
            name: c["name"].as_str().unwrap_or_default().to_string(),
            kind: c["type"].as_i64().unwrap_or(-1),
            last: snowflake(&c["last_message_id"]).max(old_last),
            parent: c["parent_id"].as_str().unwrap_or_default().to_string(),
            position: c["position"].as_i64().unwrap_or(0),
            overwrites: c["permission_overwrites"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|o| Some((o["id"].as_str()?.to_string(), o["type"].as_i64().unwrap_or(0), perms(&o["allow"]), perms(&o["deny"]))))
                .collect(),
        };
        self.chans.insert(id.to_string(), chan);
    }

    /// READY's `read_state`: a list, or `{entries: [...]}`. Only channels' entries (type 0).
    pub fn add_read_state(&mut self, rs: &Value) -> HashMap<String, i64> {
        let entries = rs.get("entries").unwrap_or(rs);
        let mut mentions = HashMap::new();
        for e in entries.as_array().into_iter().flatten() {
            if e["read_state_type"].as_i64().unwrap_or(0) != 0 {
                continue;
            }
            let Some(id) = e["id"].as_str() else { continue };
            self.read.insert(id.to_string(), snowflake(&e["last_message_id"]));
            mentions.insert(id.to_string(), e["mention_count"].as_i64().unwrap_or(0));
        }
        self.mention_counts = mentions.clone();
        mentions
    }

    /// READY's `user_guild_settings` (a list, or `{entries}`), or one USER_GUILD_SETTINGS_UPDATE.
    /// Returns how many servers had settings.
    pub fn add_settings(&mut self, v: &Value) -> usize {
        let list: Vec<&Value> = match v.get("entries").unwrap_or(v) {
            Value::Array(a) => a.iter().collect(),
            o @ Value::Object(_) => vec![o],
            _ => vec![],
        };
        let mut n = 0;
        for e in list {
            let Some(gid) = e["guild_id"].as_str() else { continue }; // direct messages
            let g = self.guilds.entry(gid.to_string()).or_default();
            g.notif.update(e);
            g.suppress_everyone = e["suppress_everyone"].as_bool().unwrap_or(g.suppress_everyone);
            g.suppress_roles = e["suppress_roles"].as_bool().unwrap_or(g.suppress_roles);
            g.no_push = e["mobile_push"].as_bool().map_or(g.no_push, |on| !on);
            // A list, or a map by channel (as dc_state.rs reads them); none given: as they were.
            match &e["channel_overrides"] {
                Value::Array(a) => g.overrides = a.iter().filter_map(|o| Some((o["channel_id"].as_str()?.to_string(), Notif::of(o)))).collect(),
                Value::Object(m) => g.overrides = m.iter().map(|(id, o)| (o["channel_id"].as_str().unwrap_or(id).to_string(), Notif::of(o))).collect(),
                _ => {}
            }
            n += 1;
        }
        n
    }

    /// The level for a channel: its own override, its category's, the user's for the server,
    /// then the server's default. Also whether the user chose it (an override, or a server
    /// level other than the server's default: Discord keeps the default there too), and
    /// whether the channel, its category or the server is muted.
    pub fn level(&self, channel: &str, guild: &str, now: i64) -> (i64, bool, bool) {
        let Some(g) = self.guilds.get(guild) else { return (1, false, false) };
        let parent = self.chans.get(channel).map(|c| c.parent.clone()).unwrap_or_default();
        // A thread's parent is a channel, whose own parent is the category.
        let grand = self.chans.get(&parent).map(|c| c.parent.clone()).unwrap_or_default();
        let overrides: Vec<&Notif> = [channel, parent.as_str(), grand.as_str()].iter().filter(|c| !c.is_empty()).filter_map(|c| g.overrides.get(*c)).collect();
        let muted = overrides.iter().any(|n| n.muted(now)) || g.notif.muted(now);
        let default = if g.default_level == 0 { 0 } else { 1 };
        if let Some(n) = overrides.iter().find(|n| (0..=2).contains(&n.level)) {
            return (n.level, true, muted);
        }
        if (0..=2).contains(&g.notif.level) {
            return (g.notif.level, g.notif.level != default, muted);
        }
        (default, false, muted)
    }

    /// What a server message is to the user, by Discord's own settings: a mention for them
    /// (unless the server or channel is set to nothing, or @everyone / roles are suppressed),
    /// or every message in a channel they chose to follow (not muted). The server's own
    /// default of "every message" isn't followed: only mentions count there.
    /// Whether a channel itself (or its category) is set to every message, and not muted:
    /// only then do its ordinary messages notify. A whole server set to every message moves
    /// its channels up and counts their messages, but only mentions notify there.
    pub fn channel_follows(&self, channel: &str, now: i64) -> bool {
        let guild = self.chans.get(channel).map(|c| c.guild.clone()).unwrap_or_default();
        let Some(g) = self.guilds.get(&guild) else { return false };
        let parent = self.chans.get(channel).map(|c| c.parent.clone()).unwrap_or_default();
        let grand = self.chans.get(&parent).map(|c| c.parent.clone()).unwrap_or_default();
        let first = [channel, parent.as_str(), grand.as_str()].iter().filter(|c| !c.is_empty()).filter_map(|c| g.overrides.get(*c)).find(|n| (0..=2).contains(&n.level));
        let (_, _, muted) = self.level(channel, &guild, now);
        first.is_some_and(|n| n.level == 0) && !muted
    }

    /// The channel's name and its server's, for the logs.
    pub fn label(&self, channel: &str) -> String {
        let c = self.chans.get(channel);
        let server = c.and_then(|c| self.guilds.get(&c.guild)).map(|g| g.name.as_str()).unwrap_or_default();
        format!("#{} ({server})", c.map(|c| c.name.as_str()).unwrap_or("?"))
    }

    /// Whether the user lets this server notify on their phone.
    pub fn pushes(&self, channel: &str) -> bool {
        let guild = self.chans.get(channel).map(|c| c.guild.as_str()).unwrap_or_default();
        !self.guilds.get(guild).is_some_and(|g| g.no_push)
    }

    pub fn interest(&self, channel: &str, m: &Value, me: &str, now: i64) -> Interest {
        if me.is_empty() || m["author"]["id"].as_str() == Some(me) {
            return Interest::Quiet;
        }
        let guild = m["guild_id"].as_str().map(String::from).or_else(|| self.chans.get(channel).map(|c| c.guild.clone())).unwrap_or_default();
        let (level, chosen, muted) = self.level(channel, &guild, now);
        if level == 2 {
            return Interest::Quiet;
        }
        let g = self.guilds.get(&guild);
        let named = m["mentions"].as_array().into_iter().flatten().any(|u| u["id"].as_str() == Some(me));
        let reply = m.pointer("/referenced_message/author/id").and_then(Value::as_str) == Some(me);
        let mine = g.and_then(|g| g.my_roles.clone()).unwrap_or_default();
        let role = !g.is_some_and(|g| g.suppress_roles)
            && m["mention_roles"].as_array().into_iter().flatten().any(|r| r.as_str().is_some_and(|r| mine.iter().any(|x| x == r)));
        let everyone = !g.is_some_and(|g| g.suppress_everyone) && m["mention_everyone"].as_bool() == Some(true);
        if named || reply || role || everyone {
            Interest::Mention
        } else if level == 0 && chosen && !muted {
            Interest::All
        } else {
            Interest::Quiet
        }
    }

    /// Whether the user can see a channel: the server's roles, then the channel's overwrites.
    pub fn can_view(&self, channel: &str, me: &str) -> bool {
        let Some(c) = self.chans.get(channel) else { return false };
        let Some(g) = self.guilds.get(&c.guild) else { return true };
        let Some(mine) = &g.my_roles else { return true };
        if !me.is_empty() && g.owner == me {
            return true;
        }
        let mut p = g.roles.get(&c.guild).map(|r| r.perms).unwrap_or(0);
        for r in mine {
            p |= g.roles.get(r).map(|r| r.perms).unwrap_or(0);
        }
        if p & ADMINISTRATOR != 0 {
            return true;
        }
        if let Some((_, _, allow, deny)) = c.overwrites.iter().find(|o| o.0 == c.guild) {
            p = (p & !deny) | allow;
        }
        let (mut allow, mut deny) = (0, 0);
        for (id, kind, a, d) in &c.overwrites {
            if *kind == 0 && mine.contains(id) {
                allow |= a;
                deny |= d;
            }
        }
        p = (p & !deny) | allow;
        if let Some((_, _, a, d)) = c.overwrites.iter().find(|o| o.1 == 1 && o.0 == me) {
            p = (p & !d) | a;
        }
        p & VIEW_CHANNEL != 0
    }

    /// The chat's name: "#channel · Server".
    pub fn room_name(&self, channel: &str) -> Option<String> {
        let c = self.chans.get(channel)?;
        let server = self.guilds.get(&c.guild).map(|g| g.name.as_str()).unwrap_or_default();
        Some(if server.is_empty() { format!("#{}", c.name) } else { format!("#{} · {server}", c.name) })
    }

    pub fn icon(&self, guild: &str) -> Option<String> {
        let g = self.guilds.get(guild)?;
        (!g.icon.is_empty()).then(|| format!("https://cdn.discordapp.com/icons/{guild}/{}.png?size=256", g.icon))
    }


    /// The channels to show as chats at the start: text channels the user has opened
    /// (they have a read state), seen and active in the last `days`, newest first, at most
    /// `cap`; those with unread mentions always.
    pub fn pick(&self, me: &str, mentions: &HashMap<String, i64>, now_ms: i64, days: i64, cap: usize) -> Vec<String> {
        let since = now_ms - days * 86_400_000;
        let mut cands: Vec<(&String, &Chan)> = self
            .chans
            .iter()
            .filter(|(id, c)| is_text(c.kind) && self.read.contains_key(*id) && c.last > 0 && self.can_view(id, me))
            .collect();
        cands.sort_by(|a, b| b.1.last.cmp(&a.1.last).then(a.0.cmp(b.0)));
        let mut out: Vec<String> = cands.iter().filter(|(id, _)| mentions.get(*id).copied().unwrap_or(0) > 0).map(|(id, _)| id.to_string()).collect();
        for (id, c) in &cands {
            if out.len() >= cap {
                break;
            }
            if snowflake_ms(c.last) >= since && !out.contains(id) {
                out.push(id.to_string());
            }
        }
        out
    }

    /// Every visible text / announcement channel (of one server, or of all), so the Discord
    /// server rail and channel tree show every server and its categories without waiting for
    /// messages.
    pub fn all_visible(&self, me: &str, guild: Option<&str>) -> Vec<String> {
        self.chans
            .iter()
            .filter(|(id, c)| is_text(c.kind) && guild.is_none_or(|g| c.guild == g) && self.can_view(id, me))
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// The last message read in a channel: Discord's read state, else (never opened) the
    /// moment the user joined its server. None when neither is known.
    pub fn read_or_joined(&self, channel: &str) -> Option<u64> {
        if let Some(r) = self.read.get(channel) {
            return Some(*r);
        }
        let c = self.chans.get(channel)?;
        self.guilds.get(&c.guild).map(|g| g.joined).filter(|j| *j > 0)
    }

    /// Whether a channel has messages the user hasn't read, as Discord's list shows it: not
    /// for a muted channel, category or server (only its mentions show there).
    pub fn has_new(&self, channel: &str, now: i64) -> bool {
        let Some(c) = self.chans.get(channel) else { return false };
        let Some(read) = self.read_or_joined(channel) else { return false };
        if c.last <= read {
            return false;
        }
        let (_, _, muted) = self.level(channel, &c.guild, now);
        !muted
    }
}

/// A person's name as shown in a server: their nickname there first.
pub(crate) fn display(u: &Value, member: Option<&Value>) -> String {
    member
        .and_then(|m| m["nick"].as_str())
        .filter(|s| !s.is_empty())
        .or(u["global_name"].as_str().filter(|s| !s.is_empty()))
        .or(u["username"].as_str())
        .unwrap_or_default()
        .to_string()
}

/// Discord's markup as text: `<@id>` → "@Name", `<@&role>` → "@role", `<#channel>` →
/// "#channel", `<:emoji:id>` → ":emoji:". `lookup('&' | '#', id)` names roles (with their
/// colour) and channels. Also the mentions as the app shows them, coloured: `{t, k, c?}` (the
/// text, its kind user / role / channel / everyone, the role's colour "#rrggbb").
pub(crate) fn render(text: &str, m: &Value, lookup: impl Fn(char, &str) -> Option<(String, u32)>) -> (String, Vec<Value>) {
    let mut names: HashMap<String, String> = HashMap::new();
    for u in m["mentions"].as_array().into_iter().flatten() {
        if let Some(id) = u["id"].as_str() {
            names.insert(id.to_string(), display(u, u.get("member")));
        }
    }
    let mut pills: Vec<Value> = vec![];
    let mut pill = |t: &str, k: &str, color: u32| {
        if pills.iter().any(|p| p["t"] == t) {
            return;
        }
        let mut p = serde_json::json!({ "t": t, "k": k });
        if color != 0 {
            p["c"] = serde_json::json!(format!("#{color:06x}"));
        }
        pills.push(p);
    };
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find('<') {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        let Some(end) = tail.find('>') else {
            out.push_str(tail);
            rest = "";
            break;
        };
        let inner = &tail[1..end];
        let shown = if let Some(id) = inner.strip_prefix("@&") {
            digits(id).then(|| {
                let (name, color) = lookup('&', id).unwrap_or_else(|| ("role".into(), 0));
                let t = format!("@{name}");
                pill(&t, "role", color);
                t
            })
        } else if let Some(id) = inner.strip_prefix("@!").or(inner.strip_prefix('@')) {
            digits(id).then(|| {
                let t = format!("@{}", names.get(id).cloned().filter(|n| !n.is_empty()).unwrap_or_else(|| "someone".into()));
                pill(&t, "user", 0);
                t
            })
        } else if let Some(id) = inner.strip_prefix('#') {
            digits(id).then(|| {
                let t = format!("#{}", lookup('#', id).map(|x| x.0).unwrap_or_else(|| "channel".into()));
                pill(&t, "channel", 0);
                t
            })
        } else if let Some(e) = inner.strip_prefix("a:").or(inner.strip_prefix(':')) {
            e.rsplit_once(':').filter(|(n, id)| !n.is_empty() && digits(id)).map(|(n, _)| format!(":{n}:"))
        } else {
            None
        };
        match shown {
            Some(s) => {
                out.push_str(&s);
                rest = &tail[end + 1..];
            }
            None => {
                out.push('<');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    if m["mention_everyone"].as_bool() == Some(true) {
        for t in ["@everyone", "@here"] {
            if out.contains(t) {
                pill(t, "everyone", 0);
            }
        }
    }
    (out, pills)
}

/// The colour of an author's name: their highest role that has one.
pub(crate) fn name_color(g: &Guild, member_roles: &Value) -> Option<u32> {
    member_roles
        .as_array()?
        .iter()
        .filter_map(|r| g.roles.get(r.as_str()?))
        .filter(|r| r.color != 0)
        .max_by_key(|r| r.position)
        .map(|r| r.color)
}

fn digits(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())
}

/// A Discord user's ID from the app's user ID ("@discord_123:omni.local").
pub(crate) fn id_of_user(uid: &str) -> Option<String> {
    let id = uid.strip_prefix("@discord_")?.split(':').next()?;
    digits(id).then(|| id.to_string())
}

/// "@Name" written by the user, as Discord's `<@id>` (`names`: name → app user ID). Longest
/// names first, and whole names only: "@Kim" doesn't take the start of "@Kimberley", chosen or
/// not.
pub(crate) fn to_wire(text: &str, names: &serde_json::Map<String, Value>) -> String {
    let mut keys: Vec<&String> = names.keys().collect();
    keys.sort_by_key(|k| std::cmp::Reverse(k.chars().count()));
    let mut out = text.to_string();
    for k in keys {
        let Some(id) = names[k].as_str().and_then(id_of_user) else { continue };
        let (at, wire) = (format!("@{k}"), format!("<@{id}>"));
        let mut done = String::with_capacity(out.len());
        let mut rest = out.as_str();
        while let Some(i) = rest.find(&at) {
            let after = &rest[i + at.len()..];
            let whole = !after.chars().next().is_some_and(|c| c.is_alphanumeric() || c == '_');
            done.push_str(&rest[..i]);
            done.push_str(if whole { &wire } else { &at });
            rest = after;
        }
        done.push_str(rest);
        out = done;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ME: &str = "900";
    const DAY: i64 = 86_400_000;

    /// A settings update that names only what changed keeps the rest; overrides come as a list
    /// or as a map by channel.
    #[test]
    fn a_partial_settings_update_keeps_the_rest() {
        let mut g = Guilds::default();
        g.add_settings(&json!([{ "guild_id": "1", "message_notifications": 2, "muted": true, "suppress_everyone": true, "mobile_push": false,
            "channel_overrides": { "10": { "message_notifications": 0, "muted": false } } }]));
        assert_eq!(g.guilds["1"].overrides["10"].level, 0);
        g.add_settings(&json!({ "guild_id": "1", "suppress_roles": true }));
        let s = &g.guilds["1"];
        assert_eq!((s.notif.level, s.notif.muted_until), (2, -1));
        assert!(s.suppress_everyone && s.suppress_roles && s.no_push && s.overrides.contains_key("10"));
        g.add_settings(&json!({ "guild_id": "1", "muted": false, "channel_overrides": [] }));
        let s = &g.guilds["1"];
        assert_eq!((s.notif.level, s.notif.muted_until), (2, 0));
        assert!(s.overrides.is_empty());
    }

    #[test]
    fn servers_in_the_users_order() {
        fn field(n: u8, body: &[u8]) -> Vec<u8> {
            let mut v = vec![(n << 3) | 2, body.len() as u8];
            v.extend_from_slice(body);
            v
        }
        let ids = |l: &[u64]| l.iter().flat_map(|i| i.to_le_bytes()).collect::<Vec<u8>>();
        // A folder of two servers (with its own ID, varint field 2 inside), then one alone.
        let mut f1 = field(1, &ids(&[30, 10]));
        f1.extend([0x12, 0x02, 0x08, 0x05]);
        let f2 = field(1, &ids(&[20]));
        let mut folders = field(1, &f1);
        folders.extend(field(1, &f2));
        // Other settings around it (a varint field, another message) are skipped.
        let mut settings = vec![0x08, 0x01];
        settings.extend(field(13, &[0x08, 0x02]));
        settings.extend(field(14, &folders));
        assert_eq!(guild_order(&settings), Some(vec!["30".into(), "10".into(), "20".into()]));
        assert_eq!(guild_order(&[0x08, 0x01]), None);
        // Cut short: what was read stays, nothing panics.
        assert_eq!(guild_order(&settings[..settings.len() - 3]), None);
    }

    fn id_at(ms: i64) -> u64 {
        ((ms - EPOCH_MS) as u64) << 22
    }

    fn server(now: i64) -> Guilds {
        let mut g = Guilds::default();
        let recent = id_at(now - DAY).to_string();
        let old = id_at(now - 90 * DAY).to_string();
        g.add_guild(
            &json!({
                "id": "1", "properties": { "name": "Café", "icon": "abc", "owner_id": "5" },
                "roles": [{ "id": "1", "name": "@everyone", "permissions": (VIEW_CHANNEL | 2048).to_string() },
                          { "id": "77", "name": "Modo", "permissions": "0" }],
                "channels": [
                    { "id": "10", "type": 0, "name": "général", "last_message_id": recent },
                    { "id": "11", "type": 0, "name": "vieux", "last_message_id": old },
                    { "id": "12", "type": 2, "name": "vocal", "last_message_id": recent },
                    { "id": "13", "type": 0, "name": "jamais-ouvert", "last_message_id": recent },
                    { "id": "14", "type": 5, "name": "annonces", "last_message_id": recent },
                    { "id": "15", "type": 0, "name": "staff", "last_message_id": recent,
                      "permission_overwrites": [{ "id": "1", "type": 0, "allow": "0", "deny": VIEW_CHANNEL.to_string() },
                                                { "id": "77", "type": 0, "allow": VIEW_CHANNEL.to_string(), "deny": "0" }] },
                    { "id": "16", "type": 0, "name": "caché", "last_message_id": recent,
                      "permission_overwrites": [{ "id": "1", "type": 0, "allow": "0", "deny": VIEW_CHANNEL.to_string() }] },
                    { "id": "17", "type": 4, "name": "catégorie" }
                ]
            }),
            Some(&json!({ "user_id": ME, "roles": ["77"] })),
        );
        g
    }

    #[test]
    fn opened_active_visible_text_channels_become_chats() {
        let now = 1_795_000_000_000;
        let mut g = server(now);
        let rs = json!({ "entries": [
            { "id": "10", "last_message_id": "0", "mention_count": 0 },
            { "id": "11", "last_message_id": "0", "mention_count": 0 },
            { "id": "12", "last_message_id": "0" },
            { "id": "14", "last_message_id": "0" },
            { "id": "15", "last_message_id": "0" },
            { "id": "16", "last_message_id": "0" },
            { "id": "1", "read_state_type": 1, "last_message_id": "0" }
        ]});
        let mentions = g.add_read_state(&rs);
        let mut picked = g.pick(ME, &mentions, now, 30, 50);
        picked.sort();
        // Not the old one, the voice channel, the never-opened one, nor the hidden one; the
        // staff channel is visible through the user's role.
        assert_eq!(picked, vec!["10", "14", "15"]);
        // The cap keeps the newest; an unread mention comes in anyway, even old.
        let mentions = HashMap::from([("11".to_string(), 2)]);
        let picked = g.pick(ME, &mentions, now, 30, 1);
        assert_eq!(picked[0], "11");
        assert_eq!(picked.len(), 1);
        assert_eq!(g.room_name("10").as_deref(), Some("#général · Café"));
        assert_eq!(g.icon("1").as_deref(), Some("https://cdn.discordapp.com/icons/1/abc.png?size=256"));
        // Roles unknown: every channel is taken as visible.
        g.guilds.get_mut("1").unwrap().my_roles = None;
        assert!(g.can_view("16", ME));
    }

    #[test]
    fn mentions_are_shown_as_text_and_sent_as_ids() {
        let m = json!({ "mentions": [{ "id": "42", "username": "kim", "global_name": "Kim", "member": { "nick": "Kimi" } },
                                     { "id": "43", "username": "lou" }] });
        let lookup = |k: char, id: &str| match (k, id) {
            ('&', "77") => Some(("Modo".to_string(), 0x1abc9c)),
            ('#', "10") => Some(("général".to_string(), 0)),
            _ => None,
        };
        let (text, pills) = render("<@42> et <@!43>, <@&77> voir <#10> <:pog:123> <a:dance:9> <#99> <@&5> <@42>", &m, lookup);
        assert_eq!(text, "@Kimi et @lou, @Modo voir #général :pog: :dance: #channel @role @Kimi");
        assert_eq!(
            serde_json::Value::Array(pills),
            json!([{ "t": "@Kimi", "k": "user" }, { "t": "@lou", "k": "user" }, { "t": "@Modo", "k": "role", "c": "#1abc9c" },
                   { "t": "#général", "k": "channel" }, { "t": "#channel", "k": "channel" }, { "t": "@role", "k": "role" }])
        );
        assert_eq!(render("a < b > c <@x> <", &m, lookup).0, "a < b > c <@x> <");
        let everyone = json!({ "mention_everyone": true });
        assert_eq!(render("@everyone réunion", &everyone, lookup).1, vec![json!({ "t": "@everyone", "k": "everyone" })]);
        assert!(render("@everyone réunion", &json!({}), lookup).1.is_empty(), "not a mention when Discord didn't let it through");
        let g = Guild {
            roles: HashMap::from([
                ("1".into(), Role { name: "a".into(), perms: 0, color: 0xff0000, position: 1 }),
                ("2".into(), Role { name: "b".into(), perms: 0, color: 0x00ff00, position: 5 }),
                ("3".into(), Role { name: "c".into(), perms: 0, color: 0, position: 9 }),
            ]),
            ..Default::default()
        };
        assert_eq!(name_color(&g, &json!(["1", "2", "3"])), Some(0x00ff00));
        assert_eq!(name_color(&g, &json!(["3"])), None);
        let names = json!({ "Kim": "@discord_42:omni.local", "Kimberley": "@discord_44:omni.local", "Bad": "@whatsapp_1:omni.local" });
        assert_eq!(to_wire("@Kimberley et @Kim, @Bad", names.as_object().unwrap()), "<@44> et <@42>, @Bad");
        assert_eq!(to_wire("@Kimono, @Kimé, @Kim_2, @Kim", names.as_object().unwrap()), "@Kimono, @Kimé, @Kim_2, <@42>");
        assert_eq!(id_of_user("@discord_42:omni.local").as_deref(), Some("42"));
    }

    /// Discord's notification settings decide what concerns the user in a server.
    #[test]
    fn mentions_roles_everyone_and_settings_decide_what_counts() {
        use Interest::*;
        let now = 1_795_000_000_000;
        let mut g = server(now);
        let by = |extra: Value| {
            let mut m = json!({ "author": { "id": "1" }, "guild_id": "1", "channel_id": "10", "mentions": [], "mention_roles": [], "mention_everyone": false });
            for (k, v) in extra.as_object().unwrap() {
                m[k] = v.clone();
            }
            m
        };
        let plain = by(json!({}));
        let named = by(json!({ "mentions": [{ "id": ME }] }));
        let reply = by(json!({ "referenced_message": { "author": { "id": ME } } }));
        let my_role = by(json!({ "mention_roles": ["77"] }));
        let other_role = by(json!({ "mention_roles": ["78"] }));
        let everyone = by(json!({ "mention_everyone": true }));
        let own = json!({ "author": { "id": ME }, "guild_id": "1", "mentions": [{ "id": ME }] });
        let i = |g: &Guilds, m: &Value| g.interest("10", m, ME, now);
        // No settings, the server's default "every message": only mentions count.
        g.guilds.get_mut("1").unwrap().default_level = 0;
        assert_eq!([i(&g, &plain), i(&g, &named), i(&g, &reply), i(&g, &my_role), i(&g, &other_role), i(&g, &everyone), i(&g, &own)],
                   [Quiet, Mention, Mention, Mention, Quiet, Mention, Quiet]);
        // The user suppresses @everyone and role mentions for the server.
        g.add_settings(&json!({ "entries": [{ "guild_id": "1", "message_notifications": 1, "suppress_everyone": true, "suppress_roles": true, "muted": false }] }));
        assert_eq!([i(&g, &named), i(&g, &my_role), i(&g, &everyone)], [Mention, Quiet, Quiet]);
        // Server set to nothing: nothing counts, even a name.
        g.add_settings(&json!([{ "guild_id": "1", "message_notifications": 2, "muted": false }]));
        assert_eq!(i(&g, &named), Quiet);
        // ...but the channel set to every message (its override wins): a group.
        g.add_settings(&json!([{ "guild_id": "1", "message_notifications": 2, "muted": false,
            "channel_overrides": [{ "channel_id": "10", "message_notifications": 0, "muted": false }] }]));
        assert_eq!([i(&g, &plain), i(&g, &named)], [All, Mention]);
        assert!(g.channel_follows("10", now), "the channel itself: its messages notify");
        // The server's own default kept as the user's level ("every message" on a server
        // that defaults to it) is not a choice: only mentions count. Chosen against a
        // "mentions" default, it is.
        g.add_settings(&json!([{ "guild_id": "1", "message_notifications": 0, "muted": false, "channel_overrides": [] }]));
        assert_eq!([i(&g, &plain), i(&g, &named)], [Quiet, Mention], "admin of a server defaulting to every message");
        g.guilds.get_mut("1").unwrap().default_level = 1;
        assert_eq!(i(&g, &plain), All);
        assert!(g.pushes("10"));
        g.add_settings(&json!([{ "guild_id": "1", "message_notifications": 0, "muted": false, "mobile_push": false }]));
        assert!(!g.pushes("10"), "phone notifications turned off for the server");
        assert!(!g.channel_follows("10", now), "the whole server, not the channel");
        // Muted (for good, or until later): every message no longer counts; mentions do.
        g.add_settings(&json!([{ "guild_id": "1", "message_notifications": 0, "muted": true, "mute_config": { "end_time": null } }]));
        assert_eq!([i(&g, &plain), i(&g, &named)], [Quiet, Mention]);
        g.add_settings(&json!([{ "guild_id": "1", "message_notifications": 0, "muted": true, "mute_config": { "end_time": "2020-01-01T00:00:00+00:00" } }]));
        assert_eq!(i(&g, &plain), All, "the mute has ended");
        // A category's override covers its channels; the channel's own one comes first.
        g.chans.get_mut("10").unwrap().parent = "17".into();
        g.add_settings(&json!([{ "guild_id": "1", "message_notifications": 1, "muted": false,
            "channel_overrides": [{ "channel_id": "17", "message_notifications": 0, "muted": false }] }]));
        assert_eq!(i(&g, &plain), All);
        g.add_settings(&json!([{ "guild_id": "1", "message_notifications": 1, "muted": false,
            "channel_overrides": [{ "channel_id": "17", "message_notifications": 0, "muted": false }, { "channel_id": "10", "message_notifications": 3, "muted": true }] }]));
        assert_eq!(i(&g, &plain), Quiet, "muted channel");
        // Roles not known (no member entry): a role mention can't be told apart.
        g.guilds.get_mut("1").unwrap().my_roles = None;
        assert_eq!(i(&g, &my_role), Quiet);
    }
}
