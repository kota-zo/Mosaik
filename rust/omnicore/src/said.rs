//! Texts the engine writes for the user inside a message (a notice, the stand-in for a message
//! it can't show, a forwarded message's heading): `body` keeps the English text (search, copies,
//! older apps) and [KEY] its template and the parts that fill it, `{ "t": "Contact: %1$s",
//! "a": ["Ana"], "r": "\n…" }`, so each app writes it in its own language from its tables, then
//! adds `r` (the person's own words after the engine's heading) as it is. The parts are never
//! translated: they are names, captions, links. A fixed notice needs no mark: the apps look
//! notices up as they are.

use serde_json::{Value, json};

/// Where a message keeps the template of its engine-written text.
pub(crate) const KEY: &str = "com.omnichat.i18n";

/// The English text: `%1$s`, `%2$s`… replaced by the parts.
pub(crate) fn fill(template: &str, args: &[&str]) -> String {
    let mut out = template.to_string();
    for (i, a) in args.iter().enumerate() {
        out = out.replace(&format!("%{}$s", i + 1), a);
    }
    out
}

/// Writes the text into a message's content: its English `body` and its template.
pub(crate) fn mark(content: &mut Value, template: &str, args: &[&str]) {
    mark_then(content, template, args, "");
}

/// [mark], then `rest` as it is (the person's own words under the engine's heading).
pub(crate) fn mark_then(content: &mut Value, template: &str, args: &[&str], rest: &str) {
    content["body"] = json!(format!("{}{rest}", fill(template, args)));
    content[KEY] = if rest.is_empty() { json!({ "t": template, "a": args }) } else { json!({ "t": template, "a": args, "r": rest }) };
}

/// A notice written by the engine (shown as a line of the chat, in the app's language).
pub(crate) fn notice(template: &str, args: &[&str]) -> Value {
    let mut c = json!({ "msgtype": "m.notice" });
    mark(&mut c, template, args);
    c
}

/// A message's engine-written text as `{t, a}` for a list's preview line, when it has one.
pub(crate) fn of(content: &Value) -> Option<Value> {
    content.get(KEY).filter(|k| k["t"].is_string()).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fills_and_marks() {
        assert_eq!(fill("%1$s added %2$s", &["Ana", "Bo"]), "Ana added Bo");
        let c = notice("Contact: %1$s", &["Ana"]);
        assert_eq!(c["body"], "Contact: Ana");
        assert_eq!(c[KEY], json!({ "t": "Contact: %1$s", "a": ["Ana"] }));
        assert_eq!(of(&c), Some(json!({ "t": "Contact: %1$s", "a": ["Ana"] })));
        assert_eq!(of(&json!({ "body": "x" })), None);
        let mut c = json!({ "msgtype": "m.text" });
        mark_then(&mut c, "Forwarded from %1$s:", &["Ana"], "\nhello");
        assert_eq!(c["body"], "Forwarded from Ana:\nhello");
        assert_eq!(c[KEY]["r"], "\nhello");
    }
}
