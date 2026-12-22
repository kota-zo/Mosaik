//! What a Discord message carries besides its text, in the shapes the app draws: custom emoji
//! inside the text, embeds (all of them), bots' buttons and menus (components, V1 rows and
//! V2 layouts), timestamps `<t:…>`, command mentions `</name:id>`, files marked as spoilers.
//!
//! Written from Discord's public developer documentation (message, embed, component and
//! message-formatting references) and messages as Discord sends them; no code from other
//! clients.

use serde_json::{Value, json};

use crate::richtext;

/// Attachment flag: the file is hidden behind a spoiler.
const IS_SPOILER: i64 = 8;
/// Message flag: the components are a V2 layout (containers, text, media).
#[cfg(test)]
pub(crate) const IS_COMPONENTS_V2: i64 = 32768;

/// Whether a file is shown as a spoiler (its flag, or a name starting "SPOILER_" as Discord's
/// apps name the files they mark).
pub(crate) fn is_spoiler(att: &Value) -> bool {
    att["flags"].as_i64().unwrap_or(0) & IS_SPOILER != 0 || att["filename"].as_str().is_some_and(|n| n.starts_with("SPOILER_"))
}

/// The custom emoji written in a message (`<:name:id>`, `<a:name:id>`): `{t: ":name:", id, a}`,
/// once each, for the app to draw them inside the text (shown ":name:" until then).
pub(crate) fn custom_emojis(text: &str) -> Vec<Value> {
    let mut out: Vec<Value> = vec![];
    let mut rest = text;
    while let Some(i) = rest.find('<') {
        let tail = &rest[i + 1..];
        let Some(end) = tail.find('>') else { break };
        let inner = &tail[..end];
        let (animated, e) = match inner.strip_prefix("a:") {
            Some(e) => (true, e),
            None => (false, inner.strip_prefix(':').unwrap_or("")),
        };
        if let Some((name, id)) = e.rsplit_once(':') {
            if !name.is_empty() && !name.contains(':') && !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) && !out.iter().any(|x| x["id"] == id) {
                out.push(json!({ "t": format!(":{name}:"), "id": id, "a": animated }));
            }
        }
        rest = &tail[end.min(tail.len())..];
    }
    out
}

/// Days since 1970-01-01 to (year, month, day), Gregorian (Howard Hinnant's method).
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// A time as text in UTC ("2026-11-30 10:00 UTC"), the body's fallback; the app writes it
/// again in the phone's language and time zone.
fn utc_text(secs: i64, style: &str) -> String {
    let (y, mo, d) = civil(secs.div_euclid(86_400));
    let s = secs.rem_euclid(86_400);
    let (h, mi, se) = (s / 3600, s % 3600 / 60, s % 60);
    match style {
        "t" => format!("{h:02}:{mi:02} UTC"),
        "T" => format!("{h:02}:{mi:02}:{se:02} UTC"),
        "d" | "D" => format!("{y}-{mo:02}-{d:02}"),
        _ => format!("{y}-{mo:02}-{d:02} {h:02}:{mi:02} UTC"),
    }
}

/// `<t:secs[:style]>` written as a time, and `</name:id>` (a bot's command) as "/name".
/// Returns the text and the times: `{t: the text written, ts: ms, s: style}`.
pub(crate) fn times_and_commands(text: &str) -> (String, Vec<Value>) {
    let mut out = String::with_capacity(text.len());
    let mut times = vec![];
    let mut rest = text;
    while let Some(i) = rest.find('<') {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        let Some(end) = tail.find('>') else {
            rest = tail;
            break;
        };
        let inner = &tail[1..end];
        let mut done = false;
        if let Some(t) = inner.strip_prefix("t:") {
            let (secs, style) = t.split_once(':').unwrap_or((t, "f"));
            if let Ok(secs) = secs.parse::<i64>() {
                if style.len() == 1 && "tTdDfFsSR".contains(style) {
                    let shown = utc_text(secs, style);
                    if !times.iter().any(|x: &Value| x["t"] == shown.as_str()) {
                        times.push(json!({ "t": shown, "ts": secs * 1000, "s": style }));
                    }
                    out.push_str(&shown);
                    done = true;
                }
            }
        } else if let Some(c) = inner.strip_prefix('/') {
            if let Some((name, id)) = c.rsplit_once(':') {
                if !name.is_empty() && !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) {
                    out.push('/');
                    out.push_str(name);
                    done = true;
                }
            }
        }
        if done {
            rest = &tail[end + 1..];
        } else {
            out.push('<');
            rest = &tail[1..];
        }
    }
    out.push_str(rest);
    (out, times)
}

fn color(v: &Value) -> Option<String> {
    v.as_i64().filter(|c| *c > 0).map(|c| format!("#{c:06x}"))
}

/// A picture of an embed or component: Discord's proxy when it gave one (Mosaik fetches
/// only from Discord's own hosts), with its size.
fn picture(v: &Value) -> Option<Value> {
    let url = v["proxy_url"].as_str().or(v["url"].as_str()).filter(|u| u.starts_with("https://"))?;
    let mut p = json!({ "url": url });
    if let (Some(w), Some(h)) = (v["width"].as_i64(), v["height"].as_i64()) {
        p["w"] = json!(w);
        p["h"] = json!(h);
    }
    Some(p)
}

/// Text with Discord's markdown: its plain form, and the HTML when it has formatting.
fn md(text: &str, into: &mut Value, key: &str) {
    if text.is_empty() {
        return;
    }
    let r = richtext::discord_to_rich(text);
    into[key] = json!(r.to_plain());
    if !r.is_plain() {
        into[format!("{key}_html")] = json!(r.to_html());
    }
}

/// Every embed of a message: `{kind, title, url, description(_html), color, author{name,
/// url, icon}, footer{text, icon}, fields[{name, value(_html), inline}], image, thumbnail,
/// video, provider}` with only what each has.
pub(crate) fn embeds(m: &Value) -> Vec<Value> {
    let mut out = vec![];
    for e in m["embeds"].as_array().into_iter().flatten() {
        let mut x = json!({ "kind": e["type"].as_str().unwrap_or("rich") });
        for k in ["title", "url"] {
            if let Some(s) = e[k].as_str().filter(|s| !s.is_empty()) {
                x[k] = json!(s);
            }
        }
        md(e["description"].as_str().unwrap_or_default(), &mut x, "description");
        if let Some(c) = color(&e["color"]) {
            x["color"] = json!(c);
        }
        if let Some(n) = e["author"]["name"].as_str() {
            x["author"] = json!({ "name": n, "url": e["author"]["url"], "icon": e["author"]["proxy_icon_url"].as_str().or(e["author"]["icon_url"].as_str()) });
        }
        if let Some(t) = e["footer"]["text"].as_str() {
            x["footer"] = json!({ "text": t, "icon": e["footer"]["proxy_icon_url"].as_str().or(e["footer"]["icon_url"].as_str()) });
        }
        if let Some(n) = e["provider"]["name"].as_str() {
            x["provider"] = json!(n);
        }
        let fields: Vec<Value> = e["fields"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|f| {
                let mut y = json!({ "name": f["name"].as_str().unwrap_or_default(), "inline": f["inline"].as_bool().unwrap_or(false) });
                md(f["value"].as_str().unwrap_or_default(), &mut y, "value");
                y
            })
            .collect();
        if !fields.is_empty() {
            x["fields"] = json!(fields);
        }
        for k in ["image", "thumbnail"] {
            if let Some(p) = picture(&e[k]) {
                x[k] = p;
            }
        }
        if let Some(u) = e["video"]["url"].as_str() {
            x["video"] = json!(u);
        }
        // An embed with nothing to show (a link Discord hasn't read yet).
        if x.as_object().is_some_and(|o| o.len() > 1) {
            out.push(x);
        }
    }
    out
}

/// The text of the embeds, for a message that has nothing else (a bot's answer, a link):
/// the first embed's title, description or address.
pub(crate) fn embed_summary(embeds: &[Value]) -> String {
    let Some(e) = embeds.first() else { return String::new() };
    [&e["title"], &e["description"], &e["url"], &e["author"]["name"]].iter().find_map(|v| v.as_str().filter(|s| !s.is_empty())).unwrap_or_default().to_string()
}

fn emoji(v: &Value) -> Option<Value> {
    let name = v["name"].as_str()?;
    Some(match v["id"].as_str() {
        Some(id) => json!({ "name": name, "id": id, "a": v["animated"].as_bool().unwrap_or(false) }),
        None => json!({ "name": name }),
    })
}

/// One interactive component: a button (type 2) or a menu (3, 5–8).
fn control(c: &Value) -> Option<Value> {
    let kind = c["type"].as_i64()?;
    let mut x = json!({ "type": kind });
    let copy = |x: &mut Value, k: &str| {
        if let Some(v) = c.get(k).filter(|v| !v.is_null()) {
            x[k] = v.clone();
        }
    };
    match kind {
        2 => {
            for k in ["style", "label", "custom_id", "url", "disabled", "sku_id"] {
                copy(&mut x, k);
            }
            if let Some(e) = emoji(&c["emoji"]) {
                x["emoji"] = e;
            }
        }
        3 | 5..=8 => {
            for k in ["custom_id", "placeholder", "min_values", "max_values", "disabled"] {
                copy(&mut x, k);
            }
            let options: Vec<Value> = c["options"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|o| {
                    let mut y = json!({ "label": o["label"], "value": o["value"] });
                    if let Some(d) = o["description"].as_str() {
                        y["description"] = json!(d);
                    }
                    if let Some(e) = emoji(&o["emoji"]) {
                        y["emoji"] = e;
                    }
                    if o["default"].as_bool() == Some(true) {
                        y["default"] = json!(true);
                    }
                    y
                })
                .collect();
            if !options.is_empty() {
                x["options"] = json!(options);
            }
        }
        _ => return None,
    }
    Some(x)
}

/// A message's components as blocks to draw, in order: `{row: [controls]}`, `{text, html?}`
/// (V2 text), `{media: [pictures]}`, `{file: name}`, `{separator: true}`. V2 containers and
/// sections are laid out flat, their accent colour on the blocks they hold.
pub(crate) fn components(m: &Value) -> Vec<Value> {
    let mut out = vec![];
    for c in m["components"].as_array().into_iter().flatten() {
        layout(c, None, &mut out);
    }
    out
}

fn layout(c: &Value, accent: Option<&str>, out: &mut Vec<Value>) {
    let push = |out: &mut Vec<Value>, mut b: Value| {
        if let Some(a) = accent {
            b["accent"] = json!(a);
        }
        out.push(b);
    };
    match c["type"].as_i64().unwrap_or(0) {
        // Action row.
        1 => {
            let row: Vec<Value> = c["components"].as_array().into_iter().flatten().filter_map(control).collect();
            if !row.is_empty() {
                push(out, json!({ "row": row }));
            }
        }
        2 | 3 | 5..=8 => {
            if let Some(x) = control(c) {
                push(out, json!({ "row": [x] }));
            }
        }
        // Section: its texts, then its accessory (a button or a thumbnail).
        9 => {
            for t in c["components"].as_array().into_iter().flatten() {
                layout(t, accent, out);
            }
            layout(&c["accessory"], accent, out);
        }
        // Text display.
        10 => {
            let mut b = json!({});
            md(c["content"].as_str().unwrap_or_default(), &mut b, "text");
            if b.get("text").is_some() {
                push(out, b);
            }
        }
        // Thumbnail.
        11 => {
            if let Some(p) = picture(&c["media"]) {
                push(out, json!({ "media": [p] }));
            }
        }
        // Media gallery.
        12 => {
            let pics: Vec<Value> = c["items"].as_array().into_iter().flatten().filter_map(|i| picture(&i["media"])).collect();
            if !pics.is_empty() {
                push(out, json!({ "media": pics }));
            }
        }
        // File.
        13 => {
            let name = c["file"]["url"].as_str().unwrap_or_default().rsplit('/').next().unwrap_or_default().to_string();
            push(out, json!({ "file": name }));
        }
        14 => push(out, json!({ "separator": true })),
        // Container: its colour on what it holds.
        17 => {
            let a = color(&c["accent_color"]);
            for t in c["components"].as_array().into_iter().flatten() {
                layout(t, a.as_deref().or(accent), out);
            }
        }
        _ => {}
    }
}

/// The text of a V2 message (its text displays), for previews and notifications.
pub(crate) fn components_text(blocks: &[Value]) -> String {
    blocks.iter().filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n")
}

/// What the app keeps to answer a component later: the bot, and the message's flags.
pub(crate) fn interaction_source(m: &Value) -> Value {
    json!({
        "app": m["application_id"].as_str().or(m["interaction_metadata"]["authorizing_integration_owners"]["0"].as_str()).or(m["author"]["id"].as_str()),
        "flags": m["flags"].as_i64().unwrap_or(0),
    })
}

/// The body of a component's interaction, as the official client sends it.
pub(crate) fn component_interaction(
    channel: &str,
    guild: Option<&str>,
    message: &str,
    app: &str,
    message_flags: i64,
    session: &str,
    nonce: &str,
    component_type: i64,
    custom_id: &str,
    values: Option<&[String]>,
) -> Value {
    let mut data = json!({ "component_type": component_type, "custom_id": custom_id });
    if let Some(v) = values {
        data["values"] = json!(v);
    }
    json!({
        "type": 3, "nonce": nonce, "guild_id": guild, "channel_id": channel,
        "message_flags": message_flags, "message_id": message, "application_id": app,
        "session_id": session, "data": data,
    })
}

// ---- Slash commands ----

/// A bot's commands that can be typed in a chat (chat-input ones, type 1), from Discord's
/// command index: `[{id, app, app_name, name, description, version, options, raw}]`.
pub(crate) fn command_list(index: &Value) -> Vec<Value> {
    let apps: std::collections::HashMap<&str, &str> =
        index["applications"].as_array().into_iter().flatten().filter_map(|a| Some((a["id"].as_str()?, a["name"].as_str().unwrap_or_default()))).collect();
    let mut out = vec![];
    for c in index["application_commands"].as_array().into_iter().flatten() {
        if c["type"].as_i64().unwrap_or(1) != 1 {
            continue;
        }
        let app = c["application_id"].as_str().unwrap_or_default();
        let options = option_summary(&c["options"]);
        out.push(json!({
            "id": c["id"], "app": app, "app_name": apps.get(app).copied().unwrap_or_default(),
            "name": c["name"], "description": c["description"], "version": c["version"],
            "options": options, "raw": c,
        }));
    }
    out.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    out
}

/// A command's options as the composer hints them; sub-commands and groups keep theirs.
fn option_summary(options: &Value) -> Vec<Value> {
    options
        .as_array()
        .into_iter()
        .flatten()
        .map(|o| {
            let mut v = json!({ "name": o["name"], "type": o["type"], "description": o["description"], "required": o["required"].as_bool().unwrap_or(false), "choices": o["choices"] });
            if matches!(o["type"].as_i64(), Some(1 | 2)) {
                v["options"] = json!(option_summary(&o["options"]));
            }
            v
        })
        .collect()
}

/// Option types whose value is text, a number or a yes/no (the ones typed in the composer).
fn typed_value(kind: i64, raw: &str) -> Option<Value> {
    match kind {
        3 => Some(json!(raw)),
        4 => raw.trim().parse::<i64>().ok().map(|n| json!(n)),
        // A real number: "NaN" or "inf" parse, but Discord takes neither.
        10 => raw.trim().parse::<f64>().ok().filter(|n| n.is_finite()).map(|n| json!(n)),
        5 => match raw.to_lowercase().as_str() {
            "true" | "yes" | "1" | "oui" => Some(json!(true)),
            "false" | "no" | "0" | "non" => Some(json!(false)),
            _ => None,
        },
        // A user, channel, role or mentionable: its ID, or a mention of it (<@id>, <@!id>,
        // <@&id>, <#id>). Nothing else: digits picked out of other text make another ID.
        6..=9 => {
            let t = raw.trim();
            let inner = t.strip_prefix('<').and_then(|r| r.strip_suffix('>')).map(|r| r.trim_start_matches(['@', '!', '&', '#'])).unwrap_or(t);
            inner.parse::<u64>().ok().filter(|n| *n > 0).map(|n| json!(n.to_string()))
        }
        _ => None,
    }
}

/// The options of a typed command: "name:value" pairs (as Discord's app writes them), or,
/// when none is named, the whole text for the first option. Errors name what is missing.
/// A command with sub-commands (type 1) or groups of them (type 2) takes the sub-command's
/// name first ("/cmd group sub name:value"); the result is then that one option, holding
/// the sub-command's own options.
pub(crate) fn command_options(command: &Value, args: &str) -> Result<Vec<Value>, String> {
    options_of(&command["options"], args)
}

fn options_of(defs_json: &Value, args: &str) -> Result<Vec<Value>, String> {
    let defs: Vec<&Value> = defs_json.as_array().map(|a| a.iter().collect()).unwrap_or_default();
    let args = args.trim();
    let subs: Vec<&Value> = defs.iter().copied().filter(|d| matches!(d["type"].as_i64(), Some(1 | 2))).collect();
    if !subs.is_empty() {
        let (word, rest) = args.split_once(char::is_whitespace).unwrap_or((args, ""));
        let names = || subs.iter().filter_map(|d| d["name"].as_str()).collect::<Vec<_>>().join(", ");
        if word.is_empty() {
            return Err(format!("one of: {}", names()));
        }
        let sub = subs.iter().find(|d| d["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(word))).ok_or_else(|| format!("{word}: not one of {}", names()))?;
        let inner = options_of(&sub["options"], rest)?;
        if sub["type"].as_i64() == Some(2) && !inner.iter().any(|o| o["type"].as_i64() == Some(1)) {
            return Err(format!("{word}: which one?"));
        }
        return Ok(vec![json!({ "type": sub["type"], "name": sub["name"], "options": inner })]);
    }
    let mut found: Vec<(String, String)> = vec![];
    let named = defs.iter().any(|d| d["name"].as_str().is_some_and(|n| args.starts_with(&format!("{n}:")) || args.contains(&format!(" {n}:"))));
    if named {
        // Each "name:" starts a value that runs up to the next known "name:".
        let mut marks: Vec<(usize, &str)> = vec![];
        for d in &defs {
            let Some(n) = d["name"].as_str() else { continue };
            let key = format!("{n}:");
            let mut from = 0;
            while let Some(i) = args[from..].find(&key) {
                let at = from + i;
                if at == 0 || args[..at].ends_with(' ') {
                    marks.push((at, n));
                    break;
                }
                from = at + key.len();
            }
        }
        marks.sort();
        for (k, (at, n)) in marks.iter().enumerate() {
            let end = marks.get(k + 1).map(|m| m.0).unwrap_or(args.len());
            found.push((n.to_string(), args[at + n.len() + 1..end].trim().to_string()));
        }
    } else if !args.is_empty() {
        let first = defs.first().and_then(|d| d["name"].as_str()).ok_or("this command takes nothing after its name")?;
        found.push((first.to_string(), args.to_string()));
    }
    let mut out = vec![];
    for d in &defs {
        let name = d["name"].as_str().unwrap_or_default();
        let kind = d["type"].as_i64().unwrap_or(3);
        match found.iter().find(|(n, _)| n == name) {
            Some((_, raw)) => {
                let value = typed_value(kind, raw).ok_or_else(|| format!("{name}: not a valid value"))?;
                out.push(json!({ "type": kind, "name": name, "value": value }));
            }
            None if d["required"].as_bool() == Some(true) => return Err(format!("{name} is missing")),
            None => {}
        }
    }
    Ok(out)
}

/// The body of a typed command's interaction (type 2), as the official client sends it.
pub(crate) fn command_interaction(command: &Value, options: Vec<Value>, channel: &str, guild: Option<&str>, session: &str, nonce: &str) -> Value {
    let raw = &command["raw"];
    json!({
        "type": 2, "application_id": command["app"], "guild_id": guild, "channel_id": channel,
        "session_id": session, "nonce": nonce, "analytics_location": "slash_ui",
        "data": {
            "version": raw["version"], "id": raw["id"], "name": raw["name"], "type": 1,
            "options": options, "application_command": raw, "attachments": [],
        },
    })
}

// ---- Menus of people, roles and channels ----

/// What a bot's menu of people (5), roles (6), both (7) or channels (8) offers, in the shape
/// of a text menu's options: `[{value, label, description}]`. `users` are (id, name),
/// `roles` (id, name, position), `channels` (id, name, kind, position, category).
/// `channel_types` is the bot's filter (empty: any channel but a category).
pub(crate) fn select_choices(
    kind: i64,
    channel_types: &[i64],
    users: &[(String, String)],
    roles: &[(String, String, i64)],
    channels: &[(String, String, i64, i64, String)],
) -> Vec<Value> {
    let mut out = vec![];
    if matches!(kind, 6 | 7) {
        let mut r: Vec<&(String, String, i64)> = roles.iter().collect();
        r.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.1.cmp(&b.1)));
        out.extend(r.into_iter().map(|(id, name, _)| json!({ "value": id, "label": format!("@{name}"), "description": "" })));
    }
    if matches!(kind, 5 | 7) {
        let mut u: Vec<&(String, String)> = users.iter().filter(|(_, n)| !n.is_empty()).collect();
        u.sort_by_key(|(_, n)| n.to_lowercase());
        u.dedup_by(|a, b| a.0 == b.0);
        out.extend(u.into_iter().map(|(id, name)| json!({ "value": id, "label": name, "description": "" })));
    }
    if kind == 8 {
        let mut c: Vec<&(String, String, i64, i64, String)> =
            channels.iter().filter(|c| if channel_types.is_empty() { c.2 != 4 } else { channel_types.contains(&c.2) }).collect();
        c.sort_by(|a, b| a.4.cmp(&b.4).then(a.3.cmp(&b.3)).then_with(|| a.1.cmp(&b.1)));
        out.extend(c.into_iter().map(|(id, name, kind, _, cat)| {
            let label = if matches!(kind, 2 | 13) { format!("🔊 {name}") } else { format!("#{name}") };
            json!({ "value": id, "label": label, "description": cat })
        }));
    }
    out
}

// ---- Bots' forms (modals) ----

/// A form a bot opened in answer to a command or a button (gateway INTERACTION_MODAL_CREATE),
/// as the app draws it: `{id, custom_id, title, app, app_name, fields: [{custom_id, label,
/// description, long, placeholder, required, min, max, value, in}], texts, other}`. Text
/// fields come in an action row (older forms, `in: "row"`) or under a label (`in: "label"`);
/// `other` counts the parts the app can't fill (menus, file uploads, check boxes).
pub(crate) fn modal_of(d: &Value) -> Option<Value> {
    let id = d["id"].as_str()?;
    let mut fields = vec![];
    let mut texts = vec![];
    let mut other = 0;
    let field = |t: &Value, label: &Value, description: &Value, place: &str| {
        json!({
            "custom_id": t["custom_id"], "label": label.as_str().or(t["label"].as_str()).unwrap_or_default(),
            "description": description.as_str().unwrap_or_default(), "long": t["style"].as_i64() == Some(2),
            "placeholder": t["placeholder"].as_str().unwrap_or_default(), "required": t["required"].as_bool().unwrap_or(true),
            "min": t["min_length"].as_i64().unwrap_or(0), "max": t["max_length"].as_i64().unwrap_or(4000),
            "value": t["value"].as_str().unwrap_or_default(), "in": place,
        })
    };
    for c in d["components"].as_array().into_iter().flatten() {
        match c["type"].as_i64() {
            Some(1) => {
                for t in c["components"].as_array().into_iter().flatten() {
                    if t["type"].as_i64() == Some(4) {
                        fields.push(field(t, &Value::Null, &Value::Null, "row"));
                    } else {
                        other += 1;
                    }
                }
            }
            Some(18) if c["component"]["type"].as_i64() == Some(4) => fields.push(field(&c["component"], &c["label"], &c["description"], "label")),
            Some(10) => texts.push(c["content"].clone()),
            _ => other += 1,
        }
    }
    Some(json!({
        "id": id, "custom_id": d["custom_id"], "title": d["title"].as_str().unwrap_or_default(),
        "app": d["application"]["id"], "app_name": d["application"]["name"].as_str().unwrap_or_default(),
        "channel": d["channel_id"], "fields": fields, "texts": texts, "other": other,
    }))
}

/// The answer to a form (type 5): `values` maps each text field's custom_id to what was
/// typed. Errors name a required field left empty or a length out of bounds.
pub(crate) fn modal_submit(modal: &Value, values: &Value, guild: Option<&str>, session: &str, nonce: &str) -> Result<Value, String> {
    // A form with parts the app can't fill (menus, files, check boxes) would go incomplete:
    // it is answered in Discord's app.
    if modal["other"].as_i64().unwrap_or(0) > 0 {
        return Err("This form has parts Mosaik can't fill. Open it in Discord.".into());
    }
    let mut parts = vec![];
    for f in modal["fields"].as_array().into_iter().flatten() {
        let key = f["custom_id"].as_str().unwrap_or_default();
        let v = values[key].as_str().unwrap_or_default();
        let label = f["label"].as_str().filter(|l| !l.is_empty()).unwrap_or(key);
        let n = v.chars().count() as i64;
        if f["required"].as_bool().unwrap_or(true) && v.trim().is_empty() {
            return Err(format!("{label}: required"));
        }
        if n > 0 && (n < f["min"].as_i64().unwrap_or(0) || n > f["max"].as_i64().unwrap_or(4000)) {
            return Err(format!("{label}: {} to {} characters", f["min"], f["max"]));
        }
        let input = json!({ "type": 4, "custom_id": key, "value": v });
        parts.push(if f["in"] == "label" { json!({ "type": 18, "component": input }) } else { json!({ "type": 1, "components": [input] }) });
    }
    Ok(json!({
        "type": 5, "application_id": modal["app"], "guild_id": guild, "channel_id": modal["channel"],
        "session_id": session, "nonce": nonce,
        "data": { "id": modal["id"], "custom_id": modal["custom_id"], "components": parts },
    }))
}

/// A multipart body with one `payload_json` part (how the official client posts
/// interactions): the content type and the bytes.
pub(crate) fn payload_json_form(payload: &Value, boundary: &str) -> (String, Vec<u8>) {
    let body = format!("--{boundary}\r\nContent-Disposition: form-data; name=\"payload_json\"\r\n\r\n{payload}\r\n--{boundary}--\r\n");
    (format!("multipart/form-data; boundary={boundary}"), body.into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emojis_in_text() {
        let e = custom_emojis("hi <:wave:123> and <a:party:456> <:wave:123> <@1> <:bad:x>");
        assert_eq!(e, vec![json!({ "t": ":wave:", "id": "123", "a": false }), json!({ "t": ":party:", "id": "456", "a": true })]);
    }

    #[test]
    fn times_and_command_mentions() {
        let (t, times) = times_and_commands("at <t:1764496800:f> or <t:1764496800:t>, run </ping:99> <t:bad>");
        assert_eq!(t, "at 2025-11-30 10:00 UTC or 10:00 UTC, run /ping <t:bad>");
        assert_eq!(times[0], json!({ "t": "2025-11-30 10:00 UTC", "ts": 1764496800000i64, "s": "f" }));
        assert_eq!(times.len(), 2);
        assert_eq!(times_and_commands("<t:0>").0, "1970-01-01 00:00 UTC");
    }

    #[test]
    fn spoiler_files() {
        assert!(is_spoiler(&json!({ "filename": "a.png", "flags": 8 })));
        assert!(is_spoiler(&json!({ "filename": "SPOILER_a.png" })));
        assert!(!is_spoiler(&json!({ "filename": "a.png", "flags": 8192 })));
    }

    #[test]
    fn all_embeds() {
        let m = json!({ "embeds": [
            { "type": "rich", "title": "Weather", "description": "**Sunny** today", "color": 0x5865f2,
              "author": { "name": "Bot", "icon_url": "https://x/a.png", "proxy_icon_url": "https://images-ext-1.discordapp.net/a.png" },
              "fields": [{ "name": "Temp", "value": "21°", "inline": true }],
              "thumbnail": { "url": "https://x/t.png", "proxy_url": "https://images-ext-1.discordapp.net/t.png", "width": 80, "height": 80 },
              "footer": { "text": "updated" } },
            { "type": "link", "url": "https://example.com", "title": "Example", "provider": { "name": "Ex" } },
            { "type": "gifv" }
        ] });
        let e = embeds(&m);
        assert_eq!(e.len(), 2);
        assert_eq!(e[0]["description"], "Sunny today");
        assert_eq!(e[0]["description_html"], "<b>Sunny</b> today");
        assert_eq!(e[0]["color"], "#5865f2");
        assert_eq!(e[0]["author"]["icon"], "https://images-ext-1.discordapp.net/a.png");
        assert_eq!(e[0]["fields"][0], json!({ "name": "Temp", "value": "21°", "inline": true }));
        assert_eq!(e[0]["thumbnail"], json!({ "url": "https://images-ext-1.discordapp.net/t.png", "w": 80, "h": 80 }));
        assert_eq!(e[1]["provider"], "Ex");
        assert_eq!(embed_summary(&e), "Weather");
    }

    #[test]
    fn components_v1_and_v2() {
        let m = json!({ "components": [
            { "type": 1, "components": [
                { "type": 2, "style": 1, "label": "Yes", "custom_id": "y", "emoji": { "name": "✅" } },
                { "type": 2, "style": 5, "label": "Docs", "url": "https://example.com" } ] },
            { "type": 1, "components": [
                { "type": 3, "custom_id": "pick", "placeholder": "Choose", "options": [{ "label": "A", "value": "a", "emoji": { "name": "x", "id": "5" } }] } ] },
        ] });
        let b = components(&m);
        assert_eq!(b.len(), 2);
        assert_eq!(b[0]["row"][0], json!({ "type": 2, "style": 1, "label": "Yes", "custom_id": "y", "emoji": { "name": "✅" } }));
        assert_eq!(b[0]["row"][1]["url"], "https://example.com");
        assert_eq!(b[1]["row"][0]["options"][0]["emoji"], json!({ "name": "x", "id": "5", "a": false }));

        let v2 = json!({ "flags": IS_COMPONENTS_V2, "components": [
            { "type": 17, "accent_color": 0xff0000, "components": [
                { "type": 10, "content": "# Hello\n*there*" },
                { "type": 9, "components": [{ "type": 10, "content": "side" }], "accessory": { "type": 2, "style": 2, "label": "Go", "custom_id": "go" } },
                { "type": 14 },
                { "type": 12, "items": [{ "media": { "url": "https://cdn.discordapp.com/a.png" } }] } ] } ] });
        let b = components(&v2);
        assert_eq!(b[0], json!({ "text": "Hello\nthere", "text_html": "<b>Hello</b><br><i>there</i>", "accent": "#ff0000" }));
        assert_eq!(b[1]["text"], "side");
        assert_eq!(b[2]["row"][0]["custom_id"], "go");
        assert_eq!(b[3]["separator"], true);
        assert_eq!(b[4]["media"][0]["url"], "https://cdn.discordapp.com/a.png");
        assert_eq!(components_text(&b), "Hello\nthere\nside");
    }

    #[test]
    fn interaction_bodies() {
        let v = component_interaction("10", Some("20"), "30", "40", 0, "sess", "n1", 2, "y", None);
        assert_eq!(v["type"], 3);
        assert_eq!(v["data"], json!({ "component_type": 2, "custom_id": "y" }));
        assert_eq!(v["guild_id"], "20");
        let v = component_interaction("10", None, "30", "40", 64, "sess", "n1", 3, "pick", Some(&["a".to_string()]));
        assert_eq!(v["data"]["values"], json!(["a"]));
        assert!(v["guild_id"].is_null());
        let src = interaction_source(&json!({ "application_id": "77", "flags": 64, "author": { "id": "88" } }));
        assert_eq!(src, json!({ "app": "77", "flags": 64 }));
    }

    #[test]
    fn slash_commands() {
        let index = json!({
            "applications": [{ "id": "5", "name": "Helper" }],
            "application_commands": [
                { "id": "100", "application_id": "5", "version": "7", "type": 1, "name": "roll", "description": "Roll dice",
                  "options": [{ "type": 4, "name": "sides", "description": "Sides", "required": true }, { "type": 3, "name": "label", "description": "Label" }] },
                { "id": "101", "application_id": "5", "version": "7", "type": 2, "name": "User info" },
                { "id": "102", "application_id": "5", "version": "7", "type": 1, "name": "echo", "description": "Echo", "options": [{ "type": 3, "name": "text", "required": true }] }
            ]
        });
        let list = command_list(&index);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0]["name"], "echo");
        assert_eq!(list[1]["app_name"], "Helper");
        let roll = &list[1];
        assert_eq!(command_options(roll, "sides:6 label:big roll").unwrap(), vec![json!({ "type": 4, "name": "sides", "value": 6 }), json!({ "type": 3, "name": "label", "value": "big roll" })]);
        assert_eq!(command_options(roll, "20").unwrap(), vec![json!({ "type": 4, "name": "sides", "value": 20 })]);
        assert!(command_options(roll, "").unwrap_err().contains("sides"));
        assert!(command_options(roll, "sides:many").is_err());
        // Sub-commands and a group of them.
        let tag = json!({ "options": [
            { "type": 1, "name": "show", "options": [{ "type": 3, "name": "name", "required": true }] },
            { "type": 2, "name": "admin", "options": [
                { "type": 1, "name": "delete", "options": [{ "type": 3, "name": "name", "required": true }, { "type": 5, "name": "force" }] },
                { "type": 1, "name": "list" },
            ] },
        ] });
        assert_eq!(command_options(&tag, "show hello there").unwrap(), vec![json!({ "type": 1, "name": "show", "options": [{ "type": 3, "name": "name", "value": "hello there" }] })]);
        assert_eq!(
            command_options(&tag, "Admin delete name:old force:yes").unwrap(),
            vec![json!({ "type": 2, "name": "admin", "options": [{ "type": 1, "name": "delete", "options": [{ "type": 3, "name": "name", "value": "old" }, { "type": 5, "name": "force", "value": true }] }] })]
        );
        assert_eq!(command_options(&tag, "admin list").unwrap()[0]["options"][0], json!({ "type": 1, "name": "list", "options": [] }));
        assert!(command_options(&tag, "").unwrap_err().contains("show, admin"));
        assert!(command_options(&tag, "nope").is_err());
        assert!(command_options(&tag, "admin").is_err());
        assert!(command_options(&tag, "show").unwrap_err().contains("name"));
        assert_eq!(command_options(&list[0], "hello world").unwrap()[0]["value"], "hello world");
        let body = command_interaction(roll, command_options(roll, "6").unwrap(), "10", Some("20"), "s", "n");
        assert_eq!(body["type"], 2);
        assert_eq!(body["data"]["id"], "100");
        assert_eq!(body["data"]["version"], "7");
        assert_eq!(body["data"]["options"][0]["value"], 6);
        let (ct, bytes) = payload_json_form(&json!({ "a": 1 }), "XyZ");
        assert_eq!(ct, "multipart/form-data; boundary=XyZ");
        assert!(String::from_utf8(bytes).unwrap().contains("name=\"payload_json\"\r\n\r\n{\"a\":1}\r\n--XyZ--"));
    }

    #[test]
    fn menus_of_people_roles_and_channels() {
        let users = vec![("2".to_string(), "bob".to_string()), ("1".to_string(), "Amy".to_string()), ("3".to_string(), String::new())];
        let roles = vec![("10".to_string(), "Mods".to_string(), 1), ("11".to_string(), "Admins".to_string(), 5)];
        let chans = vec![
            ("20".to_string(), "general".to_string(), 0, 2, String::new()),
            ("21".to_string(), "Lounge".to_string(), 2, 1, "Voice".to_string()),
            ("22".to_string(), "Text".to_string(), 4, 0, String::new()),
        ];
        let u = select_choices(5, &[], &users, &roles, &chans);
        assert_eq!(u.iter().map(|c| c["label"].as_str().unwrap()).collect::<Vec<_>>(), ["Amy", "bob"]);
        assert_eq!(u[0]["value"], "1");
        let m = select_choices(7, &[], &users, &roles, &chans);
        assert_eq!(m.iter().map(|c| c["label"].as_str().unwrap()).collect::<Vec<_>>(), ["@Admins", "@Mods", "Amy", "bob"]);
        let c = select_choices(8, &[], &users, &roles, &chans);
        assert_eq!(c.iter().map(|c| c["label"].as_str().unwrap()).collect::<Vec<_>>(), ["#general", "🔊 Lounge"]);
        assert_eq!(c[1]["description"], "Voice");
        assert_eq!(select_choices(8, &[2], &users, &roles, &chans).len(), 1);
        assert_eq!(select_choices(8, &[4], &users, &roles, &chans)[0]["value"], "22");
    }

    #[test]
    fn bot_forms() {
        let d = json!({
            "id": "900", "custom_id": "feedback", "title": "Tell us", "channel_id": "10", "nonce": "1",
            "application": { "id": "55", "name": "Helper" },
            "components": [
                { "type": 1, "components": [{ "type": 4, "custom_id": "name", "label": "Name", "style": 1, "max_length": 20 }] },
                { "type": 18, "label": "Details", "description": "As long as needed", "component": { "type": 4, "custom_id": "body", "style": 2, "required": false, "value": "hi" } },
                { "type": 10, "content": "Thanks!" },
                { "type": 18, "label": "Pick", "component": { "type": 3, "custom_id": "pick", "options": [] } },
            ],
        });
        let m = modal_of(&d).unwrap();
        assert_eq!(m["title"], "Tell us");
        assert_eq!(m["app"], "55");
        assert_eq!(m["fields"][0]["label"], "Name");
        assert_eq!(m["fields"][0]["in"], "row");
        assert_eq!(m["fields"][1]["label"], "Details");
        assert_eq!(m["fields"][1]["long"], true);
        assert_eq!(m["fields"][1]["value"], "hi");
        assert_eq!(m["texts"][0], "Thanks!");
        assert_eq!(m["other"], 1);
        // A menu the app can't fill: never sent without it.
        assert!(modal_submit(&m, &json!({ "name": "Kim" }), Some("20"), "s", "n").unwrap_err().contains("Open it in Discord"));
        let mut m = m;
        m["other"] = json!(0);
        assert!(modal_submit(&m, &json!({}), Some("20"), "s", "n").unwrap_err().contains("Name"));
        assert!(modal_submit(&m, &json!({ "name": "x".repeat(21) }), None, "s", "n").is_err());
        let body = modal_submit(&m, &json!({ "name": "Kim", "body": "" }), Some("20"), "s", "n").unwrap();
        assert_eq!(body["type"], 5);
        assert_eq!(body["application_id"], "55");
        assert_eq!(body["channel_id"], "10");
        assert_eq!(body["data"]["id"], "900");
        assert_eq!(body["data"]["custom_id"], "feedback");
        assert_eq!(body["data"]["components"][0], json!({ "type": 1, "components": [{ "type": 4, "custom_id": "name", "value": "Kim" }] }));
        assert_eq!(body["data"]["components"][1], json!({ "type": 18, "component": { "type": 4, "custom_id": "body", "value": "" } }));
        assert!(modal_of(&json!({})).is_none());
    }

    /// Typed options: only what is really that kind of value.
    #[test]
    fn typed_values_are_strict() {
        assert_eq!(typed_value(10, "1.5"), Some(json!(1.5)));
        assert_eq!(typed_value(10, "NaN"), None);
        assert_eq!(typed_value(10, "inf"), None);
        assert_eq!(typed_value(4, " 7 "), Some(json!(7)));
        assert_eq!(typed_value(6, "<@!123>"), Some(json!("123")));
        assert_eq!(typed_value(8, "<@&45>"), Some(json!("45")));
        assert_eq!(typed_value(7, "<#9>"), Some(json!("9")));
        assert_eq!(typed_value(6, "123"), Some(json!("123")));
        assert_eq!(typed_value(6, "room 1 and 2"), None);
        assert_eq!(typed_value(6, "0"), None);
    }
}
