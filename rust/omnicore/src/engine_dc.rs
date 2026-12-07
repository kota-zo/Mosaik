// Discord for the app beyond messages: bots' commands typed in the composer and their
// buttons and menus, a server's voice channels (who is in, joining one), stickers.
// The Discord side is in dc_interact.rs, the shapes in dc_rich.rs.

use serde_json::{Value, json};

use crate::engine::{Engine, EngineError};

type R<T> = Result<T, EngineError>;

impl Engine {
    fn discord_channel(&self, room_id: &str) -> R<String> {
        let (network, _, portal) = self.portal(room_id)?;
        if network != "discord" {
            return Err(EngineError::msg("not a Discord chat"));
        }
        Ok(portal)
    }

    /// A message's stored content (the app's JSON).
    fn stored_content(&self, event_id: &str) -> Option<Value> {
        let raw: String = self.inbox.db().query_row("SELECT content FROM event WHERE event_id=?", [event_id], |r| r.get(0)).ok()?;
        serde_json::from_str(&raw).ok()
    }
}

#[uniffi::export]
impl Engine {
    /// The bots' commands that can be typed in a Discord chat: `[{id, app, app_name, name,
    /// description, options: [{name, type, description, required, choices}]}]`.
    pub fn discord_commands(&self, room_id: String) -> R<String> {
        let channel = self.discord_channel(&room_id)?;
        let dc = self.dc_of(&room_id);
        let list = self.rt.block_on(async move { dc.commands(&channel).await })?;
        // `raw` stays in the engine's copy: the app gets what it shows.
        let shown: Vec<Value> = list
            .into_iter()
            .map(|mut c| {
                if let Some(o) = c.as_object_mut() {
                    o.remove("raw");
                }
                c
            })
            .collect();
        Ok(Value::Array(shown).to_string())
    }

    /// Runs a bot's command (`command_id` from `discord_commands`) with what was typed after
    /// its name: "name:value" pairs, or the value of its first option.
    pub fn discord_run_command(&self, room_id: String, command_id: String, args: String) -> R<()> {
        let channel = self.discord_channel(&room_id)?;
        let dc = self.dc_of(&room_id);
        self.rt.block_on(async move {
            let list = dc.commands(&channel).await?;
            let command = list.into_iter().find(|c| c["id"].as_str() == Some(command_id.as_str())).ok_or_else(|| EngineError::msg("this command isn't there any more"))?;
            dc.run_command(&channel, &command, &args).await
        })
    }

    /// Presses a button of a bot's message (`custom_id`), or picks in its menu (`values_json`,
    /// a list of the options' values; empty for a button).
    pub fn discord_press(&self, room_id: String, event_id: String, component_type: i64, custom_id: String, values_json: String) -> R<()> {
        let channel = self.discord_channel(&room_id)?;
        let Some((_, remote, _)) = self.inbox.remote_of(&event_id) else { return Err(EngineError::msg("unknown message")) };
        let content = self.stored_content(&event_id).unwrap_or(Value::Null);
        let source = content["com.omnichat.discord"]["source"].clone();
        let values: Option<Vec<String>> = (!values_json.trim().is_empty()).then(|| serde_json::from_str(&values_json).unwrap_or_default());
        let dc = self.dc_of(&room_id);
        self.rt.block_on(async move { dc.press(&channel, &remote, &source, component_type, &custom_id, values.as_deref()).await })
    }

    /// The voice channels of the server a Discord chat belongs to, with who is in each:
    /// `{server, channels: [{id, name, kind, position, category, members: [{id, name, avatar,
    /// mute, deaf, video, stream}]}]}`.
    pub fn discord_voice_channels(&self, room_id: String) -> R<String> {
        let channel = self.discord_channel(&room_id)?;
        let (guild, list) = self.dc_of(&room_id).voice_channels(&channel)?;
        Ok(json!({ "server": guild, "channels": list }).to_string())
    }

    /// Joins a voice channel of the server a Discord chat belongs to; returns the call's ID
    /// (the call screen follows it like any call; hanging up leaves the channel).
    pub fn discord_join_voice(&self, room_id: String, voice_channel_id: String) -> R<String> {
        let channel = self.discord_channel(&room_id)?;
        let dc = self.dc_of(&room_id);
        let (guild, list) = dc.voice_channels(&channel)?;
        let vc = list.iter().find(|c| c["id"].as_str() == Some(voice_channel_id.as_str())).ok_or_else(|| EngineError::msg("this voice channel isn't there"))?;
        let name = vc["name"].as_str().unwrap_or_default().to_string();
        self.rt.block_on(async move { dc.join_voice_channel(&guild, &voice_channel_id, &name).await })
    }

    /// What a bot's menu of people (5), roles (6), both (7) or channels (8) offers in a
    /// Discord chat: `[{value, label, description}]`. `channel_types_json` is the menu's own
    /// filter (a list of channel kinds; empty for any).
    pub fn discord_select_choices(&self, room_id: String, component_type: i64, channel_types_json: String) -> R<String> {
        let channel = self.discord_channel(&room_id)?;
        let types: Vec<i64> = serde_json::from_str(&channel_types_json).unwrap_or_default();
        Ok(Value::Array(self.dc_of(&room_id).select_choices(&channel, component_type, &types)).to_string())
    }

    /// Sends a bot's form (a "discord_modal" change) filled in: `values_json` maps each field's
    /// custom_id to what was typed.
    pub fn discord_submit_modal(&self, room_id: String, modal_id: String, values_json: String) -> R<()> {
        let channel = self.discord_channel(&room_id)?;
        let values: Value = serde_json::from_str(&values_json).unwrap_or(Value::Null);
        let dc = self.dc_of(&room_id);
        self.rt.block_on(async move { dc.submit_modal(&channel, &modal_id, &values).await })
    }

    /// Stickers that can be sent in a Discord chat: `[{id, name, format, url, pack}]` (format
    /// 1 PNG, 2 APNG, 3 Lottie, 4 GIF; pack empty for the server's own).
    pub fn discord_stickers(&self, room_id: String) -> R<String> {
        let channel = self.discord_channel(&room_id)?;
        let dc = self.dc_of(&room_id);
        let list = self.rt.block_on(async move { dc.stickers(&channel).await })?;
        Ok(Value::Array(list).to_string())
    }

    /// Sends a Discord sticker (its ID from `discord_stickers`).
    pub fn discord_send_sticker(&self, room_id: String, sticker_id: String) -> R<()> {
        let channel = self.discord_channel(&room_id)?;
        let dc = self.dc_of(&room_id);
        self.rt.block_on(async move { dc.send_sticker(&channel, &sticker_id).await }).map(|_| ())
    }
}
