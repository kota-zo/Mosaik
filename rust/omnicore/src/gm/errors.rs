//! Google's error answers (an `ErrorResponse`: a type, a message, and classes, one of which may
//! be a `TachyonError` with a code of its own), read to tell the user why a pairing was refused
//! when Google says so, rather than a bare HTTP status.
//!
//! Written from the behaviour of Google Messages for web, with mautrix-gmessages (AGPL) read as
//! a description only.

use serde_json::Value;

use super::pblite;
use crate::tt::pb::Msg;

const TACHYON_ERROR: &str = "type.googleapis.com/google.internal.communications.instantmessaging.v1.TachyonError";

/// Google's gRPC status "permission denied".
const PERMISSION_DENIED: i64 = 7;
/// The Tachyon code Google adds to a permission refusal when it wants an extra security check
/// (attestation) this client can't give.
const ATTESTATION_REQUIRED: i64 = 49;

pub const ATTESTATION_TEXT: &str =
    "Google asked for an extra security check that can't be done here right now. Open Google Messages on your phone, then try again later.";
pub const NO_PERMISSION_TEXT: &str =
    "Google doesn't let this account pair with Google Messages for web. This happens with work, school and supervised accounts: try a personal Google account.";

#[derive(Debug, Default, PartialEq)]
pub struct GoogleError {
    pub kind: i64,
    pub message: String,
    /// The TachyonError's code, 0 when there is none.
    pub tachyon: i64,
}

impl GoogleError {
    /// An error body, as pblite (JSON) or binary protobuf. The basic form, with only a type
    /// and a message, reads the same way (its classes are simply absent).
    pub fn parse(body: &[u8]) -> Option<GoogleError> {
        let e = match serde_json::from_slice::<Value>(body) {
            Ok(v) if v.is_array() => {
                let classes = pblite::f(&v, 3).and_then(Value::as_array).cloned().unwrap_or_default();
                let tachyon = classes
                    .iter()
                    .find(|c| pblite::string(c, 1) == TACHYON_ERROR)
                    .and_then(|c| pblite::f(c, 2))
                    .map(|t| pblite::int(t, 1))
                    .unwrap_or(0);
                GoogleError { kind: pblite::int(&v, 1), message: pblite::string(&v, 2), tachyon }
            }
            Ok(_) => return None,
            Err(_) => {
                let m = Msg::parse(body);
                let tachyon = m.all(3).into_iter().map(Msg::parse).find(|c| c.str(1) == TACHYON_ERROR).map(|c| c.msg(2).num(1) as i64).unwrap_or(0);
                GoogleError { kind: m.num(1) as i64, message: m.str(2), tachyon }
            }
        };
        // An answer that isn't an error at all has no message.
        (!e.message.is_empty()).then_some(e)
    }

    /// What to tell the user when Google refused a pairing for a reason of its own.
    pub fn pairing_refusal(&self) -> Option<&'static str> {
        match (self.kind, self.tachyon) {
            (PERMISSION_DENIED, ATTESTATION_REQUIRED) => Some(ATTESTATION_TEXT),
            (PERMISSION_DENIED, _) => Some(NO_PERMISSION_TEXT),
            _ => None,
        }
    }
}

/// The refusal text for an error answer of Google's, if it is one we know.
pub fn pairing_refusal(body: &[u8]) -> Option<&'static str> {
    GoogleError::parse(body).and_then(|e| e.pairing_refusal())
}

/// Whether an error text is one of the refusals above (kept as is, not replaced by a generic
/// "the phone didn't answer").
pub fn is_refusal(text: &str) -> bool {
    text == ATTESTATION_TEXT || text == NO_PERMISSION_TEXT
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tt::pb;

    #[test]
    fn error_49_is_told_apart_from_a_plain_refusal() {
        let v = br#"[7,"The caller does not have permission",[["type.googleapis.com/google.internal.communications.instantmessaging.v1.TachyonError",[49]]]]"#;
        let e = GoogleError::parse(v).unwrap();
        assert_eq!((e.kind, e.tachyon), (7, 49));
        assert_eq!(pairing_refusal(v), Some(ATTESTATION_TEXT));
        // The same refusal without the code: the account itself can't pair.
        let v = br#"[7,"The caller does not have permission"]"#;
        assert_eq!(pairing_refusal(v), Some(NO_PERMISSION_TEXT));
        // Another code under the same type is still a permission refusal, not error 49.
        let v = br#"[7,"The caller does not have permission",[["type.googleapis.com/google.internal.communications.instantmessaging.v1.TachyonError",[1]]]]"#;
        assert_eq!(pairing_refusal(v), Some(NO_PERMISSION_TEXT));
    }

    #[test]
    fn other_errors_are_not_refusals() {
        let v = br#"[5,"Requested entity was not found.",[["type.googleapis.com/google.internal.communications.instantmessaging.v1.TachyonError",[1]]]]"#;
        let e = GoogleError::parse(v).unwrap();
        assert_eq!((e.kind, e.tachyon, e.message.as_str()), (5, 1, "Requested entity was not found."));
        assert_eq!(e.pairing_refusal(), None);
        assert!(GoogleError::parse(b"<html>502</html>").is_none());
        assert!(GoogleError::parse(b"").is_none());
    }

    #[test]
    fn binary_error_bodies_are_read_too() {
        let mut t = vec![];
        pb::num(&mut t, 1, 49);
        let mut class = vec![];
        pb::bytes(&mut class, 1, TACHYON_ERROR.as_bytes());
        pb::bytes(&mut class, 2, &t);
        let mut body = vec![];
        pb::num(&mut body, 1, 7);
        pb::bytes(&mut body, 2, b"The caller does not have permission");
        pb::bytes(&mut body, 3, &class);
        assert_eq!(pairing_refusal(&body), Some(ATTESTATION_TEXT));
        // The basic form: a type and a message only.
        let mut basic = vec![];
        pb::num(&mut basic, 1, 7);
        pb::bytes(&mut basic, 2, b"The caller does not have permission");
        assert_eq!(pairing_refusal(&basic), Some(NO_PERMISSION_TEXT));
    }
}
