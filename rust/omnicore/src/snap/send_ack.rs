//! One ordinary text sent with CreateContentMessage, and the server's acknowledgement for it:
//! the message counts as sent only when the answer names this request, this conversation and
//! a server message ID.

use super::fidelius::{Seal, Sealed};
use super::wire::{Value, WireResult, bytes, frame, only, packet, put_bytes, put_id, put_num, raw_id, unary};

/// CreateContentMessage for one text to one conversation: encrypted for `recipients`, as Snapchat
/// Web sends its texts, or in clear, the envelope and the destination saying so.
/// `resolution` is the client's request ID echoed by the answer; `attempt` identifies this try.
pub(crate) fn text_request(
    sender: &str,
    conversation: &str,
    version: i64,
    text: &str,
    resolution: u64,
    attempt: [u8; 16],
    reply_to: Option<i64>,
    recipients: Option<&dyn Seal>,
) -> WireResult<Vec<u8>> {
    if resolution == 0 {
        return Err("empty Snapchat send request ID");
    }
    if text.trim().is_empty() {
        return Err("empty Snapchat text");
    }
    let mut room = Vec::new();
    put_id(&mut room, 1, conversation)?;
    if let Ok(v) = u64::try_from(version)
        && v > 0
    {
        put_num(&mut room, 2, v);
    }
    let mut body_text = Vec::new();
    put_bytes(&mut body_text, 1, text.as_bytes());
    let mut contents = Vec::new();
    put_bytes(&mut contents, 2, &body_text);
    let Sealed { encryption, keys, contents } = match recipients {
        Some(r) => r.seal(&contents)?,
        None => Sealed::clear(contents),
    };
    let mut destination = Vec::new();
    put_bytes(&mut destination, 1, &room);
    put_bytes(&mut destination, 99, &keys);
    let mut envelope = Vec::new();
    put_num(&mut envelope, 2, 1);
    put_bytes(&mut envelope, 3, &encryption);
    put_bytes(&mut envelope, 4, &contents);
    put_num(&mut envelope, 7, 2); // SavePolicy::LIFETIME: a text can be saved in the chat

    let mut attempt_id = Vec::new();
    put_bytes(&mut attempt_id, 1, &attempt);
    let mut blizzard = Vec::new();
    put_bytes(&mut blizzard, 1, &attempt_id);

    let mut body = Vec::new();
    put_id(&mut body, 1, sender)?;
    put_num(&mut body, 2, resolution);
    put_bytes(&mut body, 3, &destination);
    put_bytes(&mut body, 4, &envelope);
    if let Some(qid) = reply_to.filter(|id| *id > 0) {
        let mut reply_info = Vec::new();
        put_num(&mut reply_info, 1, qid as u64);
        let mut feature = Vec::new();
        put_bytes(&mut feature, 6, &reply_info); // FeatureAttachment.replyMessageInfo
        put_bytes(&mut body, 6, &feature);
    }
    put_bytes(&mut body, 8, &blizzard);
    packet(body)
}

fn uint(data: &[u8], field: u32) -> WireResult<Option<u64>> {
    match only(data, field)? {
        None => Ok(None),
        Some(Value::Varint(value)) => Ok(Some(value)),
        Some(_) => Err("invalid numeric field in Snapchat send exchange"),
    }
}

fn conversation_matches(data: &[u8], field: u32, expected: &[u8; 16]) -> WireResult<bool> {
    let Some(uuid) = bytes(data, field)? else {
        return Ok(false);
    };
    if bytes(uuid, 1)? != Some(expected.as_slice()) {
        return Err("Snapchat send conversation mismatch");
    }
    Ok(true)
}

fn reconcile(outer: Option<u64>, nested: Option<u64>) -> WireResult<Option<u64>> {
    if matches!((outer, nested), (Some(a), Some(b)) if a != b) {
        return Err("inconsistent Snapchat send result");
    }
    Ok(outer.or(nested))
}

/// A successful unary RPC may still contain a refusal for the destination. Only return an ID
/// when the response explicitly confirms success for this request and this conversation.
/// The returned ID fits the message identifier used by DeltaSync and the inbox.
pub(crate) fn decode_send_ack(response: &[u8], expected_resolution_id: u64, conversation_id: &str) -> WireResult<i64> {
    decode_send_ack_version(response, expected_resolution_id, conversation_id).map(|(id, _)| id)
}

/// Same as `decode_send_ack`, also returning the updated conversation version when reported by the server.
pub(crate) fn decode_send_ack_version(
    response: &[u8],
    expected_resolution_id: u64,
    conversation_id: &str,
) -> WireResult<(i64, Option<i64>)> {
    let reply = unary(response)?;
    if expected_resolution_id == 0 || uint(reply, 1)? != Some(expected_resolution_id) {
        return Err("Snapchat send request ID mismatch");
    }
    let result = bytes(reply, 2)?.ok_or("missing Snapchat destination result")?;
    if uint(result, 2)? != Some(1) || bytes(result, 3)?.is_some() || uint(result, 4)?.unwrap_or(0) != 0 {
        return Err("Snapchat did not confirm this destination");
    }
    if only(result, 13)?.is_some() || only(result, 14)?.is_some() {
        return Err("unexpected Snapchat send destination type");
    }

    // A conversation result can carry the same fields in the result itself and its typed arm.
    // Check both when present, including any redundant destination or conversation version.
    let conversation = raw_id(conversation_id)?;
    let nested = bytes(result, 12)?.unwrap_or_default();
    let outer_matches = conversation_matches(result, 1, &conversation)?;
    let nested_matches = conversation_matches(nested, 1, &conversation)?;
    if !outer_matches && !nested_matches {
        return Err("missing Snapchat send destination ID");
    }
    let version = reconcile(uint(result, 5)?, uint(nested, 2)?)?
        .and_then(|v| i64::try_from(v).ok())
        .filter(|v| *v > 0);
    let id = reconcile(uint(result, 6)?, uint(nested, 3)?)?
        .filter(|id| *id > 0)
        .ok_or("missing Snapchat server message ID")?;
    let id = i64::try_from(id).map_err(|_| "Snapchat server message ID out of range")?;
    Ok((id, version))
}

/// Check a captured request and response together, using the independently selected room.
/// This inspects only the envelope type and destination; the chat contents stay opaque.
/// Used by the tests and by `examples/snap_send_check.rs`.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn verify_text_exchange(mut request: &[u8], response: &[u8], conversation_id: &str) -> WireResult<i64> {
    let (flag, body) = frame(&mut request)?;
    if flag != 0 || !request.is_empty() {
        return Err("expected one Snapchat request data frame");
    }
    let resolution = uint(body, 2)?.ok_or("missing Snapchat send request ID")?;
    let destination = bytes(body, 3)?.ok_or("missing Snapchat request destination")?;
    if only(destination, 2)?.is_some() || only(destination, 3)?.is_some() {
        return Err("unexpected Snapchat request destination type");
    }
    let room = bytes(destination, 1)?.ok_or("missing Snapchat request conversation")?;
    if !conversation_matches(room, 1, &raw_id(conversation_id)?)? {
        return Err("missing Snapchat request conversation ID");
    }
    let envelope = bytes(body, 4)?.ok_or("missing Snapchat request content envelope")?;
    if uint(envelope, 2)? != Some(1) || bytes(envelope, 4)?.is_none_or(<[u8]>::is_empty) {
        return Err("expected ordinary Snapchat chat content");
    }
    decode_send_ack(response, resolution, conversation_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOM: &str = "11557799-abcd-43ff-a4ab-010203040506";
    const OTHER: &str = "11557799-abcd-43ff-a4ab-010203040507";
    const RESOLUTION: u64 = u64::MAX - 4;
    const MESSAGE: u64 = 129;

    fn uuid(id: &str) -> Vec<u8> {
        let mut buf = Vec::new();
        put_bytes(&mut buf, 1, &raw_id(id).unwrap());
        buf
    }

    fn receipt(outer_room: &str, outer_id: u64, nested_room: &str, nested_id: u64) -> Vec<u8> {
        let mut result = Vec::new();
        put_num(&mut result, 2, 1);
        if !outer_room.is_empty() {
            put_bytes(&mut result, 1, &uuid(outer_room));
        }
        if outer_id != 0 {
            put_num(&mut result, 6, outer_id);
        }
        if !nested_room.is_empty() || nested_id != 0 {
            let mut nested = Vec::new();
            if !nested_room.is_empty() {
                put_bytes(&mut nested, 1, &uuid(nested_room));
            }
            if nested_id != 0 {
                put_num(&mut nested, 3, nested_id);
            }
            put_bytes(&mut result, 12, &nested);
        }
        result
    }

    fn response(results: &[Vec<u8>], resolution: u64, grpc_status: u8) -> Vec<u8> {
        let mut body = Vec::new();
        put_num(&mut body, 1, resolution);
        for result in results {
            put_bytes(&mut body, 2, result);
        }
        let mut raw = packet(body).unwrap();
        let mut trailers = packet(format!("grpc-status: {grpc_status}\r\n").into_bytes()).unwrap();
        trailers[0] = 0x80;
        raw.extend(trailers);
        raw
    }

    fn request(conversations: &[&str], resolution: u64, kind: u64) -> Vec<u8> {
        let mut body = Vec::new();
        put_num(&mut body, 2, resolution);
        for id in conversations {
            let mut room = Vec::new();
            put_bytes(&mut room, 1, &uuid(id));
            let mut destination = Vec::new();
            put_bytes(&mut destination, 1, &room);
            put_bytes(&mut body, 3, &destination);
        }
        let mut envelope = Vec::new();
        put_num(&mut envelope, 2, kind);
        put_bytes(&mut envelope, 4, b"opaque test payload");
        put_bytes(&mut body, 4, &envelope);
        packet(body).unwrap()
    }

    #[test]
    fn correlates_flat_nested_and_redundant_single_conversation_receipts() {
        let request = request(&[ROOM], RESOLUTION, 1);
        for result in [
            receipt(ROOM, MESSAGE, "", 0),
            receipt("", 0, ROOM, MESSAGE),
            receipt(ROOM, MESSAGE, ROOM, MESSAGE),
        ] {
            let raw = response(&[result], RESOLUTION, 0);
            assert_eq!(verify_text_exchange(&request, &raw, ROOM), Ok(MESSAGE as i64));
        }
    }

    #[test]
    fn rejects_wrong_destinations_ambiguous_ids_and_repeated_results() {
        for result in [
            receipt(ROOM, MESSAGE, OTHER, MESSAGE),
            receipt(OTHER, MESSAGE, ROOM, MESSAGE),
            receipt(ROOM, MESSAGE, ROOM, MESSAGE + 1),
            receipt(ROOM, 0, ROOM, 0),
            receipt("", MESSAGE, "", 0),
            receipt(ROOM, u64::MAX, "", 0),
        ] {
            assert!(decode_send_ack(&response(&[result], RESOLUTION, 0), RESOLUTION, ROOM).is_err());
        }
        let valid = receipt(ROOM, MESSAGE, "", 0);
        let mut variant = valid.clone();
        put_bytes(&mut variant, 13, &[]);
        let mut duplicate_id = valid.clone();
        put_num(&mut duplicate_id, 6, MESSAGE);
        for results in [vec![], vec![variant], vec![duplicate_id], vec![valid.clone(), valid]] {
            assert!(decode_send_ack(&response(&results, RESOLUTION, 0), RESOLUTION, ROOM).is_err());
        }
    }

    #[test]
    fn refuses_failed_rpc_failed_destination_and_unrelated_request() {
        let valid = receipt(ROOM, MESSAGE, "", 0);
        let mut conflict = valid.clone();
        put_bytes(&mut conflict, 3, &[]);
        let mut retryable = valid.clone();
        put_num(&mut retryable, 4, 1);
        // The protobuf default for an absent success flag is false.
        let mut no_success = Vec::new();
        put_bytes(&mut no_success, 1, &uuid(ROOM));
        put_num(&mut no_success, 6, MESSAGE);
        for result in [conflict, retryable, no_success] {
            assert!(decode_send_ack(&response(&[result], RESOLUTION, 0), RESOLUTION, ROOM).is_err());
        }
        for (resolution, status) in [(RESOLUTION - 1, 0), (RESOLUTION, 7), (0, 0)] {
            assert!(decode_send_ack(&response(std::slice::from_ref(&valid), resolution, status), RESOLUTION, ROOM).is_err());
        }
        let raw = response(&[valid], RESOLUTION, 0);
        for req in [
            request(&[OTHER], RESOLUTION, 1),
            request(&[ROOM, ROOM], RESOLUTION, 1),
            request(&[ROOM], RESOLUTION, 0),
            request(&[ROOM], RESOLUTION - 1, 1),
            [request(&[ROOM], RESOLUTION, 1), vec![0]].concat(),
        ] {
            assert!(verify_text_exchange(&req, &raw, ROOM).is_err());
        }
    }

    #[test]
    fn built_text_request_is_a_plain_chat_to_one_room_and_reads_back() {
        const ME: &str = "aabbccdd-0000-4000-8000-000000000001";
        let raw = text_request(ME, ROOM, 42, "Bonjour", RESOLUTION, [7; 16], None, None).unwrap();
        // The answer for this request and room confirms it, and nothing else does.
        let ack = response(&[receipt(ROOM, MESSAGE, "", 0)], RESOLUTION, 0);
        assert_eq!(verify_text_exchange(&raw, &ack, ROOM), Ok(MESSAGE as i64));
        assert!(verify_text_exchange(&raw, &ack, OTHER).is_err());
        let mut data = raw.as_slice();
        let (_, body) = frame(&mut data).unwrap();
        assert_eq!(bytes(bytes(body, 1).unwrap().unwrap(), 1).unwrap(), Some(raw_id(ME).unwrap().as_slice()));
        let destination = bytes(body, 3).unwrap().unwrap();
        assert_eq!(uint(bytes(destination, 1).unwrap().unwrap(), 2), Ok(Some(42)));
        assert_eq!(bytes(bytes(destination, 99).unwrap().unwrap(), 3).unwrap(), Some(&[][..]));
        // The envelope reads back as the same text through the received-chat decoder.
        let envelope = bytes(body, 4).unwrap().unwrap();
        assert_eq!(
            super::super::chat_text::decode_chat(envelope).unwrap(),
            Some(super::super::wire::ChatBody::Text("Bonjour".into()))
        );
        // As Snapchat Web's texts: a save policy (2, LIFETIME), and no field 6.
        assert_eq!((bytes(envelope, 6), uint(envelope, 7)), (Ok(None), Ok(Some(2))));
        let attempt = bytes(bytes(body, 8).unwrap().unwrap(), 1).unwrap().unwrap();
        assert_eq!(bytes(attempt, 1).unwrap(), Some(&[7u8; 16][..]));
    }

    #[test]
    fn refuses_to_build_an_empty_or_unaddressed_text() {
        const ME: &str = "aabbccdd-0000-4000-8000-000000000001";
        assert!(text_request(ME, ROOM, 0, " ", RESOLUTION, [1; 16], None, None).is_err());
        assert!(text_request(ME, ROOM, 0, "x", 0, [1; 16], None, None).is_err());
        assert!(text_request(ME, "not-a-room", 0, "x", RESOLUTION, [1; 16], None, None).is_err());
        // An unknown version is left out rather than sent as zero.
        let raw = text_request(ME, ROOM, 0, "x", RESOLUTION, [1; 16], None, None).unwrap();
        let mut data = raw.as_slice();
        let (_, body) = frame(&mut data).unwrap();
        let room = bytes(bytes(body, 3).unwrap().unwrap(), 1).unwrap().unwrap();
        assert_eq!(uint(room, 2), Ok(None));
    }
}
