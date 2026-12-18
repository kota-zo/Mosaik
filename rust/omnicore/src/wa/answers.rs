//! Answering a business message as WhatsApp's app does: its reply buttons, the rows of its
//! list, a template's quick replies and an interactive message's quick-reply buttons.
//!
//! A received business message keeps the answers it offers in its content
//! (`com.omnichat.wa_answers`, each {kind, id, label, …}); choosing one sends the matching
//! response message (`buttonsResponseMessage`, `listResponseMessage`,
//! `templateButtonReplyMessage`, `interactiveResponseMessage` with the native flow's
//! `quick_reply`), quoting the business message. Buttons that open a web page or call a
//! number are not answers: the app opens them itself.

use serde_json::{Value, json};
use whatsapp_rust::prelude::wa;

/// The answers a business message offers, in order (empty: none).
pub(crate) fn answers(base: &wa::Message) -> Vec<Value> {
    let mut out = vec![];
    if let Some(b) = base.buttons_message.as_option() {
        for btn in &b.buttons {
            let label = btn.button_text.as_option().and_then(|t| t.display_text.clone()).unwrap_or_default();
            let id = btn.button_id.clone().unwrap_or_default();
            if !label.trim().is_empty() && btn.native_flow_info.as_option().is_none() {
                out.push(json!({ "kind": "button", "id": id, "label": label }));
            }
        }
    }
    if let Some(l) = base.list_message.as_option() {
        let list = l.title.clone().unwrap_or_default();
        for s in &l.sections {
            for r in &s.rows {
                let label = r.title.clone().unwrap_or_default();
                if label.trim().is_empty() {
                    continue;
                }
                out.push(json!({
                    "kind": "row", "id": r.row_id.clone().unwrap_or_default(), "label": label,
                    "description": r.description.clone().unwrap_or_default(), "section": s.title.clone().unwrap_or_default(), "list": list,
                }));
            }
        }
    }
    if let Some(t) = base.template_message.as_option() {
        use wa::hydrated_template_button::HydratedButton;
        use wa::message::template_message::Format;
        let hydrated = match &t.format {
            Some(Format::HydratedFourRowTemplate(h)) => Some(h.as_ref()),
            _ => t.hydrated_template.as_option(),
        };
        if let Some(h) = hydrated {
            for (n, b) in h.hydrated_buttons.iter().enumerate() {
                if let Some(HydratedButton::QuickReplyButton(q)) = &b.hydrated_button {
                    let label = q.display_text.clone().unwrap_or_default();
                    if !label.trim().is_empty() {
                        out.push(json!({ "kind": "template", "id": q.id.clone().unwrap_or_default(), "label": label, "index": b.index.unwrap_or(n as u32) }));
                    }
                }
            }
        }
    }
    if let Some(i) = base.interactive_message.as_option() {
        use wa::message::interactive_message::InteractiveMessage as Kind;
        if let Some(Kind::NativeFlowMessage(n)) = &i.interactive_message {
            for b in &n.buttons {
                if b.name.as_deref() != Some("quick_reply") {
                    continue;
                }
                let p: Value = b.button_params_json.as_deref().and_then(|p| serde_json::from_str(p).ok()).unwrap_or(Value::Null);
                let label = p["display_text"].as_str().unwrap_or_default();
                if !label.trim().is_empty() {
                    out.push(json!({ "kind": "flow", "id": p["id"].as_str().unwrap_or_default(), "label": label }));
                }
            }
        }
    }
    out
}

/// The message that answers `answer` (one of [answers]) to the business message `target_id`
/// (sent by `target_sender`, in `chat`).
pub(crate) fn response(answer: &Value, chat: &str, target_id: &str, target_sender: &str) -> Option<wa::Message> {
    let label = answer["label"].as_str().filter(|l| !l.trim().is_empty())?.to_string();
    let id = answer["id"].as_str().unwrap_or_default().to_string();
    let mut ctx = wa::ContextInfo::default();
    ctx.stanza_id = Some(target_id.to_string());
    if chat.ends_with("@g.us") && !target_sender.is_empty() {
        ctx.participant = Some(target_sender.to_string());
    }
    let mut m = wa::Message::default();
    match answer["kind"].as_str()? {
        "button" => {
            use wa::message::buttons_response_message::{Response, Type};
            let mut r = wa::message::ButtonsResponseMessage::default();
            r.selected_button_id = Some(id);
            r.r#type = Some(Type::DISPLAY_TEXT);
            r.response = Some(Response::SelectedDisplayText(label));
            r.context_info = ctx.into();
            m.buttons_response_message = r.into();
        }
        "row" => {
            use wa::message::list_response_message::{ListType, SingleSelectReply};
            let mut reply = SingleSelectReply::default();
            reply.selected_row_id = Some(id);
            let mut r = wa::message::ListResponseMessage::default();
            r.title = Some(label);
            r.list_type = Some(ListType::SINGLE_SELECT);
            r.single_select_reply = reply.into();
            r.description = answer["description"].as_str().filter(|d| !d.is_empty()).map(str::to_string);
            r.context_info = ctx.into();
            m.list_response_message = r.into();
        }
        "template" => {
            let mut r = wa::message::TemplateButtonReplyMessage::default();
            r.selected_id = Some(id);
            r.selected_display_text = Some(label);
            r.selected_index = answer["index"].as_u64().map(|i| i as u32);
            r.context_info = ctx.into();
            m.template_button_reply_message = r.into();
        }
        "flow" => {
            use wa::message::interactive_response_message::{Body, InteractiveResponseMessage as Kind, NativeFlowResponseMessage};
            let mut body = Body::default();
            body.text = Some(label);
            let mut flow = NativeFlowResponseMessage::default();
            flow.name = Some("quick_reply".into());
            flow.params_json = Some(json!({ "id": id }).to_string());
            flow.version = Some(1);
            let mut r = wa::message::InteractiveResponseMessage::default();
            r.body = body.into();
            r.interactive_response_message = Some(Kind::NativeFlowResponseMessage(Box::new(flow)));
            r.context_info = ctx.into();
            m.interactive_response_message = r.into();
        }
        _ => return None,
    }
    Some(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buttons_and_list_rows_are_answers() {
        let mut b = wa::message::ButtonsMessage::default();
        let mut btn = wa::message::buttons_message::Button::default();
        btn.button_id = Some("yes".into());
        let mut t = wa::message::buttons_message::button::ButtonText::default();
        t.display_text = Some("Yes please".into());
        btn.button_text = t.into();
        b.buttons.push(btn);
        let mut m = wa::Message::default();
        m.buttons_message = b.into();
        let a = answers(&m);
        assert_eq!(a, vec![json!({ "kind": "button", "id": "yes", "label": "Yes please" })]);
        let r = response(&a[0], "123@s.whatsapp.net", "MSG1", "").unwrap();
        let br = r.buttons_response_message.as_option().unwrap();
        assert_eq!(br.selected_button_id.as_deref(), Some("yes"));
        assert_eq!(br.context_info.as_option().unwrap().stanza_id.as_deref(), Some("MSG1"));

        let mut l = wa::message::ListMessage::default();
        l.title = Some("Menu".into());
        let mut s = wa::message::list_message::Section::default();
        s.title = Some("Drinks".into());
        let mut row = wa::message::list_message::Row::default();
        row.row_id = Some("r1".into());
        row.title = Some("Tea".into());
        s.rows.push(row);
        l.sections.push(s);
        let mut m = wa::Message::default();
        m.list_message = l.into();
        let a = answers(&m);
        assert_eq!(a[0]["kind"], "row");
        let r = response(&a[0], "1@g.us", "MSG2", "5@s.whatsapp.net").unwrap();
        let lr = r.list_response_message.as_option().unwrap();
        assert_eq!(lr.single_select_reply.as_option().unwrap().selected_row_id.as_deref(), Some("r1"));
        assert_eq!(lr.context_info.as_option().unwrap().participant.as_deref(), Some("5@s.whatsapp.net"));
    }

    #[test]
    fn quick_replies_of_interactive_messages() {
        use wa::message::interactive_message::{InteractiveMessage as Kind, NativeFlowMessage, native_flow_message::NativeFlowButton};
        let mut n = NativeFlowMessage::default();
        let mut q = NativeFlowButton::default();
        q.name = Some("quick_reply".into());
        q.button_params_json = Some(r#"{"display_text":"Track my order","id":"track"}"#.into());
        let mut u = NativeFlowButton::default();
        u.name = Some("cta_url".into());
        u.button_params_json = Some(r#"{"display_text":"Website","url":"https://x.y"}"#.into());
        n.buttons = vec![q, u];
        let mut i = wa::message::InteractiveMessage::default();
        i.interactive_message = Some(Kind::NativeFlowMessage(Box::new(n)));
        let mut m = wa::Message::default();
        m.interactive_message = i.into();
        // The web button opens in the app: only the quick reply is an answer.
        let a = answers(&m);
        assert_eq!(a, vec![json!({ "kind": "flow", "id": "track", "label": "Track my order" })]);
        let r = response(&a[0], "1@s.whatsapp.net", "M", "").unwrap();
        assert!(r.interactive_response_message.as_option().is_some());
    }
}
