//! A run of the bridge's own code against a lab session, one step at a time, in one chat only.
//! Nothing is synced, marked seen or saved unless a step says so; prints counts and shapes, never
//! an ID of a person, a key or a text.
//!
//! `SNAP_COOKIES`: the cookie header, in a 0600 file. `SNAP_LAB`: a private folder kept between
//! runs (this device's key, the chat). `SNAP_CHAT`: a file with the chat's ID. `SNAP_DO`: the
//! steps, one per line:
//!
//! - `devices`: the account's devices, against the last run's; this device's key must
//!   already be registered: a run never registers one (`transport::rpc` refuses to, in tests).
//! - `text TEXT`, `reply ID TEXT`, `snap FILE SECS W H`, `photo FILE W H`, `video FILE MS W H`,
//!   `clip FILE SECS MS W H` (a video Snap), `voice FILE MS`, `sticker FILE W H`.
//! - `look ID`: how a message is encrypted, and whether it reads here.
//! - `save ID`, `react ID EMOJI`, `unreact ID EMOJI`: only on a text of ours that says it is a test.
use super::*;

const OURS: &str = "Test Mosaik";

struct Quiet;
impl crate::inbox::ChangeListener for Quiet {
    fn on_change(&self, _: String) {}
}

/// The bridge's own log lines, but the one that names the devices of a message.
struct Printed;
impl log::Log for Printed {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }
    fn log(&self, r: &log::Record<'_>) {
        let line = r.args().to_string();
        if r.target().starts_with("omnicore::snap") && !line.contains("entries [") {
            println!("  log: {line}");
        }
    }
    fn flush(&self) {}
}

struct Lab {
    snap: Arc<Snap>,
    chat: String,
    dir: PathBuf,
    http: wreq::Client,
    access: Access,
}

impl Lab {
    async fn window(&self, id: i64) -> Vec<u8> {
        let body = wire::query_window_request(&self.chat, id, 5).unwrap();
        transport::rpc(&self.http, &self.access, Endpoint::QueryMessageWindow, body).await.unwrap()
    }

    /// The message as Snapchat has it, and its body as this device reads it.
    async fn look(&self, id: i64) -> Option<(bool, ChatBody)> {
        let raw = self.window(id).await;
        let me = wire::raw_id(&self.access.me).unwrap();
        let device = self.snap.fidelius_snapshot();
        let keys = self.snap.friend_keys.lock().unwrap().as_ref().map(|k| k.1.clone()).unwrap_or_default();
        let found = wire::window_envelopes(&raw).unwrap().into_iter().find(|m| m.0 == id);
        let Some((_, envelope, destination, sender)) = found else {
            println!("  {id}: not there");
            return None;
        };
        let arm = |data: &[u8]| -> Vec<u32> { wire::Fields::new(data).flatten().map(|f| f.0).collect() };
        let mode = wire::bytes(envelope, 3).unwrap().unwrap_or_default();
        let how = wire::bytes(destination, 99).unwrap().unwrap_or_default();
        let wrapped = wire::bytes(how, 5).unwrap().unwrap_or_default();
        let ids: Vec<&[u8]> = wire::Fields::new(wrapped)
            .flatten()
            .filter_map(|f| match f {
                (1, wire::Value::Bytes(d)) => wire::bytes(d, 1).ok()?,
                _ => None,
            })
            .collect();
        let of = |mine: bool| {
            keys.iter()
                .filter(|(who, _)| (**who == me) == mine)
                .flat_map(|(_, d)| d.iter().flatten())
                .filter(|d| ids.contains(&&d.key_id()[..]))
                .count()
        };
        let body = chat_text::decode_envelope_with_fidelius(envelope, destination, sender, &me, device.as_ref()).unwrap()?;
        println!(
            "  {id}: from us {}, kind {:?}, encryption {:?}, destination {:?}, {} device(s): {} of ours, {} of the other's; reads here as {}",
            sender == me,
            wire::only(envelope, 2).unwrap().map(|v| matches!(v, wire::Value::Varint(1))),
            arm(mode),
            arm(how),
            ids.len(),
            of(true),
            of(false),
            match &body {
                ChatBody::Text(t) => format!("a text of {} letters, a test: {}", t.chars().count(), t.starts_with(OURS)),
                ChatBody::Snap { viewable, is_video, timer_secs, .. } => format!("a Snap, viewable {viewable}, video {is_video}, timer {timer_secs:?}"),
                ChatBody::DeviceEncrypted => "nothing (encrypted)".into(),
                _ => "something else".into(),
            }
        );
        Some((sender == me, body))
    }

    async fn ours(&self, id: i64) -> bool {
        let ours = matches!(self.look(id).await, Some((true, ChatBody::Text(t))) if t.starts_with(OURS));
        if !ours {
            println!("  not one of our test texts: left alone");
        }
        ours
    }

    async fn devices(&self) {
        self.snap.read_friend_keys(&self.http, &self.access).await.unwrap();
        let me = wire::raw_id(&self.access.me).unwrap();
        let now: BTreeSet<String> = {
            let keys = self.snap.friend_keys.lock().unwrap();
            keys.as_ref().unwrap().1[&me].iter().flatten().map(|d| B64.encode(d.key_id())).collect()
        };
        let file = self.dir.join("devices.json");
        let before: Option<BTreeSet<String>> = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok());
        let ours = self.snap.fidelius_snapshot().map(|d| B64.encode(d.primary_key_id())).unwrap();
        println!("  {} device(s), Mosaik's own among them: {}", now.len(), now.contains(&ours));
        if let Some(before) = before {
            println!("  since the last time: {} new, {} gone", now.difference(&before).count(), before.difference(&now).count());
        }
        std::fs::write(file, serde_json::to_vec(&now).unwrap()).unwrap();
    }
}

#[test]
#[ignore = "acts on a real chat, from a lab Snapchat session"]
fn acts_in_one_chat() {
    let var = |name: &str| std::env::var(name).expect(name);
    let cookies = transport::account_cookies(&std::fs::read_to_string(var("SNAP_COOKIES")).unwrap()).unwrap();
    let chat = std::fs::read_to_string(var("SNAP_CHAT")).unwrap().trim().to_string();
    let dir = PathBuf::from(var("SNAP_LAB"));
    if log::set_logger(&Printed).is_ok() {
        log::set_max_level(log::LevelFilter::Info);
    }
    assert!(dir.join("snapchat-fidelius.json").exists(), "the lab's key");
    let inbox = Arc::new(Inbox::open(&dir, Arc::new(Quiet)).unwrap());
    inbox.set_setting("snap.encrypt_sends", "1");
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    rt.block_on(async move {
        let snap = Snap::new(inbox, dir.clone(), 0);
        assert!(snap.fidelius_snapshot().unwrap().registered_at_ms > 0, "the lab's key, registered");
        let http = snap.http().unwrap();
        let access = snap.authorize(&http, &cookies).await.unwrap();
        let me = access.me.clone();
        // In memory only: the session is the browser's.
        snap.run.lock().unwrap().account = Some(Account { id: me.clone(), cookies });
        let raw = {
            let body = wire::delta_request(&me, &chat, None, 0).unwrap();
            transport::rpc(&http, &access, Endpoint::Delta, body).await.unwrap()
        };
        let page = snap.read_page(&http, &access, Method::DeltaSync, &raw).await.unwrap();
        let version = page.conversations.iter().find(|c| c.id == chat).and_then(|c| c.version);
        let with = page.conversations.iter().find(|c| c.id == chat).map(|c| (c.is_group, c.participants.len()));
        assert_eq!(with.map(|w| w.1), Some(2), "a chat with one person");
        println!("chat read: {} message(s), group {:?}, version known {}", page.messages.len(), with.unwrap().0, version.is_some());
        snap.apply(&me, page, false).unwrap();
        snap.note_version(&chat, version);
        assert!(one_to_one_peer(&snap.inbox, &me, &chat).is_some());
        let lab = Lab { snap: snap.clone(), chat: chat.clone(), dir, http, access };
        for step in var("SNAP_DO").lines().map(str::trim).filter(|l| !l.is_empty()) {
            let (what, rest) = step.split_once(' ').unwrap_or((step, ""));
            println!("{what}");
            let mut words = rest.split(' ');
            let mut word = || words.next().unwrap_or_default();
            let sent = |r: Result<String, String>| println!("  -> {r:?}");
            match what {
                "devices" => lab.devices().await,
                "text" => {
                    assert!(rest.starts_with(OURS));
                    sent(snap.send_text(&chat, rest, None).await);
                }
                "reply" => {
                    let (id, text) = rest.split_once(' ').unwrap();
                    assert!(text.starts_with(OURS));
                    sent(snap.send_text(&chat, text, Some(id.parse().unwrap())).await);
                }
                "snap" | "clip" | "photo" | "video" | "voice" | "sticker" => {
                    let data = std::fs::read(word()).unwrap();
                    let mut n = || word().parse::<u32>().unwrap();
                    let kind = match what {
                        "snap" => MediaKind::Snap { duration_secs: n(), is_video: false, has_audio: false, duration_ms: 0, width: n(), height: n() },
                        "clip" => MediaKind::Snap { duration_secs: n(), is_video: true, has_audio: true, duration_ms: n().into(), width: n(), height: n() },
                        "photo" => MediaKind::ChatMedia { is_video: false, duration_ms: 0, width: n(), height: n() },
                        "video" => MediaKind::ChatMedia { is_video: true, duration_ms: n().into(), width: n(), height: n() },
                        "voice" => MediaKind::VoiceNote { duration_ms: n().into() },
                        _ => MediaKind::Sticker { width: n(), height: n() },
                    };
                    sent(snap.send_media_kind(&chat, &data, kind).await);
                }
                "look" => {
                    lab.look(rest.parse().unwrap()).await;
                }
                "save" | "react" | "unreact" => {
                    let id = word().parse().unwrap();
                    if !lab.ours(id).await {
                        continue;
                    }
                    let kind = match what {
                        "save" => UpdateKind::Save,
                        "react" => react_kind(word()).unwrap(),
                        _ => unreact_kind(word()).unwrap(),
                    };
                    println!("  -> {:?}", snap.update_message(&chat, id, kind).await);
                    lab.look(id).await;
                }
                _ => panic!("unknown step"),
            }
        }
        lab.snap.run.lock().unwrap().account = None;
    });
}
