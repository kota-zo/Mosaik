//! Why Telegram refused a message, in plain words rather than its RPC code ("rpc error 403:
//! CHAT_WRITE_FORBIDDEN…"): the codes the bridge sorts into "no permission" and "unsupported"
//! (its `humaniseSendError`), each with a short sentence the app translates (EngineTexts.kt).
//! Anything else (the connection, an unknown code) keeps its own text, so the engine still
//! knows a connection error and tries again.

/// The sentence for an error's text, when its code is one of the known ones.
pub(crate) fn plain(e: &str) -> Option<&'static str> {
    let has = |codes: &[&str]| codes.iter().any(|c| e.contains(c));
    Some(if has(&["YOU_BLOCKED_USER"]) {
        "You blocked this person. Unblock them to send a message."
    } else if has(&["USER_IS_BLOCKED", "USER_BLOCKED"]) {
        "This person doesn't accept your messages."
    } else if has(&["VOICE_MESSAGES_FORBIDDEN"]) {
        "This person doesn't accept voice messages."
    } else if has(&["USER_PRIVACY_RESTRICTED", "PRIVACY_PREMIUM_REQUIRED"]) {
        "This person's privacy settings don't allow it."
    } else if has(&["ALLOW_PAYMENT_REQUIRED"]) {
        "This person asks for Telegram Stars to receive messages."
    } else if has(&["TOPIC_CLOSED"]) {
        "This topic is closed."
    } else if has(&["INPUT_USER_DEACTIVATED", "USER_DEACTIVATED"]) {
        "This account was deleted."
    } else if has(&["CHAT_SEND_"]) && e.contains("_FORBIDDEN") && !e.contains("CHAT_SEND_PLAIN_FORBIDDEN") {
        // CHAT_SEND_MEDIA/STICKERS/GIFS/PHOTOS/VIDEOS/VOICES/ROUNDVIDEOS/AUDIOS/DOCS/POLL_FORBIDDEN.
        "This chat doesn't allow this kind of message."
    } else if has(&[
        "CHAT_WRITE_FORBIDDEN", "CHAT_SEND_PLAIN_FORBIDDEN", "USER_BANNED_IN_CHANNEL", "CHAT_ADMIN_REQUIRED", "CHAT_RESTRICTED",
        "CHAT_GUEST_SEND_FORBIDDEN", "CHANNEL_PRIVATE", "USER_NOT_PARTICIPANT",
    ]) {
        "You can't send messages in this chat."
    } else if has(&["MESSAGE_DELETE_FORBIDDEN", "MESSAGE_AUTHOR_REQUIRED"]) {
        "You can't delete or change this message."
    } else if has(&["MESSAGE_TOO_LONG", "MEDIA_CAPTION_TOO_LONG", "ENTITIES_TOO_LONG"]) {
        "This message is too long for Telegram."
    } else if has(&["MESSAGE_EDIT_TIME_EXPIRED"]) {
        "This message is too old to be changed."
    } else if has(&["SLOWMODE_WAIT"]) {
        "Slow mode is on: wait a little before sending again."
    } else if has(&["MESSAGE_EMPTY", "MEDIA_EMPTY", "MEDIA_INVALID", "ENTITY_BOUNDS_INVALID", "ENTITY_MENTION_USER_INVALID"]) {
        "Telegram couldn't take this message."
    } else {
        return None;
    })
}

/// An error of a send, an edit or a deletion as the engine reports it.
pub(crate) fn send_err(e: impl std::fmt::Display) -> crate::engine::EngineError {
    let s = e.to_string();
    crate::engine::EngineError::msg(plain(&s).map(str::to_string).unwrap_or(s))
}

/// An edit that changes nothing: Telegram says so with an error, but there is nothing to fail.
pub(crate) fn not_modified(e: &str) -> bool {
    e.contains("MESSAGE_NOT_MODIFIED")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_read_as_sentences() {
        let p = |s: &str| plain(&format!("request error: rpc error 400: {s} caused by messages.sendMessage"));
        assert_eq!(p("CHAT_WRITE_FORBIDDEN"), Some("You can't send messages in this chat."));
        assert_eq!(p("CHAT_SEND_PLAIN_FORBIDDEN"), Some("You can't send messages in this chat."));
        assert_eq!(p("CHAT_SEND_STICKERS_FORBIDDEN"), Some("This chat doesn't allow this kind of message."));
        assert_eq!(p("YOU_BLOCKED_USER"), Some("You blocked this person. Unblock them to send a message."));
        assert_eq!(p("USER_IS_BLOCKED"), Some("This person doesn't accept your messages."));
        assert_eq!(p("TOPIC_CLOSED"), Some("This topic is closed."));
        assert_eq!(p("SLOWMODE_WAIT (value: 30)"), Some("Slow mode is on: wait a little before sending again."));
        assert_eq!(p("MESSAGE_TOO_LONG"), Some("This message is too long for Telegram."));
        assert_eq!(p("PEER_ID_INVALID"), None);
        // Connection errors keep their text (the engine tries them again).
        assert_eq!(plain("request error: read error, IO failed: connection reset"), None);
        assert_eq!(send_err("rpc error 403: TOPIC_CLOSED").to_string(), "This topic is closed.");
        assert!(not_modified("rpc error 400: MESSAGE_NOT_MODIFIED"));
    }
}
