// Calls, for the app's call screen: WhatsApp and Instagram voice and H.264 video calls; Messenger rings
// (call IDs "msgr:<conference>", see messenger/call.rs); Telegram calls (signaling and the
// end-to-end key, no sound yet, see tg/call.rs); Discord DM calls with DAVE (dc_call.rs).

use crate::engine::{Engine, EngineError};

type R<T> = Result<T, EngineError>;

#[uniffi::export]
impl Engine {
    pub fn start_call(&self, room_id: String) -> R<String> {
        self.place_call(room_id, false)
    }

    pub fn start_video_call(&self, room_id: String) -> R<String> {
        self.place_call(room_id, true)
    }

    pub fn answer_call(&self, id: String) -> R<()> {
        if crate::ig::call::is_call(&id) {
            let ig = self.ig_of_call(&id);
            return self.rt.block_on(async move { ig.answer_call(&id).await });
        }
        if crate::dc::call::is_call(&id) {
            let dc = self.dc_of_call(&id);
            return self.rt.block_on(async move { dc.answer_call(&id).await });
        }
        if is_msgr(&id) {
            return self.msgr_of_call(&id).answer_call(&id);
        }
        if crate::tg::is_call(&id) {
            let tg = self.tg_of_call(&id);
            return self.rt.block_on(async move { tg.answer_call(&id).await });
        }
        let wa = self.wa_of_call(&id);
        self.rt.block_on(async move { wa.answer_call(&id).await })
    }

    /// Declines a ringing call, or hangs up.
    pub fn decline_call(&self, id: String) -> R<()> {
        if crate::ig::call::is_call(&id) {
            let ig = self.ig_of_call(&id);
            return self.rt.block_on(async move { ig.decline_call(&id).await });
        }
        if crate::dc::call::is_call(&id) {
            let dc = self.dc_of_call(&id);
            return self.rt.block_on(async move { dc.decline_call(&id).await });
        }
        if is_msgr(&id) {
            return self.msgr_of_call(&id).decline_call(&id);
        }
        if crate::tg::is_call(&id) {
            let tg = self.tg_of_call(&id);
            return self.rt.block_on(async move { tg.decline_call(&id).await });
        }
        let wa = self.wa_of_call(&id);
        self.rt.block_on(async move { wa.decline_call(&id).await })
    }

    pub fn set_call_muted(&self, id: String, muted: bool) -> R<()> {
        if crate::ig::call::is_call(&id) {
            self.ig_of_call(&id).set_call_muted(&id, muted);
            return Ok(());
        }
        if crate::dc::call::is_call(&id) {
            self.dc_of_call(&id).set_call_muted(&id, muted);
            return Ok(());
        }
        if is_msgr(&id) {
            // No sound goes through a Messenger call yet (messenger/call.rs): nothing was cut,
            // so it isn't said to be.
            return Err(EngineError::msg("Messenger calls can't be muted yet"));
        }
        if crate::tg::is_call(&id) {
            self.tg_of_call(&id).set_call_muted(&id, muted);
            return Ok(());
        }
        let wa = self.wa_of_call(&id);
        self.rt.block_on(async move { wa.set_call_muted(&id, muted).await })
    }

    /// Our camera on or off during a call: on answers the peer's request to switch to video,
    /// or upgrades an audio call; off stops our picture and keeps the peer's.
    pub fn set_call_camera(&self, id: String, on: bool) -> R<()> {
        if crate::ig::call::is_call(&id) {
            return self.ig_of_call(&id).set_call_camera(&id, on);
        }
        if is_msgr(&id) || crate::tg::is_call(&id) || crate::dc::call::is_call(&id) {
            return Err(EngineError::msg("video calls on this network aren't supported yet"));
        }
        let wa = self.wa_of_call(&id);
        self.rt.block_on(async move { wa.set_call_camera(&id, on).await })
    }

    /// 16 kHz mono PCM in (the microphone), the same amount out (the other side).
    pub fn call_audio(&self, id: String, mic: Vec<u8>) -> Option<Vec<u8>> {
        let samples = if mic.is_empty() { crate::link::voice::FRAME } else { mic.len() / 2 };
        // Computer: a call the phone runs: its sound crosses the link, if it was placed or
        // answered here (one answered on the phone stays on the phone).
        if self.link.voice.is_hosted(&id) {
            if !self.link.voice.is_mine(&id) {
                return None;
            }
            self.link.voice_send(&id, &mic);
            return Some(self.link.voice.take(&id, samples));
        }
        // Phone: the computer has this call's sound; the phone's own speaker stays quiet.
        if self.link.voice.is_relayed(&id) {
            return Some(vec![0; samples * 2]);
        }
        if crate::tg::is_call(&id) {
            return crate::tg::call_audio(&id, &mic);
        }
        if crate::dc::call::is_call(&id) {
            return crate::dc::call::call_audio(&id, &mic);
        }
        if crate::ig::call::is_call(&id) {
            return crate::ig::call::call_audio(&id, &mic);
        }
        crate::wa::call_audio(&id, &mic)
    }

    /// Phone: the paired computer placed or answered this call and has its sound: the phone's
    /// own microphone and speaker stay out of it.
    pub fn call_on_computer(&self, id: String) -> bool {
        self.link.voice.is_relayed(&id)
    }

    pub fn call_sends_video(&self, id: String) -> bool {
        if crate::ig::call::is_call(&id) {
            return crate::ig::call::call_sends_video(&id);
        }
        crate::wa::call_sends_video(&id)
    }

    pub fn call_video_codec(&self, id: String) -> String {
        if crate::ig::call::is_call(&id) {
            return crate::ig::call::call_video_codec(&id);
        }
        crate::wa::call_video_codec(&id)
    }

    pub fn call_video_keyframe(&self, id: String) {
        if crate::ig::call::is_call(&id) {
            return crate::ig::call::call_video_keyframe(&id);
        }
        crate::wa::call_video_keyframe(&id)
    }

    pub fn call_video_receive(&self, id: String) -> Option<Vec<u8>> {
        if crate::ig::call::is_call(&id) {
            return crate::ig::call::call_video_receive(&id);
        }
        crate::wa::call_video_receive(&id)
    }

    pub fn call_video_rotation(&self, id: String) -> i64 {
        // Instagram's pictures come upright (the senders turn them before encoding).
        if crate::ig::call::is_call(&id) {
            return 0;
        }
        crate::wa::call_video_rotation(&id)
    }

    /// The bitrate the app's camera encoder should run at for this call, in bits a second,
    /// following the peer's reports of loss and the call's send queue (WhatsApp). 0: no advice,
    /// the app keeps its own fixed rate (Instagram, Signal).
    pub fn call_video_bitrate(&self, id: String) -> i64 {
        if crate::ig::call::is_call(&id) {
            return 0;
        }
        crate::wa::call_video_bitrate(&id)
    }

    pub fn call_video_send(&self, id: String, au: Vec<u8>, dur_micros: i64) -> bool {
        let _ = dur_micros;
        if crate::ig::call::is_call(&id) {
            return crate::ig::call::call_video_send(&id, au);
        }
        crate::wa::call_video_send(&id, au)
    }
}

impl Engine {
    fn place_call(&self, room_id: String, video: bool) -> R<String> {
        let (network, _, portal) = self.portal(&room_id)?;
        if network == crate::messenger::NET {
            return self.msgr_of(&room_id).start_call(&portal);
        }
        // Instagram: voice or video (H.264), through Meta's call server.
        if network == "instagram" {
            let ig = self.ig_of(&room_id);
            let room = room_id.clone();
            return self.rt.block_on(async move { ig.start_call(&portal, &room, video).await });
        }
        // Discord: voice only (video isn't carried yet).
        if network == "discord" {
            let dc = self.dc_of(&room_id);
            return self.rt.block_on(async move { dc.start_call(&portal).await });
        }
        if network != "whatsapp" && network != crate::tg::NET {
            return Err(EngineError::msg("Calls on this network aren't supported yet."));
        }
        let name: String = self
            .inbox
            .db()
            .query_row("SELECT name FROM room WHERE room_id=?", [&room_id], |r| r.get(0))
            .unwrap_or_default();
        if network == crate::tg::NET {
            // Voice only: Telegram video isn't carried (nor its sound yet).
            let tg = self.tg_of(&room_id);
            return self.rt.block_on(async move { tg.start_call(&portal, &name).await });
        }
        let wa = self.wa_of(&room_id);
        self.rt.block_on(async move { wa.start_call(&portal, &name, video).await })
    }
}

fn is_msgr(id: &str) -> bool {
    id.starts_with("msgr:")
}
