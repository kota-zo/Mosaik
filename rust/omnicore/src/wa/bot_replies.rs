//! Meta AI's answers. Meta AI answers with a `rich_response_message`: a list of parts, each
//! text, code, a table, a formula, an image or a map. The parts that are text at heart become
//! one text message (code in a WhatsApp monospace block, shown as code by format.rs); an
//! answer with none of them shows as a message not supported here, rather than nothing. (The
//! question itself, wrapped in a `bot_invoke_message`, is unwrapped by whatsapp-rust's
//! `get_base_message` and shows as the text it is.)
//!
//! Adapted from zapfast (src/backend/worker/bot_replies.rs),
//! MIT, Copyright (c) 2026 Carmine Paolino, https://github.com/crmne/zapfast

use serde_json::{Value, json};
use whatsapp_rust::prelude::wa;

/// The app's content for an answer of Meta AI.
pub(super) fn content(reply: &wa::AIRichResponseMessage) -> Value {
    let parts: Vec<String> = reply.submessages.iter().filter_map(part).collect();
    if parts.is_empty() {
        return json!({ "msgtype": "m.notice", "body": "Message not supported here yet: open WhatsApp to see it.", "com.omnichat.unsupported": true });
    }
    let mut c = json!({ "msgtype": "m.text", "body": parts.join("\n\n") });
    super::format::apply(&mut c);
    c
}

fn part(part: &wa::AIRichResponseSubMessage) -> Option<String> {
    let mut pieces = Vec::new();
    if let Some(text) = part.message_text.as_deref().filter(|t| !t.trim().is_empty()) {
        pieces.push(text.trim_end().to_owned());
    }
    if let Some(code) = part.code_metadata.as_option() {
        let body: String = code.code_blocks.iter().filter_map(|b| b.code_content.as_deref()).collect();
        let body = body.trim_matches('\n');
        if !body.trim().is_empty() {
            pieces.push(format!("```{body}```"));
        }
    }
    if let Some(table) = part.table_metadata.as_option() {
        let rows: Vec<String> = table
            .title
            .iter()
            .filter(|t| !t.trim().is_empty())
            .cloned()
            .chain(table.rows.iter().filter(|r| !r.items.is_empty()).map(|r| r.items.join(" | ")))
            .collect();
        if !rows.is_empty() {
            pieces.push(rows.join("\n"));
        }
    }
    if let Some(text) = part.latex_metadata.as_option().and_then(|l| l.text.as_deref()).filter(|t| !t.trim().is_empty()) {
        pieces.push(text.trim_end().to_owned());
    }
    if let Some(text) = part.image_metadata.as_option().and_then(|i| i.image_text.as_deref()).filter(|t| !t.trim().is_empty()) {
        pieces.push(text.trim_end().to_owned());
    }
    (!pieces.is_empty()).then(|| pieces.join("\n\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(t: &str) -> wa::AIRichResponseSubMessage {
        let mut s = wa::AIRichResponseSubMessage::default();
        s.message_text = Some(t.into());
        s
    }

    #[test]
    fn a_rich_answer_reads_as_one_text_message() {
        let mut code = wa::AIRichResponseSubMessage::default();
        let mut meta = wa::AIRichResponseCodeMetadata::default();
        meta.code_language = Some("rust".into());
        meta.code_blocks = ["fn main() ", "{}", "\n"]
            .into_iter()
            .map(|p| {
                let mut b = wa::ai_rich_response_code_metadata::AIRichResponseCodeBlock::default();
                b.code_content = Some(p.into());
                b
            })
            .collect();
        code.code_metadata = meta.into();
        let mut table = wa::AIRichResponseSubMessage::default();
        let mut t = wa::AIRichResponseTableMetadata::default();
        t.title = Some("Planets".into());
        for items in [["Name", "Moons"], ["Mars", "2"]] {
            let mut row = wa::ai_rich_response_table_metadata::AIRichResponseTableRow::default();
            row.items = items.iter().map(|s| s.to_string()).collect();
            t.rows.push(row);
        }
        table.table_metadata = t.into();
        let mut map = wa::AIRichResponseSubMessage::default();
        map.map_metadata = wa::AIRichResponseMapMetadata::default().into();
        let mut r = wa::AIRichResponseMessage::default();
        r.submessages = vec![text("Here you go:\n"), code, table, map];
        let c = content(&r);
        assert_eq!(c["msgtype"], "m.text");
        assert_eq!(c["body"], "Here you go:\n\nfn main() {}\n\nPlanets\nName | Moons\nMars | 2");
        assert!(c["formatted_body"].as_str().unwrap().contains("fn main() {}"));
    }

    #[test]
    fn an_answer_without_readable_parts_is_not_lost() {
        let mut map = wa::AIRichResponseSubMessage::default();
        map.map_metadata = wa::AIRichResponseMapMetadata::default().into();
        for subs in [vec![], vec![map, text("  ")]] {
            let mut r = wa::AIRichResponseMessage::default();
            r.submessages = subs;
            let c = content(&r);
            assert_eq!(c["msgtype"], "m.notice");
            assert_eq!(c["com.omnichat.unsupported"], true);
        }
    }
}
