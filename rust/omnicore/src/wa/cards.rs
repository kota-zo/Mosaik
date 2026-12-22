//! WhatsApp's other kinds of messages in the app's format: contact cards (vCards), live
//! locations, events, group invites, and business messages (buttons, lists, templates,
//! interactive messages and the answers to them) as readable text. Also the link previews
//! a text carries, and the vCard of a contact the app sends.

use serde_json::{Value, json};
use whatsapp_rust::prelude::wa;

/// Keeps a small picture sent inside a message (a preview or invite thumbnail): its URI.
pub(super) type SaveThumb<'a> = &'a dyn Fn(&[u8]) -> Option<String>;

/// The app's content for the kinds of messages this module knows (None: not one of them).
pub(super) fn content(base: &wa::Message, save: SaveThumb) -> Option<Value> {
    if let Some(c) = base.contact_message.as_option() {
        return Some(contacts_content(std::slice::from_ref(c), c.display_name.as_deref()));
    }
    if let Some(a) = base.contacts_array_message.as_option()
        && !a.contacts.is_empty()
    {
        return Some(contacts_content(&a.contacts, a.display_name.as_deref()));
    }
    if let Some(l) = base.live_location_message.as_option() {
        return Some(live_location(l));
    }
    if let Some(e) = base.event_message.as_option() {
        return Some(event(e));
    }
    if let Some(g) = base.group_invite_message.as_option() {
        return Some(group_invite(g, save));
    }
    // The invitation to an event sent to one person: the same card as the event itself.
    if let Some(i) = base.event_invite_message.as_option() {
        return Some(event(&event_of_invite(i)));
    }
    if let Some(c) = other(base) {
        return Some(c);
    }
    business(base)
}

/// The text of a message WhatsApp only shows as a line (statuses mentioning the chat, Meta
/// AI's answers, payments, one-time codes the phone keeps for itself, shared history).
fn other(base: &wa::Message) -> Option<Value> {
    // A status of the sender's that mentions this chat: the status itself goes to the stories.
    if base.status_mention_message.is_set() || base.group_status_mention_message.is_set() {
        return Some(json!({ "msgtype": "m.notice", "body": "Mentioned this chat in a status" }));
    }
    // Meta AI's answers: their text comes in parts (paragraphs, code, tables as text): see
    // bot_replies.rs. One with nothing readable here still shows.
    if let Some(r) = base.rich_response_message.as_option() {
        return Some(super::bot_replies::content(r));
    }
    // Payments are only shown on the phone (they need WhatsApp Pay); the note sent with one
    // follows its line.
    // Only a request says its amount: a payment sent keeps it in WhatsApp Pay's own data.
    let payment = if let Some(p) = base.send_payment_message.as_option() {
        Some(("Sent a payment (open WhatsApp on your phone to see it)", None, p.note_message.as_option()))
    } else {
        base.request_payment_message.as_option().map(|p| match requested(p) {
            Some(a) => ("Requested a payment of %1$s (open WhatsApp on your phone to see it)", Some(a), p.note_message.as_option()),
            None => ("Requested a payment (open WhatsApp on your phone to see it)", None, p.note_message.as_option()),
        })
    };
    if let Some((line, amount, note)) = payment {
        let amount: Vec<&str> = amount.iter().map(String::as_str).collect();
        let note = note.and_then(|n| n.conversation.clone().or_else(|| n.extended_text_message.as_option().and_then(|e| e.text.clone()))).unwrap_or_default();
        let mut c = json!({ "msgtype": "m.notice", "com.omnichat.unsupported": true });
        crate::said::mark_then(&mut c, line, &amount, &if note.is_empty() { note } else { format!("\n\n{note}") });
        return Some(c);
    }
    if base.decline_payment_request_message.is_set() || base.cancel_payment_request_message.is_set() || base.payment_invite_message.is_set() {
        return Some(json!({ "msgtype": "m.notice", "body": "Message not supported here yet: open WhatsApp to see it.", "com.omnichat.unsupported": true }));
    }
    // A one-time code: WhatsApp masks it on linked devices, the phone alone shows it.
    if base.placeholder_message.as_option().is_some_and(|p| p.r#type.is_none_or(|t| t == wa::message::placeholder_message::PlaceholderType::MASK_LINKED_DEVICES)) {
        return Some(json!({ "msgtype": "m.notice", "body": "You received a one-time code. For your security, only WhatsApp on your phone shows it.", "com.omnichat.unsupported": true }));
    }
    // An admin shared the group's recent messages with people who joined.
    if base.message_history_notice.is_set() {
        return Some(json!({ "msgtype": "m.notice", "body": "Shared the recent messages with new members" }));
    }
    // A comment on a channel post: encrypted for the channel's app only.
    if base.enc_comment_message.is_set() {
        return Some(json!({ "msgtype": "m.notice", "body": "Message not supported here yet: open WhatsApp to see it.", "com.omnichat.unsupported": true }));
    }
    None
}

/// The amount of a payment request, "12.50 EUR": `Money` when its currency is there (its
/// `offset` is a number of decimals, or the divisor itself above 4), else the older amount in
/// thousandths, as mautrix-whatsapp reads them.
fn requested(p: &wa::message::RequestPaymentMessage) -> Option<String> {
    let currency = |c: &Option<String>| c.clone().filter(|c| !c.is_empty());
    let money = p.amount.as_option();
    let (value, decimals, currency) = if let Some((m, c)) = money.and_then(|m| Some((m, currency(&m.currency_code)?))) {
        let offset = m.offset.unwrap_or(0);
        let (divisor, decimals) = if offset > 4 { (f64::from(offset), f64::from(offset).log10().ceil() as usize) } else { (10f64.powi(offset as i32), offset as usize) };
        (m.value.unwrap_or(0) as f64 / divisor, decimals, c)
    } else {
        (p.amount1000.unwrap_or(0) as f64 / 1000.0, 3, currency(&p.currency_code_iso4217)?)
    };
    let mut text = format!("{value:.decimals$}");
    if let Some((whole, cents)) = text.split_once('.') {
        let cents = cents.trim_end_matches('0');
        text = if cents.is_empty() { whole.to_string() } else { format!("{whole}.{cents:0<2}") };
    }
    Some(format!("{text} {currency}"))
}

/// An event invitation read as the event it invites to (its status says when it was canceled).
fn event_of_invite(i: &wa::message::EventInviteMessage) -> wa::message::EventMessage {
    use wa::message::event_invite_message::EventStatus;
    let mut e = wa::message::EventMessage::default();
    e.context_info = i.context_info.clone();
    e.is_canceled = Some(i.is_canceled.unwrap_or(false) || i.status == Some(EventStatus::CANCELED));
    e.name = i.event_title.clone();
    e.description = i.caption.clone();
    if let Some(place) = i.location_name.clone().filter(|p| !p.is_empty()) {
        let mut l = wa::message::LocationMessage::default();
        l.name = Some(place);
        e.location = l.into();
    }
    e.join_link = i.call_link.clone();
    e.start_time = i.start_time;
    e.end_time = i.end_time;
    e
}

/// The readable text of those kinds of messages (contacts, events, invites, business
/// messages), for the places that show only text.
pub(crate) fn summary(base: &wa::Message) -> Option<String> {
    content(base, &|_| None).and_then(|c| c["body"].as_str().map(str::to_string)).filter(|b| !b.is_empty())
}

// ---- Contacts ----

/// One contact of a vCard: its name, phone numbers (with their WhatsApp ID when the card
/// has one) and e-mail addresses.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Card {
    pub name: String,
    pub org: String,
    pub phones: Vec<(String, String)>,
    pub emails: Vec<String>,
}

/// Reads the parts of a vCard the app shows (any version; folded lines are joined).
pub(super) fn parse_vcard(text: &str) -> Card {
    let mut lines: Vec<String> = vec![];
    for raw in text.split('\n') {
        let raw = raw.trim_end_matches('\r');
        if (raw.starts_with(' ') || raw.starts_with('\t')) && !lines.is_empty() {
            lines.last_mut().unwrap().push_str(&raw[1..]);
        } else {
            lines.push(raw.to_string());
        }
    }
    let mut card = Card::default();
    let mut family_given = String::new();
    for line in &lines {
        let Some((left, value)) = line.split_once(':') else { continue };
        let mut params = left.split(';');
        let prop = params.next().unwrap_or_default();
        // "item1.TEL": a group name before the property.
        let prop = prop.rsplit('.').next().unwrap_or(prop).to_ascii_uppercase();
        let value = unescape(value);
        match prop.as_str() {
            "FN" if !value.trim().is_empty() => card.name = value.trim().to_string(),
            "N" => {
                let mut parts = value.split(';');
                let (family, given) = (parts.next().unwrap_or_default().trim(), parts.next().unwrap_or_default().trim());
                family_given = [given, family].iter().filter(|p| !p.is_empty()).cloned().collect::<Vec<_>>().join(" ");
            }
            "ORG" => card.org = value.split(';').next().unwrap_or_default().trim().to_string(),
            "TEL" => {
                let wa = params
                    .filter_map(|p| p.split_once('='))
                    .find(|(k, _)| k.eq_ignore_ascii_case("waid"))
                    .map(|(_, v)| v.trim().to_string())
                    .unwrap_or_default();
                let number = value.trim().to_string();
                if !number.is_empty() {
                    card.phones.push((number, wa));
                }
            }
            "EMAIL" if !value.trim().is_empty() => card.emails.push(value.trim().to_string()),
            _ => {}
        }
    }
    if card.name.is_empty() {
        card.name = family_given;
    }
    card
}

fn unescape(v: &str) -> String {
    v.replace("\\n", "\n").replace("\\N", "\n").replace("\\,", ",").replace("\\;", ";").replace("\\\\", "\\")
}

fn escape_vcard(v: &str) -> String {
    v.replace('\\', "\\\\").replace(',', "\\,").replace(';', "\\;").replace('\n', "\\n")
}

/// The vCard WhatsApp sends for a contact: its name and numbers; a number written with its
/// country code also carries its WhatsApp ID, so the card offers to message it.
pub(crate) fn build_vcard(name: &str, phones: &[String]) -> String {
    let name = name.trim();
    let mut v = format!("BEGIN:VCARD\nVERSION:3.0\nN:;{n};;;\nFN:{n}\n", n = escape_vcard(name));
    for (i, p) in phones.iter().map(|p| p.trim()).filter(|p| !p.is_empty()).enumerate() {
        let digits: String = p.chars().filter(|c| c.is_ascii_digit()).collect();
        if p.starts_with('+') && digits.len() >= 7 {
            v.push_str(&format!("item{n}.TEL;waid={digits}:{p}\nitem{n}.X-ABLabel:Mobile\n", n = i + 1));
        } else {
            v.push_str(&format!("TEL;type=CELL:{p}\n"));
        }
    }
    v.push_str("END:VCARD");
    v
}

/// The app's content for a contact card sent from here (as it shows once received).
pub(crate) fn contact_content(name: &str, vcard: &str) -> Value {
    let mut c = wa::message::ContactMessage::default();
    c.display_name = Some(name.trim().to_string());
    c.vcard = Some(vcard.to_string());
    contacts_content(std::slice::from_ref(&c), None)
}

fn contacts_content(list: &[wa::message::ContactMessage], title: Option<&str>) -> Value {
    let cards: Vec<Value> = list
        .iter()
        .map(|c| {
            let vcard = c.vcard.clone().unwrap_or_default();
            let card = parse_vcard(&vcard);
            let name = c.display_name.clone().filter(|n| !n.is_empty()).unwrap_or(card.name);
            let phones: Vec<Value> = card.phones.iter().map(|(number, wa)| json!({ "number": number, "wa": wa })).collect();
            json!({ "name": name, "org": card.org, "phones": phones, "emails": card.emails, "vcard": vcard })
        })
        .collect();
    let names: Vec<&str> = cards.iter().filter_map(|c| c["name"].as_str()).filter(|n| !n.is_empty()).collect();
    let joined = names.join(", ");
    let (template, arg) = match (cards.len(), title.filter(|t| !t.is_empty() && cards.len() > 1)) {
        (1, _) => ("Contact: %1$s", names.first().copied().unwrap_or("?")),
        (_, Some(t)) => ("Contacts: %1$s", t),
        _ => ("Contacts: %1$s", joined.as_str()),
    };
    let mut c = json!({ "msgtype": "m.text", "com.omnichat.contacts": cards });
    crate::said::mark(&mut c, template, &[arg]);
    c
}

// ---- Live location ----

fn live_location(l: &wa::message::LiveLocationMessage) -> Value {
    let (lat, lon) = (l.degrees_latitude.unwrap_or(0.0), l.degrees_longitude.unwrap_or(0.0));
    let caption = l.caption.clone().filter(|c| !c.trim().is_empty());
    json!({
        "msgtype": "m.location",
        "body": caption.unwrap_or_else(|| "Live location".into()),
        "geo_uri": format!("geo:{lat},{lon}"),
        "com.omnichat.live_location": {
            "seq": l.sequence_number.unwrap_or(0),
            "accuracy_m": l.accuracy_in_meters.unwrap_or(0),
            "speed_mps": l.speed_in_mps.unwrap_or(0.0),
            "heading": l.degrees_clockwise_from_magnetic_north.unwrap_or(0),
            "time_offset_s": l.time_offset.unwrap_or(0),
        },
    })
}

/// A newer position of a live location shown here: its coordinates on the first message,
/// when the update is newer (`false`: an older or the same position, left alone).
pub(super) fn update_live(shown: &mut Value, update: &Value) -> bool {
    let seq = |v: &Value| v["com.omnichat.live_location"]["seq"].as_i64().unwrap_or(0);
    if shown.get("com.omnichat.live_location").is_none() || update.get("com.omnichat.live_location").is_none() || seq(update) <= seq(shown) {
        return false;
    }
    shown["geo_uri"] = update["geo_uri"].clone();
    shown["com.omnichat.live_location"] = update["com.omnichat.live_location"].clone();
    true
}

/// The sequence number of a live location content (0 when not one).
pub(super) fn live_seq(c: &Value) -> i64 {
    c["com.omnichat.live_location"]["seq"].as_i64().unwrap_or(0)
}

// ---- Events ----

/// Seconds or milliseconds, as given: milliseconds.
fn ms(t: i64) -> i64 {
    if t > 0 && t < 100_000_000_000 { t * 1000 } else { t }
}

/// An event as the app shows it, from what is sent (name, description, times in ms, place).
pub(crate) fn event_content(name: &str, description: &str, start_ms: i64, end_ms: i64, place: &str, call: bool) -> Value {
    let mut e = wa::message::EventMessage::default();
    e.name = Some(name.trim().to_string());
    e.description = (!description.trim().is_empty()).then(|| description.trim().to_string());
    e.start_time = (start_ms > 0).then_some(start_ms / 1000);
    e.end_time = (end_ms > 0).then_some(end_ms / 1000);
    if !place.trim().is_empty() {
        let mut l = wa::message::LocationMessage::default();
        l.name = Some(place.trim().to_string());
        e.location = l.into();
    }
    e.is_schedule_call = Some(call);
    event(&e)
}

fn event(e: &wa::message::EventMessage) -> Value {
    let name = e.name.clone().unwrap_or_default();
    let description = e.description.clone().unwrap_or_default();
    let canceled = e.is_canceled.unwrap_or(false);
    let place = e.location.as_option();
    let place_name = place.and_then(|l| l.name.clone().or_else(|| l.address.clone())).unwrap_or_default();
    let geo = place
        .filter(|l| l.degrees_latitude.is_some_and(|v| v != 0.0) || l.degrees_longitude.is_some_and(|v| v != 0.0))
        .map(|l| format!("geo:{},{}", l.degrees_latitude.unwrap_or(0.0), l.degrees_longitude.unwrap_or(0.0)))
        .unwrap_or_default();
    let join = e.join_link.clone().unwrap_or_default();
    let mut rest = String::new();
    for extra in [&description, &place_name, &join] {
        if !extra.is_empty() {
            rest.push('\n');
            rest.push_str(extra);
        }
    }
    let mut c = json!({
        "msgtype": "m.text",
        "com.omnichat.event": {
            "name": name, "description": description, "canceled": canceled,
            "start": ms(e.start_time.unwrap_or(0)), "end": ms(e.end_time.unwrap_or(0)),
            "place": place_name, "geo_uri": geo, "join_link": join, "call": e.is_schedule_call.unwrap_or(false),
        },
    });
    let template = if canceled { "Event: %1$s (canceled)" } else { "Event: %1$s" };
    crate::said::mark_then(&mut c, template, &[if name.is_empty() { "?" } else { name.as_str() }], &rest);
    c
}

// ---- Group invites ----

fn group_invite(g: &wa::message::GroupInviteMessage, save: SaveThumb) -> Value {
    let name = g.group_name.clone().unwrap_or_default();
    let caption = g.caption.clone().unwrap_or_default();
    let rest = if caption.is_empty() { String::new() } else { format!("\n{caption}") };
    let thumb = g.jpeg_thumbnail.as_deref().filter(|t| !t.is_empty() && t.len() < 200_000).and_then(save).unwrap_or_default();
    let mut c = json!({
        "msgtype": "m.text",
        "com.omnichat.wa_invite": {
            "group": g.group_jid.clone().unwrap_or_default(), "code": g.invite_code.clone().unwrap_or_default(),
            "expiration": g.invite_expiration.unwrap_or(0), "name": name, "caption": caption, "thumb": thumb,
        },
    });
    crate::said::mark_then(&mut c, "Invitation to join the WhatsApp group %1$s", &[if name.is_empty() { "?" } else { name.as_str() }], &rest);
    c
}

/// The code of a group invite link (https://chat.whatsapp.com/CODE) in a text.
pub(crate) fn invite_link_code(text: &str) -> Option<String> {
    let at = text.find("chat.whatsapp.com/")? + "chat.whatsapp.com/".len();
    let code: String = text[at..].chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
    (code.len() >= 10).then_some(code)
}

// ---- Business messages ----

/// Lines of text, the empty ones left out.
#[derive(Default)]
struct Lines(Vec<String>);

impl Lines {
    fn add(&mut self, s: Option<&str>) {
        if let Some(s) = s.map(str::trim).filter(|s| !s.is_empty()) {
            self.0.push(s.to_string());
        }
    }
    fn button(&mut self, label: &str, target: &str) {
        let label = label.trim();
        match (label.is_empty(), target.trim().is_empty()) {
            (true, true) => {}
            (false, true) => self.0.push(format!("▸ {label}")),
            (true, false) => self.0.push(format!("▸ {}", target.trim())),
            (false, false) => self.0.push(format!("▸ {label}: {}", target.trim())),
        }
    }
    fn text(self) -> Option<String> {
        (!self.0.is_empty()).then(|| self.0.join("\n"))
    }
}

/// A business message (buttons, list, template, interactive message) or the answer to one,
/// as readable text: the buttons as lines, web and phone buttons with what they open.
fn business(base: &wa::Message) -> Option<Value> {
    let text = if let Some(b) = base.buttons_message.as_option() {
        buttons(b)
    } else if let Some(l) = base.list_message.as_option() {
        list(l)
    } else if let Some(t) = base.template_message.as_option() {
        template(t)
    } else if let Some(i) = base.interactive_message.as_option() {
        interactive(i)
    } else if let Some(r) = base.buttons_response_message.as_option() {
        use wa::message::buttons_response_message::Response;
        match &r.response {
            Some(Response::SelectedDisplayText(t)) => Some(t.clone()),
            _ => r.selected_button_id.clone(),
        }
    } else if let Some(r) = base.list_response_message.as_option() {
        let mut l = Lines::default();
        l.add(r.title.as_deref());
        l.add(r.description.as_deref());
        l.text()
    } else if let Some(r) = base.template_button_reply_message.as_option() {
        r.selected_display_text.clone().or_else(|| r.selected_id.clone())
    } else if let Some(r) = base.interactive_response_message.as_option() {
        r.body.as_option().and_then(|b| b.text.clone())
    } else {
        return None;
    };
    Some(match text.filter(|t| !t.trim().is_empty()) {
        Some(t) => {
            let mut c = json!({ "msgtype": "m.text", "body": t, "com.omnichat.wa_business": true });
            // What can be answered from here (answers.rs).
            let answers = super::answers::answers(base);
            if !answers.is_empty() {
                c["com.omnichat.wa_answers"] = json!(answers);
            }
            c
        }
        None => json!({ "msgtype": "m.notice", "body": "Message not supported here yet: open WhatsApp to see it.", "com.omnichat.unsupported": true }),
    })
}

fn buttons(b: &wa::message::ButtonsMessage) -> Option<String> {
    use wa::message::buttons_message::Header;
    let mut l = Lines::default();
    match &b.header {
        Some(Header::Text(t)) => l.add(Some(t)),
        Some(Header::DocumentMessage(d)) => l.add(d.caption.as_deref().or(d.file_name.as_deref())),
        Some(Header::ImageMessage(i)) => l.add(i.caption.as_deref()),
        Some(Header::VideoMessage(v)) => l.add(v.caption.as_deref()),
        Some(Header::LocationMessage(p)) => l.add(p.name.as_deref().or(p.address.as_deref())),
        _ => {}
    }
    l.add(b.content_text.as_deref());
    l.add(b.footer_text.as_deref());
    for button in &b.buttons {
        let label = button.button_text.as_option().and_then(|t| t.display_text.clone()).unwrap_or_default();
        let flow = button.native_flow_info.as_option().and_then(|f| f.params_json.as_deref()).map(flow_target).unwrap_or_default();
        l.button(&label, &flow);
    }
    l.text()
}

fn list(m: &wa::message::ListMessage) -> Option<String> {
    let mut l = Lines::default();
    l.add(m.title.as_deref());
    l.add(m.description.as_deref());
    for s in &m.sections {
        l.add(s.title.as_deref());
        for r in &s.rows {
            let title = r.title.clone().unwrap_or_default();
            match r.description.as_deref().filter(|d| !d.trim().is_empty()) {
                Some(d) => l.0.push(format!("• {title} — {}", d.trim())),
                None if !title.trim().is_empty() => l.0.push(format!("• {}", title.trim())),
                None => {}
            }
        }
    }
    l.add(m.footer_text.as_deref());
    l.text()
}

fn template(t: &wa::message::TemplateMessage) -> Option<String> {
    use wa::message::template_message::Format;
    match &t.format {
        Some(Format::HydratedFourRowTemplate(h)) => hydrated(h),
        Some(Format::InteractiveMessageTemplate(i)) => interactive(i),
        Some(Format::FourRowTemplate(f)) => {
            let mut l = Lines::default();
            l.add(f.content.as_option().and_then(hsm_text).as_deref());
            l.add(f.footer.as_option().and_then(hsm_text).as_deref());
            for b in &f.buttons {
                use wa::template_button::Button;
                let (label, target) = match &b.button {
                    Some(Button::QuickReplyButton(q)) => (q.display_text.as_option().and_then(hsm_text), None),
                    Some(Button::UrlButton(u)) => (u.display_text.as_option().and_then(hsm_text), u.url.as_option().and_then(hsm_text)),
                    Some(Button::CallButton(c)) => (c.display_text.as_option().and_then(hsm_text), c.phone_number.as_option().and_then(hsm_text)),
                    _ => (None, None),
                };
                l.button(&label.unwrap_or_default(), &target.unwrap_or_default());
            }
            l.text()
        }
        _ => None,
    }
    .or_else(|| t.hydrated_template.as_option().and_then(hydrated))
}

/// A structured text: the template it was filled into, else its parameters.
fn hsm_text(h: &wa::message::HighlyStructuredMessage) -> Option<String> {
    if let Some(t) = h.hydrated_hsm.as_option().and_then(template) {
        return Some(t);
    }
    let params: Vec<&str> = h.params.iter().map(String::as_str).filter(|p| !p.trim().is_empty()).collect();
    (!params.is_empty()).then(|| params.join(" "))
}

fn hydrated(h: &wa::message::template_message::HydratedFourRowTemplate) -> Option<String> {
    use wa::hydrated_template_button::HydratedButton;
    use wa::message::template_message::hydrated_four_row_template::Title;
    let mut l = Lines::default();
    match &h.title {
        Some(Title::HydratedTitleText(t)) => l.add(Some(t)),
        Some(Title::DocumentMessage(d)) => l.add(d.caption.as_deref().or(d.file_name.as_deref())),
        Some(Title::ImageMessage(i)) => l.add(i.caption.as_deref()),
        Some(Title::VideoMessage(v)) => l.add(v.caption.as_deref()),
        Some(Title::LocationMessage(p)) => l.add(p.name.as_deref().or(p.address.as_deref())),
        _ => {}
    }
    l.add(h.hydrated_content_text.as_deref());
    l.add(h.hydrated_footer_text.as_deref());
    for b in &h.hydrated_buttons {
        match &b.hydrated_button {
            Some(HydratedButton::QuickReplyButton(q)) => l.button(q.display_text.as_deref().unwrap_or_default(), ""),
            Some(HydratedButton::UrlButton(u)) => l.button(u.display_text.as_deref().unwrap_or_default(), u.url.as_deref().unwrap_or_default()),
            Some(HydratedButton::CallButton(c)) => l.button(c.display_text.as_deref().unwrap_or_default(), c.phone_number.as_deref().unwrap_or_default()),
            _ => {}
        }
    }
    l.text()
}

fn interactive(i: &wa::message::InteractiveMessage) -> Option<String> {
    use wa::message::interactive_message::InteractiveMessage as Kind;
    let mut l = Lines::default();
    if let Some(h) = i.header.as_option() {
        l.add(h.title.as_deref());
        l.add(h.subtitle.as_deref());
    }
    l.add(i.body.as_option().and_then(|b| b.text.as_deref()));
    l.add(i.footer.as_option().and_then(|f| f.text.as_deref()));
    match &i.interactive_message {
        Some(Kind::NativeFlowMessage(n)) => {
            for b in &n.buttons {
                let params: Value = b.button_params_json.as_deref().and_then(|p| serde_json::from_str(p).ok()).unwrap_or(Value::Null);
                let label = params["display_text"].as_str().or(params["title"].as_str()).unwrap_or_default();
                let target = b.button_params_json.as_deref().map(flow_target).unwrap_or_default();
                l.button(label, &target);
            }
        }
        Some(Kind::CarouselMessage(c)) => {
            for card in &c.cards {
                if let Some(t) = interactive(card) {
                    l.0.push(String::new());
                    l.0.push(t);
                }
            }
        }
        _ => {}
    }
    l.text()
}

/// What a business button opens, from its parameters: a web address, a phone number or a
/// code to copy.
fn flow_target(params_json: &str) -> String {
    let p: Value = serde_json::from_str(params_json).unwrap_or(Value::Null);
    ["url", "phone_number", "copy_code"].iter().find_map(|k| p[*k].as_str().filter(|v| !v.is_empty())).unwrap_or_default().to_string()
}

// ---- Link previews ----

/// The preview a text carries (title, description, picture): in the app's form.
pub(super) fn link_preview(base: &wa::Message, save: SaveThumb) -> Option<Value> {
    let e = base.extended_text_message.as_option()?;
    let title = e.title.clone().unwrap_or_default();
    let description = e.description.clone().unwrap_or_default();
    if title.is_empty() && description.is_empty() {
        return None;
    }
    let url = e.matched_text.clone().filter(|u| !u.is_empty()).unwrap_or_else(|| first_url(e.text.as_deref().unwrap_or_default()).unwrap_or_default());
    let mut p = json!({ "matched_url": url, "og:url": url, "og:title": title, "og:description": description });
    if let Some(uri) = e.jpeg_thumbnail.as_deref().filter(|t| !t.is_empty() && t.len() < 200_000).and_then(save) {
        p["og:image"] = json!(uri);
    }
    Some(json!([p]))
}

/// The first web address of a text.
pub(crate) fn first_url(text: &str) -> Option<String> {
    text.split(|c: char| c.is_whitespace())
        .map(|w| w.trim_end_matches(['.', ',', ';', ':', '!', '?', ')', '"', '\'']).trim_start_matches(['(', '"', '\'']))
        .find(|w| (w.starts_with("https://") || w.starts_with("http://")) && w.len() > 10)
        .map(String::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_save(_: &[u8]) -> Option<String> {
        None
    }

    /// Event invitations, status mentions, Meta AI answers, payments, one-time codes.
    #[test]
    fn other_kinds_read_as_lines() {
        let mut i = wa::message::EventInviteMessage::default();
        i.event_title = Some("Apéro".into());
        i.caption = Some("Chez moi".into());
        i.location_name = Some("Lausanne".into());
        i.start_time = Some(1_700_000_000);
        i.status = Some(wa::message::event_invite_message::EventStatus::CANCELED);
        let mut m = wa::Message::default();
        m.event_invite_message = i.into();
        let c = content(&m, &no_save).unwrap();
        assert_eq!(c["com.omnichat.event"]["name"], "Apéro");
        assert_eq!(c["com.omnichat.event"]["place"], "Lausanne");
        assert_eq!(c["com.omnichat.event"]["canceled"], true);
        assert!(c["body"].as_str().unwrap().starts_with("Event: Apéro (canceled)"));
        let mut m = wa::Message::default();
        m.status_mention_message = wa::message::FutureProofMessage::default().into();
        assert_eq!(content(&m, &no_save).unwrap()["body"], "Mentioned this chat in a status");
        let mut r = wa::AIRichResponseMessage::default();
        for t in ["Bonjour", "", "Voici la réponse"] {
            let mut sub = wa::AIRichResponseSubMessage::default();
            sub.message_text = Some(t.into());
            r.submessages.push(sub);
        }
        let mut m = wa::Message::default();
        m.rich_response_message = r.into();
        assert_eq!(content(&m, &no_save).unwrap()["body"], "Bonjour\n\nVoici la réponse");
        let mut note = wa::Message::default();
        note.conversation = Some("pizza".into());
        let mut p = wa::message::SendPaymentMessage::default();
        p.note_message = note.into();
        let mut m = wa::Message::default();
        m.send_payment_message = p.into();
        assert_eq!(content(&m, &no_save).unwrap()["body"], "Sent a payment (open WhatsApp on your phone to see it)\n\npizza");
        let mut m = wa::Message::default();
        m.placeholder_message = wa::message::PlaceholderMessage::default().into();
        assert_eq!(content(&m, &no_save).unwrap()["body"], "You received a one-time code. For your security, only WhatsApp on your phone shows it.");
        let mut m = wa::Message::default();
        m.message_history_notice = wa::message::MessageHistoryNotice::default().into();
        assert_eq!(content(&m, &no_save).unwrap()["body"], "Shared the recent messages with new members");
    }

    /// The amount of a payment request, in both of WhatsApp's forms.
    #[test]
    fn a_payment_request_says_its_amount() {
        let line = |p: wa::message::RequestPaymentMessage| {
            let mut m = wa::Message::default();
            m.request_payment_message = p.into();
            content(&m, &no_save).unwrap()
        };
        let money = |value: i64, offset: u32| {
            let mut m = wa::Money::default();
            m.value = Some(value);
            m.offset = Some(offset);
            m.currency_code = Some("EUR".into());
            let mut p = wa::message::RequestPaymentMessage::default();
            p.amount = m.into();
            requested(&p).unwrap()
        };
        assert_eq!(money(1250, 2), "12.50 EUR");
        assert_eq!(money(1200, 2), "12 EUR");
        assert_eq!(money(12, 0), "12 EUR");
        assert_eq!(money(12_500, 1000), "12.50 EUR"); // the divisor itself
        let mut note = wa::Message::default();
        note.conversation = Some("pizza".into());
        let mut p = wa::message::RequestPaymentMessage::default();
        p.amount1000 = Some(8_125);
        p.currency_code_iso4217 = Some("BRL".into());
        p.note_message = note.into();
        let c = line(p);
        assert_eq!(c["body"], "Requested a payment of 8.125 BRL (open WhatsApp on your phone to see it)\n\npizza");
        assert_eq!(c[crate::said::KEY]["a"], json!(["8.125 BRL"]));
        // No currency: no amount.
        let mut p = wa::message::RequestPaymentMessage::default();
        p.amount1000 = Some(8_125);
        assert_eq!(line(p)["body"], "Requested a payment (open WhatsApp on your phone to see it)");
    }

    fn contact(name: &str, vcard: &str) -> wa::message::ContactMessage {
        let mut c = wa::message::ContactMessage::default();
        c.display_name = Some(name.into());
        c.vcard = Some(vcard.into());
        c
    }

    const VCARD: &str = "BEGIN:VCARD\r\nVERSION:3.0\r\nN:Martin;Alice;;;\r\nFN:Alice Martin\r\nORG:Acme\\, Inc;\r\nitem1.TEL;waid=33612345678:+33 6 12 34 56 78\r\nitem1.X-ABLabel:Mobile\r\nTEL;type=HOME:01 23 45 67 89\r\nEMAIL;type=INTERNET:alice@example.org\r\nEND:VCARD";

    #[test]
    fn vcards_read() {
        let c = parse_vcard(VCARD);
        assert_eq!(c.name, "Alice Martin");
        assert_eq!(c.org, "Acme, Inc");
        assert_eq!(c.phones, vec![("+33 6 12 34 56 78".to_string(), "33612345678".to_string()), ("01 23 45 67 89".to_string(), String::new())]);
        assert_eq!(c.emails, vec!["alice@example.org".to_string()]);
        // No FN: the name from N; folded lines joined.
        let c = parse_vcard("BEGIN:VCARD\nN:Dupont;Jean\nTEL:+4179\n 0000000\nEND:VCARD");
        assert_eq!((c.name.as_str(), c.phones[0].0.as_str()), ("Jean Dupont", "+41790000000"));
    }

    #[test]
    fn vcards_written_read_back() {
        let v = build_vcard("Bob; the builder", &["+41 79 000 00 00".into(), "0123".into(), " ".into()]);
        let c = parse_vcard(&v);
        assert_eq!(c.name, "Bob; the builder");
        assert_eq!(c.phones, vec![("+41 79 000 00 00".to_string(), "41790000000".to_string()), ("0123".to_string(), String::new())]);
    }

    #[test]
    fn contact_messages() {
        let mut m = wa::Message::default();
        m.contact_message = contact("Alice", VCARD).into();
        let c = content(&m, &no_save).unwrap();
        assert_eq!((c["msgtype"].as_str(), c["body"].as_str()), (Some("m.text"), Some("Contact: Alice")));
        assert_eq!(c["com.omnichat.contacts"][0]["phones"][0]["wa"], "33612345678");
        assert!(c["com.omnichat.contacts"][0]["vcard"].as_str().unwrap().contains("BEGIN:VCARD"));
        let mut a = wa::message::ContactsArrayMessage::default();
        a.contacts = vec![contact("Alice", VCARD), contact("", "BEGIN:VCARD\nFN:Bob\nEND:VCARD")];
        let mut m = wa::Message::default();
        m.contacts_array_message = a.into();
        let c = content(&m, &no_save).unwrap();
        assert_eq!(c["body"], "Contacts: Alice, Bob");
        assert_eq!(c["com.omnichat.contacts"].as_array().unwrap().len(), 2);
        assert_eq!(summary(&m).as_deref(), Some("Contacts: Alice, Bob"));
        assert_eq!(summary(&wa::Message::default()), None);
    }

    #[test]
    fn live_locations() {
        let mut l = wa::message::LiveLocationMessage::default();
        l.degrees_latitude = Some(46.2);
        l.degrees_longitude = Some(6.1);
        l.sequence_number = Some(3);
        let mut m = wa::Message::default();
        m.live_location_message = l.clone().into();
        let first = content(&m, &no_save).unwrap();
        assert_eq!((first["msgtype"].as_str(), first["body"].as_str(), first["geo_uri"].as_str()), (Some("m.location"), Some("Live location"), Some("geo:46.2,6.1")));
        l.degrees_latitude = Some(46.3);
        l.sequence_number = Some(4);
        let mut m2 = wa::Message::default();
        m2.live_location_message = l.clone().into();
        let newer = content(&m2, &no_save).unwrap();
        let mut shown = first.clone();
        assert!(update_live(&mut shown, &newer));
        assert_eq!(shown["geo_uri"], "geo:46.3,6.1");
        // An older position does not move it back.
        assert!(!update_live(&mut shown, &first));
        assert_eq!(shown["com.omnichat.live_location"]["seq"], 4);
    }

    #[test]
    fn events() {
        let mut e = wa::message::EventMessage::default();
        e.name = Some("Apéro".into());
        e.description = Some("Chez moi".into());
        e.start_time = Some(1_800_000_000);
        e.end_time = Some(1_800_003_600);
        let mut place = wa::message::LocationMessage::default();
        place.name = Some("Parc".into());
        place.degrees_latitude = Some(1.5);
        place.degrees_longitude = Some(2.5);
        e.location = place.into();
        let mut m = wa::Message::default();
        m.event_message = e.into();
        let c = content(&m, &no_save).unwrap();
        assert_eq!(c["body"], "Event: Apéro\nChez moi\nParc");
        let ev = &c["com.omnichat.event"];
        assert_eq!((ev["start"].as_i64(), ev["end"].as_i64()), (Some(1_800_000_000_000), Some(1_800_003_600_000)));
        assert_eq!((ev["geo_uri"].as_str(), ev["canceled"].as_bool()), (Some("geo:1.5,2.5"), Some(false)));
    }

    #[test]
    fn group_invites() {
        let mut g = wa::message::GroupInviteMessage::default();
        g.group_jid = Some("120363000000000000@g.us".into());
        g.invite_code = Some("AbCdEfGh12".into());
        g.invite_expiration = Some(1_800_000_000);
        g.group_name = Some("Famille".into());
        g.jpeg_thumbnail = Some(vec![0xFF, 0xD8, 0xFF]);
        let mut m = wa::Message::default();
        m.group_invite_message = g.into();
        let c = content(&m, &|b: &[u8]| Some(format!("mxc://t/{}", b.len()))).unwrap();
        assert_eq!(c["body"], "Invitation to join the WhatsApp group Famille");
        let i = &c["com.omnichat.wa_invite"];
        assert_eq!((i["group"].as_str(), i["code"].as_str(), i["expiration"].as_i64(), i["thumb"].as_str()), (Some("120363000000000000@g.us"), Some("AbCdEfGh12"), Some(1_800_000_000), Some("mxc://t/3")));
        assert_eq!(invite_link_code("join https://chat.whatsapp.com/AbCdEfGh1234XY please").as_deref(), Some("AbCdEfGh1234XY"));
        assert_eq!(invite_link_code("https://chat.whatsapp.com/"), None);
    }

    #[test]
    fn buttons_and_lists_read_as_text() {
        use wa::message::buttons_message::{Button, button::ButtonText, button::NativeFlowInfo};
        let mut b = wa::message::ButtonsMessage::default();
        b.header = Some(wa::message::buttons_message::Header::Text("Order #12".into()));
        b.content_text = Some("Your order is ready".into());
        b.footer_text = Some("Shop".into());
        let mut yes = Button::default();
        let mut t = ButtonText::default();
        t.display_text = Some("Pick up".into());
        yes.button_text = t.into();
        let mut web = Button::default();
        let mut t = ButtonText::default();
        t.display_text = Some("Track".into());
        web.button_text = t.into();
        let mut f = NativeFlowInfo::default();
        f.params_json = Some(r#"{"url":"https://example.org/t/12"}"#.into());
        web.native_flow_info = f.into();
        b.buttons = vec![yes, web];
        let mut m = wa::Message::default();
        m.buttons_message = b.into();
        let c = content(&m, &no_save).unwrap();
        assert_eq!(c["body"], "Order #12\nYour order is ready\nShop\n▸ Pick up\n▸ Track: https://example.org/t/12");

        use wa::message::list_message::{Row, Section};
        let mut l = wa::message::ListMessage::default();
        l.title = Some("Menu".into());
        let mut s = Section::default();
        s.title = Some("Drinks".into());
        let mut r1 = Row::default();
        r1.title = Some("Tea".into());
        r1.description = Some("green".into());
        let mut r2 = Row::default();
        r2.title = Some("Coffee".into());
        s.rows = vec![r1, r2];
        l.sections = vec![s];
        let mut m = wa::Message::default();
        m.list_message = l.into();
        assert_eq!(content(&m, &no_save).unwrap()["body"], "Menu\nDrinks\n• Tea — green\n• Coffee");

        let mut r = wa::message::ListResponseMessage::default();
        r.title = Some("Tea".into());
        let mut m = wa::Message::default();
        m.list_response_message = r.into();
        assert_eq!(content(&m, &no_save).unwrap()["body"], "Tea");
    }

    #[test]
    fn templates_and_interactive_read_as_text() {
        use wa::hydrated_template_button::HydratedButton;
        use wa::hydrated_template_button::{HydratedCallButton, HydratedURLButton};
        let mut h = wa::message::template_message::HydratedFourRowTemplate::default();
        h.title = Some(wa::message::template_message::hydrated_four_row_template::Title::HydratedTitleText("Hello".into()));
        h.hydrated_content_text = Some("Your code is 1234".into());
        let mut url = HydratedURLButton::default();
        url.display_text = Some("Open".into());
        url.url = Some("https://example.org".into());
        let mut call = HydratedCallButton::default();
        call.display_text = Some("Call us".into());
        call.phone_number = Some("+41000000000".into());
        let mut b1 = wa::HydratedTemplateButton::default();
        b1.hydrated_button = Some(HydratedButton::UrlButton(Box::new(url)));
        let mut b2 = wa::HydratedTemplateButton::default();
        b2.hydrated_button = Some(HydratedButton::CallButton(Box::new(call)));
        h.hydrated_buttons = vec![b1, b2];
        let mut t = wa::message::TemplateMessage::default();
        t.format = Some(wa::message::template_message::Format::HydratedFourRowTemplate(Box::new(h)));
        let mut m = wa::Message::default();
        m.template_message = t.into();
        assert_eq!(content(&m, &no_save).unwrap()["body"], "Hello\nYour code is 1234\n▸ Open: https://example.org\n▸ Call us: +41000000000");

        use wa::message::interactive_message::{Body, NativeFlowMessage, native_flow_message::NativeFlowButton};
        let mut i = wa::message::InteractiveMessage::default();
        let mut body = Body::default();
        body.text = Some("Pay your bill".into());
        i.body = body.into();
        let mut nb = NativeFlowButton::default();
        nb.name = Some("cta_copy".into());
        nb.button_params_json = Some(r#"{"display_text":"Copy code","copy_code":"XY12"}"#.into());
        let mut nf = NativeFlowMessage::default();
        nf.buttons = vec![nb];
        i.interactive_message = Some(wa::message::interactive_message::InteractiveMessage::NativeFlowMessage(Box::new(nf)));
        let mut m = wa::Message::default();
        m.interactive_message = i.into();
        assert_eq!(content(&m, &no_save).unwrap()["body"], "Pay your bill\n▸ Copy code: XY12");

        // Nothing readable: said so.
        let mut m = wa::Message::default();
        m.interactive_message = wa::message::InteractiveMessage::default().into();
        assert_eq!(content(&m, &no_save).unwrap()["com.omnichat.unsupported"], true);
    }

    #[test]
    fn previews_and_urls() {
        let mut e = wa::message::ExtendedTextMessage::default();
        e.text = Some("look https://example.org/page.".into());
        e.title = Some("Example".into());
        e.description = Some("A page".into());
        e.jpeg_thumbnail = Some(vec![1, 2]);
        let mut m = wa::Message::default();
        m.extended_text_message = e.into();
        let p = link_preview(&m, &|_: &[u8]| Some("mxc://t/1".into())).unwrap();
        assert_eq!((p[0]["matched_url"].as_str(), p[0]["og:title"].as_str(), p[0]["og:image"].as_str()), (Some("https://example.org/page"), Some("Example"), Some("mxc://t/1")));
        assert_eq!(first_url("(see https://a.example/x?y=1)").as_deref(), Some("https://a.example/x?y=1"));
        assert_eq!(first_url("no link"), None);
    }
}
