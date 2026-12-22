//! The whole client against a small Slack of our own on this machine: web API, files and the
//! socket. Nothing here reaches the internet.

use std::collections::VecDeque;
use std::future::Future;

use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::*;

/// What a request got: its method (last part of the path), and its form or body.
#[derive(Debug, Clone)]
struct Asked {
    method: String,
    form: HashMap<String, String>,
    head: String,
    body: Vec<u8>,
}

#[derive(Default)]
struct Server {
    asked: Vec<Asked>,
    /// Answers that replace the usual one, once each.
    next: HashMap<String, VecDeque<Value>>,
    history: HashMap<String, Vec<Value>>,
    /// The open socket.
    socket: Option<mpsc::UnboundedSender<String>>,
    /// What the client said on it.
    heard: Vec<Value>,
    port: u16,
}

type Shared = Arc<Mutex<Server>>;

struct Sink(Mutex<Vec<String>>);
impl crate::inbox::ChangeListener for Sink {
    fn on_change(&self, change_json: String) {
        self.0.lock().unwrap().push(change_json);
    }
}

fn decoded(s: &str) -> String {
    let b = s.as_bytes();
    let (mut out, mut i) = (vec![], 0);
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                out.push(u8::from_str_radix(&s[i + 1..i + 3], 16).unwrap());
                i += 2;
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8(out).unwrap()
}

/// The usual answer to a method.
fn answer(s: &Server, a: &Asked) -> Value {
    let f = |k: &str| a.form.get(k).cloned().unwrap_or_default();
    match a.method.as_str() {
        "auth.test" => json!({ "ok": true, "team_id": "T0ACME", "team": "Acme", "url": "https://acme.slack.com/", "user_id": "U0ME", "user": "me" }),
        "client.userBoot" => json!({
            "ok": true, "team": { "id": "T0ACME", "name": "Acme" }, "is_open": ["D0ANA"], "starred": ["C0GEN"],
            "channels": [
                { "id": "C0GEN", "name": "general", "is_channel": true, "is_member": true },
                { "id": "C0OLD", "name": "old", "is_channel": true, "is_member": true, "is_archived": true },
            ],
            "ims": [{ "id": "D0ANA", "is_im": true, "user": "U0ANA" }, { "id": "D0GONE", "is_im": true, "user": "U0BOB" }],
            "prefs": { "muted_channels": "C0GEN" },
        }),
        "client.counts" => json!({
            "ok": true, "mpims": [],
            "channels": [{ "id": "C0GEN", "latest": "1700000300.000100", "last_read": "1700000100.000100", "mention_count": 0, "has_unreads": true }],
            "ims": [{ "id": "D0ANA", "latest": "1700000200.000200", "last_read": "1700000100.000100", "mention_count": 1, "has_unreads": true }],
        }),
        "info" | "search" => json!({ "ok": true, "results": [
            { "id": "U0ME", "name": "me", "profile": { "display_name": "Me" } },
            { "id": "U0ANA", "name": "ana", "profile": { "display_name": "Ana", "image_72": "https://ca.slack-edge.com/ana-72" } },
            { "id": "U0BOB", "name": "bob", "profile": { "real_name": "Bob" } },
        ] }),
        "emoji.list" => json!({ "ok": true, "emoji": { "party": "https://emoji.slack-edge.com/T0ACME/party/1.gif", "fete": "alias:party", "yes": "alias:thumbsup" } }),
        "usergroups.list" => json!({ "ok": true, "usergroups": [{ "id": "S0TEAM", "handle": "team", "users": ["U0ME"] }] }),
        "conversations.history" => {
            let (latest, oldest) = (f("latest"), f("oldest"));
            let inside = f("inclusive") == "true";
            let mut l: Vec<Value> = s
                .history
                .get(&f("channel"))
                .into_iter()
                .flatten()
                .filter(|m| {
                    let ts = m["ts"].as_str().unwrap();
                    (latest.is_empty() || ts < latest.as_str() || (inside && ts == latest)) && (oldest.is_empty() || ts > oldest.as_str() || (inside && ts == oldest))
                })
                .cloned()
                .collect();
            l.sort_by(|a, b| b["ts"].as_str().cmp(&a["ts"].as_str()));
            json!({ "ok": true, "messages": l, "has_more": false })
        }
        "conversations.members" => json!({ "ok": true, "members": ["U0ME", "U0ANA", "U0BOB"] }),
        "conversations.open" => json!({ "ok": true, "channel": { "id": "D0BOB", "is_im": true, "user": "U0BOB" } }),
        "chat.postMessage" => json!({ "ok": true, "ts": "1700001000.000100", "channel": f("channel") }),
        "files.getUploadURL" => json!({ "ok": true, "upload_url": format!("http://127.0.0.1:{}/upload", s.port), "file": "F0UP" }),
        "files.completeUpload" => {
            if let Some(out) = &s.socket {
                let _ = out.send(json!({ "type": "file_created", "file_id": "F0UP" }).to_string());
            }
            json!({ "ok": true, "files": [{ "id": "F0UP" }] })
        }
        "files.share" => json!({ "ok": true, "file_msg_ts": "1700002000.000100" }),
        "conversations.setTopic" => json!({ "ok": true, "channel": { "id": f("channel"), "topic": { "value": text::escape(&f("topic")) } } }),
        "conversations.create" => json!({ "ok": true, "channel": { "id": "C0NEW", "name": f("name"), "is_channel": true, "is_private": f("is_private") == "true", "is_member": true } }),
        "conversations.join" => json!({ "ok": true, "channel": { "id": f("channel"), "name": "random", "is_channel": true } }),
        "files.info" => json!({ "ok": true, "file": { "id": "F0PIC", "url_private": format!("http://127.0.0.1:{}/file/fresh", s.port) } }),
        _ => json!({ "ok": true }),
    }
}

async fn client_frames(mut r: tokio::net::tcp::OwnedReadHalf, server: Shared) {
    loop {
        let mut h = [0u8; 2];
        if r.read_exact(&mut h).await.is_err() {
            return;
        }
        let mut len = (h[1] & 0x7f) as usize;
        if len == 126 {
            len = r.read_u16().await.unwrap_or(0) as usize;
        }
        let mut mask = [0u8; 4];
        let mut data = vec![0u8; len];
        if r.read_exact(&mut mask).await.is_err() || r.read_exact(&mut data).await.is_err() {
            return;
        }
        data.iter_mut().enumerate().for_each(|(i, b)| *b ^= mask[i % 4]);
        if h[0] & 0xf == 1 {
            server.lock().unwrap().heard.push(serde_json::from_slice(&data).unwrap());
        }
    }
}

async fn serve(stream: tokio::net::TcpStream, server: Shared) {
    let (mut r, mut w) = stream.into_split();
    loop {
        let mut head = vec![];
        while !head.ends_with(b"\r\n\r\n") {
            match r.read_u8().await {
                Ok(b) => head.push(b),
                Err(_) => return,
            }
        }
        let head = String::from_utf8(head).unwrap();
        let header = |n: &str| head.lines().find_map(|l| l.split_once(": ").filter(|(k, _)| k.eq_ignore_ascii_case(n)).map(|(_, v)| v.to_string()));
        if let Some(key) = header("sec-websocket-key") {
            let accept = crate::chrome_net::accept_key(&key);
            let _ = w.write_all(format!("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n").as_bytes()).await;
            let (tx, mut rx) = mpsc::unbounded_channel::<String>();
            server.lock().unwrap().socket = Some(tx);
            tokio::spawn(client_frames(r, server.clone()));
            while let Some(text) = rx.recv().await {
                let mut frame = vec![0x81u8];
                match text.len() {
                    n if n < 126 => frame.push(n as u8),
                    n => {
                        frame.push(126);
                        frame.extend((n as u16).to_be_bytes());
                    }
                }
                frame.extend(text.as_bytes());
                if w.write_all(&frame).await.is_err() {
                    return;
                }
            }
            return;
        }
        let mut body = vec![0u8; header("content-length").and_then(|l| l.parse().ok()).unwrap_or(0)];
        if r.read_exact(&mut body).await.is_err() {
            return;
        }
        let path = head.split(' ').nth(1).unwrap().split('?').next().unwrap().to_string();
        let form = std::str::from_utf8(&body)
            .ok()
            .filter(|_| header("content-type").is_some_and(|c| c.contains("urlencoded")))
            .map(|b| b.split('&').filter_map(|p| p.split_once('=')).map(|(k, v)| (decoded(k), decoded(v))).collect())
            .unwrap_or_default();
        let asked = Asked { method: path.rsplit('/').next().unwrap().to_string(), form, head: head.clone(), body };
        let (status, out) = {
            let mut s = server.lock().unwrap();
            s.asked.push(asked.clone());
            match path.as_str() {
                "/file/old" => ("404 Not Found", b"gone".to_vec()),
                "/file/fresh" => ("200 OK", b"the picture".to_vec()),
                "/upload" => ("200 OK", b"OK".to_vec()),
                _ => {
                    let v = s.next.get_mut(&asked.method).and_then(VecDeque::pop_front).unwrap_or_else(|| answer(&s, &asked));
                    (if v["http"] == 503 { "503 Service Unavailable" } else { "200 OK" }, v.to_string().into_bytes())
                }
            }
        };
        let kind = if out.starts_with(b"{") { "application/json" } else { "application/octet-stream" };
        // The sign-in steps each give a cookie, the last one the session's.
        let cookie = match asked.method.as_str() {
            m if m.starts_with("signup.") || m.starts_with("signin") => format!("Set-Cookie: {}=1; Path=/\r\n", m.replace('.', "-")),
            "auth.loginMagicBulk" => "Set-Cookie: d=xoxd-new; Path=/; HttpOnly\r\n".to_string(),
            _ => String::new(),
        };
        let mut resp = format!("HTTP/1.1 {status}\r\n{cookie}Content-Type: {kind}\r\nContent-Length: {}\r\n\r\n", out.len()).into_bytes();
        resp.extend(out);
        if w.write_all(&resp).await.is_err() {
            return;
        }
    }
}

struct World {
    server: Shared,
    sl: Sl,
    inbox: Arc<Inbox>,
    sink: Arc<Sink>,
    dir: std::path::PathBuf,
}

impl World {
    async fn new(history: &[(&str, Vec<Value>)]) -> World {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let server: Shared = Arc::default();
        {
            let mut s = server.lock().unwrap();
            s.port = port;
            s.history = history.iter().map(|(c, l)| (c.to_string(), l.clone())).collect();
        }
        let sv = server.clone();
        tokio::spawn(async move {
            while let Ok((c, _)) = l.accept().await {
                tokio::spawn(serve(c, sv.clone()));
            }
        });
        let dir = std::env::temp_dir().join(format!("omni-slack-{}", crate::linkedin::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let sink = Arc::new(Sink(Mutex::new(vec![])));
        let inbox = Arc::new(Inbox::open(&dir, sink.clone()).unwrap());
        let at = format!("http://127.0.0.1:{port}");
        let hosts = Hosts { api: format!("{at}/api"), app: at.clone(), edge: at, socket: format!("ws://127.0.0.1:{port}") };
        World { server, sl: Sl::with_hosts(inbox.clone(), 0, hosts), inbox, sink, dir }
    }

    /// Logged in to "Acme", its state read.
    async fn connected(history: &[(&str, Vec<Value>)]) -> World {
        let w = World::new(history).await;
        let config = json!({ "teams": { "T0ACME": { "token": "xoxc-secret-1", "name": "Acme", "user_id": "U0ME" } } }).to_string();
        w.sl.connect(Some(Login { cookie: "xoxd-cookie".into(), config, ..Default::default() })).await.unwrap();
        w.until("connected", || w.sl.bridge_state() == "CONNECTED").await;
        w
    }

    async fn until(&self, what: &str, f: impl Fn() -> bool) {
        for _ in 0..500 {
            if f() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("never: {what}\nasked: {:?}", self.server.lock().unwrap().asked.iter().map(|a| a.method.clone()).collect::<Vec<_>>());
    }

    fn says(&self, e: Value) {
        self.server.lock().unwrap().socket.as_ref().unwrap().send(e.to_string()).unwrap();
    }

    fn room(&self, chan: &str) -> String {
        self.sl.room_of("T0ACME", chan).unwrap_or_else(|| panic!("no chat {chan}"))
    }

    fn content(&self, chan: &str, ts: &str) -> Option<Value> {
        let ev = self.inbox.event_of(&self.sl.room_of("T0ACME", chan)?, ts)?;
        let c: String = self.inbox.db().query_row("SELECT content FROM event WHERE event_id=?", [ev], |r| r.get(0)).unwrap();
        serde_json::from_str(&c).ok()
    }

    fn body(&self, chan: &str, ts: &str) -> String {
        self.content(chan, ts).map(|c| c["body"].as_str().unwrap_or_default().to_string()).unwrap_or_default()
    }

    fn count(&self, sql: &str, room: &str) -> i64 {
        self.inbox.db().query_row(sql, [room], |r| r.get(0)).unwrap()
    }

    fn notified(&self) -> usize {
        self.sink.0.lock().unwrap().iter().filter(|e| e.contains("\"notify\"")).count()
    }

    /// The last call of a method.
    fn asked(&self, method: &str) -> Option<Asked> {
        self.server.lock().unwrap().asked.iter().rev().find(|a| a.method == method).cloned()
    }

    fn next(&self, method: &str, answer: Value) {
        self.server.lock().unwrap().next.entry(method.into()).or_default().push_back(answer);
    }

    fn pending(&self, chan: &str, text: &str) -> (String, String) {
        let room = self.room(chan);
        let id = format!("pending-{}", crate::linkedin::uuid4());
        let new = crate::inbox::NewMessage { room: &room, remote_id: &id, remote_sender: "", mine: true, ts: now_ms(), content: json!({ "msgtype": "m.text", "body": text }), status: "pending", live: false };
        (room.clone(), self.inbox.add_message(NET, new).unwrap())
    }
}

impl Drop for World {
    fn drop(&mut self) {
        self.sl.disconnect();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn run(f: impl Future<Output = ()>) {
    tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap().block_on(f);
}

fn msg(ts: &str, user: &str, text: &str) -> Value {
    json!({ "type": "message", "ts": ts, "user": user, "text": text })
}

fn live(chan: &str, ts: &str, user: &str, text: &str) -> Value {
    let mut m = msg(ts, user, text);
    m["channel"] = json!(chan);
    m
}

#[test]
fn a_login_brings_the_workspace_and_its_unread_messages() {
    run(async {
        let dm = vec![msg("1700000100.000100", "U0ME", "hello"), msg("1700000200.000200", "U0ANA", "hi <@U0ME>, *look*")];
        let w = World::connected(&[("D0ANA", dm)]).await;
        assert_eq!((w.sl.me().as_deref(), w.sl.my_name().as_str()), (Some("T0ACME-U0ME"), "Acme"));
        w.until("the direct message is caught up", || w.content("D0ANA", "1700000200.000200").is_some()).await;
        let row = |chan: &str| -> (String, String, bool, i64) {
            let room = w.room(chan);
            w.inbox.db().query_row("SELECT name, server, is_dm, muted_until FROM room WHERE room_id=?", [room], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap()
        };
        assert_eq!(row("D0ANA"), ("Ana".into(), "".into(), true, 0));
        assert_eq!(row("C0GEN"), ("#general".into(), "Acme".into(), false, -1));
        assert!(w.sl.room_of("T0ACME", "C0OLD").is_none(), "archived");
        assert!(w.sl.room_of("T0ACME", "D0GONE").is_none(), "closed there");
        let c = w.content("D0ANA", "1700000200.000200").unwrap();
        assert!(c["body"].as_str().unwrap().contains("@Me") && c["formatted_body"].as_str().unwrap().contains("look"), "{c}");
        w.until("one unread", || w.count("SELECT unread FROM room WHERE room_id=?", &w.room("D0ANA")) == 1).await;
        assert_eq!(w.notified(), 0, "a first login rings for nothing");
        // A channel is read when it is opened.
        assert!(w.sl.channel_meta("T0ACME-C0GEN").unwrap()["channel"] == "general");
        w.server.lock().unwrap().history.insert("C0GEN".into(), vec![msg("1700000300.000100", "U0BOB", "in the channel")]);
        w.sl.want_fresh(&w.room("C0GEN"), "T0ACME-C0GEN");
        w.until("the channel is read", || w.body("C0GEN", "1700000300.000100") == "in the channel").await;
        // The token goes in the form, the session in the cookie, neither in an address.
        let boot = w.asked("client.userBoot").unwrap();
        assert_eq!(boot.form["token"], "xoxc-secret-1");
        assert!(boot.head.to_lowercase().contains("cookie: d=xoxd-cookie") && !boot.head.contains("xoxc-"));
    });
}

#[test]
fn what_happens_on_slack_shows_as_it_happens() {
    run(async {
        let w = World::connected(&[]).await;
        w.says(live("D0ANA", "1700000400.000100", "U0ANA", "first"));
        w.until("the message", || w.body("D0ANA", "1700000400.000100") == "first").await;
        w.until("it rings", || w.notified() == 1).await;
        w.says(json!({ "type": "message", "subtype": "message_changed", "channel": "D0ANA", "message": { "ts": "1700000400.000100", "user": "U0ANA", "text": "changed", "edited": { "ts": "1700000401.000000" } }, "previous_message": { "text": "first" } }));
        w.until("the edit", || w.body("D0ANA", "1700000400.000100") == "changed").await;
        let keys = || -> Vec<String> { w.inbox.db().prepare("SELECT key FROM reaction ORDER BY key").unwrap().query_map([], |r| r.get(0)).unwrap().flatten().collect() };
        for name in ["thumbsup", "party", "yes"] {
            w.says(json!({ "type": "reaction_added", "user": "U0ANA", "reaction": name, "item": { "channel": "D0ANA", "ts": "1700000400.000100" }, "event_ts": "1700000402.000000" }));
        }
        w.until("the reactions", || keys() == [":party:", "👍"]).await;
        assert_eq!(w.sl.reaction_url("T0ACME-D0ANA", ":party:").as_deref(), Some("https://emoji.slack-edge.com/T0ACME/party/1.gif"));
        w.says(json!({ "type": "reaction_removed", "user": "U0ANA", "reaction": "party", "item": { "channel": "D0ANA", "ts": "1700000400.000100" }, "event_ts": "1700000403.000000" }));
        w.until("one taken back", || keys() == ["👍"]).await;
        w.says(json!({ "type": "message", "subtype": "message_deleted", "channel": "D0ANA", "deleted_ts": "1700000400.000100" }));
        w.until("the deletion", || w.count("SELECT COUNT(*) FROM event WHERE room_id=? AND redacted=1", &w.room("D0ANA")) == 1).await;
        // Someone who never wrote before.
        w.next("conversations.info", json!({ "ok": true, "channel": { "id": "D0BOB", "is_im": true, "user": "U0BOB" } }));
        w.says(live("D0BOB", "1700000500.000100", "U0BOB", "new here"));
        w.until("a new chat", || w.body("D0BOB", "1700000500.000100") == "new here").await;
        // Read on another device.
        w.says(json!({ "type": "im_marked", "channel": "D0BOB", "ts": "1700000500.000100" }));
        w.until("read there", || w.count("SELECT unread FROM room WHERE room_id=?", &w.room("D0BOB")) == 0).await;
        w.says(json!({ "type": "channel_left", "channel": "C0GEN" }));
        w.until("the channel left", || w.sl.room_of("T0ACME", "C0GEN").is_none()).await;
    });
}

#[test]
fn a_channel_calls_only_for_what_concerns_the_user() {
    run(async {
        let w = World::connected(&[("C0GEN", vec![msg("1700000350.000100", "U0ME", "my question")])]).await;
        w.says(json!({ "type": "pref_change", "name": "muted_channels", "value": "" }));
        let muted = || w.count("SELECT muted_until FROM room WHERE room_id=?", &w.room("C0GEN"));
        w.until("no longer muted", || muted() == 0).await;
        // Where Slack keeps it now: with the channel's other settings.
        for (on, until) in [(true, -1), (false, 0)] {
            let all = json!({ "channels": { "C0GEN": { "muted": on } }, "global": { "global_desktop": "mentions" } }).to_string();
            w.says(json!({ "type": "pref_change", "name": "all_notifications_prefs", "value": all }));
            w.until("muted or not", || muted() == until).await;
        }
        w.says(live("C0GEN", "1700000600.000100", "U0BOB", "between us"));
        w.until("the message", || w.content("C0GEN", "1700000600.000100").is_some()).await;
        w.says(live("C0GEN", "1700000601.000100", "U0BOB", "hey <@U0ME>"));
        w.until("a mention rings", || w.notified() == 1).await;
        w.says(live("C0GEN", "1700000602.000100", "U0BOB", "hey <!subteam^S0TEAM>"));
        w.until("a group's too", || w.notified() == 2).await;
        // An answer to the user's own message, whose thread isn't here yet.
        let mut reply = live("C0GEN", "1700000603.000100", "U0BOB", "the answer");
        reply["thread_ts"] = json!("1700000350.000100");
        reply["parent_user_id"] = json!("U0ME");
        w.says(reply);
        w.until("the thread rings", || w.notified() == 3).await;
        assert_eq!(w.body("C0GEN", "1700000350.000100"), "my question", "its first message is fetched");
        let c = w.content("C0GEN", "1700000603.000100").unwrap();
        assert_eq!(c["m.relates_to"]["m.in_reply_to"]["event_id"].as_str(), w.inbox.event_of(&w.room("C0GEN"), "1700000350.000100").as_deref());
        // Someone else's thread: silent.
        let mut other = live("C0GEN", "1700000604.000100", "U0ANA", "aside");
        other["thread_ts"] = json!("1700000600.000100");
        other["parent_user_id"] = json!("U0BOB");
        w.says(other);
        w.until("shown", || w.content("C0GEN", "1700000604.000100").is_some()).await;
        assert_eq!(w.notified(), 3);
        // Read here: the channel, and the thread that had news.
        w.sl.mark_read("T0ACME-C0GEN", "1700000604.000100").await.unwrap();
        assert_eq!(w.asked("subscriptions.thread.mark").unwrap().form["thread_ts"], "1700000350.000100");
        assert_eq!(w.asked("conversations.mark").unwrap().form["ts"], "1700000604.000100");
    });
}

#[test]
fn what_is_sent_reaches_slack_once() {
    run(async {
        let w = World::connected(&[("D0ANA", vec![msg("1700000200.000200", "U0ANA", "hi")])]).await;
        w.until("caught up", || w.content("D0ANA", "1700000200.000200").is_some()).await;
        let p = "T0ACME-D0ANA";
        let (room, ev) = w.pending("D0ANA", "*yes* @Ana");
        let ts = w.sl.send_text(&room, p, &ev, "*yes* @Ana", &[("Ana".into(), "T0ACME-U0ANA".into())], Answer { to: Some("1700000200.000200"), in_channel: false }).await.unwrap();
        let sent = w.asked("chat.postMessage").unwrap().form;
        assert_eq!((sent["channel"].as_str(), sent["thread_ts"].as_str(), sent["text"].as_str()), ("D0ANA", "1700000200.000200", "*yes* <@U0ANA>"));
        assert!(sent["blocks"].contains("\"user_id\":\"U0ANA\""), "{}", sent["blocks"]);
        // Its echo is the same message, before or after the answer.
        let mut echo = live("D0ANA", &ts, "U0ME", "*yes* <@U0ANA>");
        echo["client_msg_id"] = json!(sent["client_msg_id"]);
        w.says(echo);
        w.says(live("D0ANA", "1700001001.000100", "U0ANA", "after"));
        w.until("after", || w.content("D0ANA", "1700001001.000100").is_some()).await;
        assert_eq!(w.count("SELECT COUNT(*) FROM event WHERE room_id=? AND state_key IS NULL", &room), 3);
        assert_eq!(w.inbox.event_of(&room, &ts), Some(ev));

        w.sl.react(p, &ts, "👍", true).await.unwrap();
        assert_eq!(w.asked("reactions.add").unwrap().form["name"], "+1");
        w.sl.react(p, &ts, ":party:", false).await.unwrap();
        assert_eq!(w.asked("reactions.remove").unwrap().form["name"], "party");
        w.sl.edit(p, &ts, "no", &[]).await.unwrap();
        assert_eq!(w.asked("chat.update").unwrap().form["text"], "no");
        w.sl.typing(p);
        w.until("typing", || w.server.lock().unwrap().heard.iter().any(|v| v["type"] == "typing" && v["channel"] == "D0ANA")).await;
        w.sl.set_muted("T0ACME-C0GEN", false).await.unwrap();
        let muted = w.asked("users.prefs.setNotifications").unwrap().form;
        assert_eq!((muted["channel_ids"].as_str(), muted["prefs"].as_str()), ("C0GEN", r#"[{"name":"muted","value":"false"}]"#));
        w.sl.delete(&room, p, &ts).await.unwrap();
        assert_eq!(w.asked("chat.delete").unwrap().form["ts"], ts);

        // Emoji written by name are shown as Slack shows them.
        w.next("chat.postMessage", json!({ "ok": true, "ts": "1700001002.000100" }));
        let (room, ev) = w.pending("D0ANA", "bravo :tada: :party: :nope:");
        w.sl.send_text(&room, p, &ev, "bravo :tada: :party: :nope:", &[], Answer::default()).await.unwrap();
        assert_eq!(w.body("D0ANA", "1700001002.000100"), "bravo 🎉 :party: :nope:");
        assert!(w.asked("chat.postMessage").unwrap().form["blocks"].contains("\"tada\""));

        // A refusal is said in words, and the message is not sent again.
        w.next("chat.postMessage", json!({ "ok": false, "error": "is_archived" }));
        let (room, ev) = w.pending("D0ANA", "x");
        assert_eq!(w.sl.send_text(&room, p, &ev, "x", &[], Answer::default()).await.unwrap_err().to_string(), "This channel is archived.");
        assert_eq!(w.server.lock().unwrap().asked.iter().filter(|a| a.method == "chat.postMessage").count(), 3);

        let found = w.sl.search("bo").await;
        assert!(found.iter().any(|f| f.0 == "T0ACME-U0BOB" && f.1 == "Bob") && !found.iter().any(|f| f.0 == "T0ACME-U0ME"));
        let dm = w.sl.open_dm(&["T0ACME-U0BOB".to_string()]).await.unwrap();
        assert_eq!(dm, w.room("D0BOB"));
    });
}

#[test]
fn files_go_and_come() {
    run(async {
        let w = World::connected(&[]).await;
        let (room, ev) = w.pending("D0ANA", "photo.png");
        // Slack shares the file a moment later: the message comes by the socket.
        let (server, port) = (w.server.clone(), w.server.lock().unwrap().port);
        tokio::spawn(async move {
            while !server.lock().unwrap().asked.iter().any(|a| a.method == "files.share") {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
            let mut m = live("D0ANA", "1700002000.000100", "U0ME", "look");
            m["files"] = json!([{ "id": "F0UP", "name": "photo.png", "mimetype": "image/png", "url_private": format!("http://127.0.0.1:{port}/file/fresh") }]);
            server.lock().unwrap().socket.as_ref().unwrap().send(m.to_string()).unwrap();
        });
        // Slack's answer doesn't say when it was shared.
        w.next("files.share", json!({ "ok": true }));
        let none = Answer::default();
        let file = |name: &'static str, mime: &'static str, data: &[u8], caption: &'static str| Outgoing { data: data.to_vec(), name, mime, voice: false, caption, mentions: &[] };
        let ts = w.sl.send_file(&room, "T0ACME-D0ANA", &ev, file("photo.png", "image/png", b"PNGDATA", "look"), none).await.unwrap();
        assert_eq!(ts, "1700002000.000100");
        assert_eq!(w.inbox.event_of(&room, &ts), Some(ev));
        let up = w.asked("upload").unwrap();
        assert!(up.body.windows(7).any(|b| b == b"PNGDATA") && !up.head.to_lowercase().contains("cookie:"));
        let shared = w.asked("files.share").unwrap().form;
        assert_eq!((shared["files"].as_str(), shared["channel"].as_str(), shared["broadcast"].as_str()), ("F0UP", "D0ANA", "false"));
        assert!(shared["blocks"].contains("look") && !shared.contains_key("thread_ts"));

        // A file whose kept address is too old: asked again, with the session.
        let src = json!({ "type": NET, "team": "T0ACME", "file": "F0PIC", "url": format!("http://127.0.0.1:{port}/file/old"), "mime": "image/png" });
        assert_eq!(w.sl.download(&src).await.unwrap(), b"the picture");
        assert!(w.asked("fresh").unwrap().head.to_lowercase().contains("authorization: bearer xoxc-secret-1"));
        // Never to anyone else.
        let evil = json!({ "type": NET, "team": "T0ACME", "file": "", "url": "https://files.slack.com.evil.example/x" });
        assert!(w.sl.download(&evil).await.is_err());
    });
}

#[test]
fn a_session_that_ends_says_so_and_a_new_login_takes_over() {
    run(async {
        let w = World::connected(&[]).await;
        let me = w.sl.me();
        // Slack ends the session: no new token either.
        {
            let mut s = w.server.lock().unwrap();
            s.next.insert("client.userBoot".into(), (0..5).map(|_| json!({ "ok": false, "error": "invalid_auth" })).collect());
            s.next.insert("auth".into(), (0..5).map(|_| json!({ "ok": false, "error": "invalid_auth" })).collect());
            s.socket.take();
        }
        w.says_error();
        w.until("logged out", || !w.sl.paired()).await;
        assert_eq!(w.sl.bridge_state(), "BAD_CREDENTIALS");
        assert_eq!(w.sl.me(), me, "its chats stay its own");
        w.server.lock().unwrap().next.clear();
        // Errors never carry the token.
        let err = w.sl.connect(Some(Login { cookie: "nothing".into(), ..Default::default() })).await.unwrap_err().to_string();
        assert_eq!(err, "not logged in to Slack");
        let config = json!({ "teams": { "T0ACME": { "token": "xoxc-secret-2" } } }).to_string();
        w.sl.connect(Some(Login { cookie: "xoxd-new".into(), config, ..Default::default() })).await.unwrap();
        w.until("back", || w.sl.bridge_state() == "CONNECTED").await;
        assert_eq!(w.sl.me(), me);
        w.sl.logout().await;
        assert!(!w.sl.paired() && w.sl.me().is_none());
        assert!(w.asked("auth.signout").is_some());
    });
}

impl World {
    /// Ends the open connection, as a phone that changes networks does.
    fn says_error(&self) {
        self.sl.network_changed();
    }
}

#[test]
fn a_login_by_email_asks_for_the_code() {
    run(async {
        let w = World::new(&[]).await;
        w.next("signin.confirmCode", json!({ "ok": false, "error": "failed" }));
        let step = w.sl.email_start("me@example.com").await.unwrap().unwrap();
        let field = &step["user_input"]["fields"][0];
        assert_eq!((&field["id"], &field["groups"], &field["letters"]), (&json!("code"), &json!([3, 3]), &json!(true)));
        assert_eq!(w.asked("signup.confirmEmail").unwrap().form["email"], "me@example.com");
        assert_eq!(w.sl.email_code("111-111").await.unwrap_err(), "This code isn't right. Check it and try again.");
        // A workspace with single sign-on only: said as such.
        w.next("signin.findWorkspaces", json!({ "ok": true, "current_teams": [{ "teams": [{ "id": "T0ACME", "name": "Acme", "sso_required": true }] }] }));
        assert_eq!(w.sl.email_code("222-222").await.unwrap_err(), login::SSO_ONLY);
        assert!(!w.sl.paired());
    });
}

#[test]
fn a_login_by_email_keeps_slacks_cookies_from_step_to_step() {
    run(async {
        let w = World::new(&[]).await;
        w.sl.email_start("me@example.com").await.unwrap();
        w.next("signin.findWorkspaces", json!({ "ok": true, "current_teams": [{ "teams": [{ "id": "T0ACME", "name": "Acme", "magic_login_code": "z-1" }] }] }));
        w.next("auth.loginMagicBulk", json!({ "ok": true, "token": "xoxc-secret-1" }));
        w.next("auth", json!({ "teams": { "T0ACME": { "token": "xoxc-secret-1" } } }));
        assert!(w.sl.email_code("abc-123").await.unwrap().is_none(), "logged in");
        let cookies = |method: &str| w.asked(method).unwrap().head.lines().find_map(|l| l.strip_prefix("cookie: ").map(str::to_string)).unwrap_or_default();
        assert_eq!(cookies("signup.checkEmail"), "signin=1");
        assert_eq!(cookies("signin.confirmCode"), "signin=1; signup-checkEmail=1; signup-confirmEmail=1");
        assert!(cookies("signin.findWorkspaces").contains("signin-confirmCode=1"));
        assert!(cookies("auth.loginMagicBulk").contains("signup-confirmEmail=1"));
        assert_eq!(w.asked("signin.confirmCode").unwrap().form["code"], "ABC123");
        assert!(w.sl.paired());
        assert_eq!(cookies("auth.test"), "d=xoxd-new");
    });
}

#[test]
fn the_captcha_of_a_login_is_the_users_to_solve() {
    run(async {
        let w = World::new(&[]).await;
        w.next("signup.checkEmail", json!({ "ok": true, "challenge_response": true }));
        w.next("auth.captcha", json!({ "ok": true, "sitekey": "6Lkey_1-a" }));
        let step = w.sl.email_start("me@example.com").await.unwrap().unwrap();
        let field = &step["user_input"]["fields"][0];
        assert_eq!(field["id"], "slack.captcha");
        assert_eq!(field["description"], json!({ "sitekey": "6Lkey_1-a" }).to_string());
        assert!(w.asked("signup.confirmEmail").is_none(), "no code before the answer");
        // An answer Slack doesn't take: another one is asked for.
        w.next("signup.confirmEmail", json!({ "ok": false, "error": "captcha_failed" }));
        w.next("auth.captcha", json!({ "ok": true, "sitekey": "6Lkey_2" }));
        let step = w.sl.email_captcha("wrong").await.unwrap().unwrap();
        assert_eq!((step["step_id"].as_str(), step["instructions"].as_str()), (Some("captcha"), Some("Slack didn't accept this answer. Try again.")));
        let step = w.sl.email_captcha(" right ").await.unwrap().unwrap();
        assert_eq!(step["user_input"]["fields"][0]["id"], "code");
        let sent = w.asked("signup.confirmEmail").unwrap().form;
        assert_eq!((sent["email"].as_str(), sent["captcha_response"].as_str()), ("me@example.com", "right"));
        // A key that isn't one never reaches the page that would show it.
        w.next("signup.checkEmail", json!({ "ok": false, "error": "captcha_required" }));
        w.next("auth.captcha", json!({ "ok": true, "sitekey": "x\"</script>" }));
        assert_eq!(w.sl.email_start("me@example.com").await.unwrap_err(), login::NOT_LET_IN);
    });
}

#[test]
fn whether_someone_is_there_is_followed_for_the_chats_opened() {
    run(async {
        let w = World::connected(&[]).await;
        let room = w.room("D0ANA");
        w.sl.want_fresh(&room, "T0ACME-D0ANA");
        let heard = |kind: &str| w.server.lock().unwrap().heard.iter().any(|v| v["type"] == kind && v["ids"] == json!(["U0ANA"]));
        w.until("asked", || heard("presence_sub") && heard("presence_query")).await;
        w.says(json!({ "type": "presence_change", "presence": "active", "users": ["U0ANA", "U0BOB"] }));
        w.until("there", || w.inbox.presence(&room)["online"] == true).await;
        w.says(json!({ "type": "presence_change", "presence": "away", "user": "U0ANA" }));
        w.until("away", || w.inbox.presence(&room)["online"] == false).await;
    });
}

#[test]
fn a_write_slack_put_off_goes_once_and_bad_blocks_go_as_text() {
    run(async {
        let w = World::connected(&[]).await;
        let p = "T0ACME-D0ANA";
        w.next("chat.postMessage", json!({ "ok": false, "error": "ratelimited" }));
        let (room, ev) = w.pending("D0ANA", "a");
        assert_eq!(w.sl.send_text(&room, p, &ev, "a", &[], Answer::default()).await.unwrap(), "1700001000.000100");
        let posts = || -> Vec<Asked> { w.server.lock().unwrap().asked.iter().filter(|a| a.method == "chat.postMessage").cloned().collect() };
        let l = posts();
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].form["client_msg_id"], l[1].form["client_msg_id"], "the same message");
        w.next("chat.postMessage", json!({ "ok": false, "error": "invalid_blocks" }));
        let (room, ev) = w.pending("D0ANA", "*b*");
        w.sl.send_text(&room, p, &ev, "*b*", &[], Answer::default()).await.unwrap();
        let l = posts();
        assert_eq!(l.len(), 4);
        assert!(l[2].form.contains_key("blocks") && !l[3].form.contains_key("blocks"));
        assert_eq!(l[3].form["text"], "*b*");
    });
}

#[test]
fn opening_a_chat_shows_what_changed_in_it() {
    run(async {
        let day = |ts: &str, text: &str| msg(ts, "U0ANA", text);
        let w = World::connected(&[("D0ANA", vec![day("1700000100.000100", "one"), day("1700000150.000100", "two"), day("1700000200.000200", "three")])]).await;
        w.until("caught up", || w.content("D0ANA", "1700000200.000200").is_some() && w.content("D0ANA", "1700000150.000100").is_some()).await;
        // An answer in a thread is in no page of the channel: it stays.
        let mut reply = live("D0ANA", "1700000160.000100", "U0ANA", "aside");
        reply["thread_ts"] = json!("1700000100.000100");
        w.says(reply);
        w.until("the answer", || w.content("D0ANA", "1700000160.000100").is_some()).await;
        let mut one = day("1700000100.000100", "one, changed");
        one["edited"] = json!({ "ts": "1700000500.000000" });
        w.server.lock().unwrap().history.insert("D0ANA".into(), vec![one, day("1700000200.000200", "three")]);
        let room = w.room("D0ANA");
        w.sl.refresh("T0ACME", "D0ANA", &room).await.unwrap();
        assert_eq!(w.body("D0ANA", "1700000100.000100"), "one, changed");
        // Who isn't in Slack's list of members isn't one here.
        w.inbox.set_member(&room, "@slack_T0ACME-USLACKBOT:omni.local", "Slackbot", "");
        w.sl.team("T0ACME", |t| t.listed.remove("D0ANA"));
        w.sl.list_members("T0ACME", "D0ANA", &room).await;
        let is = |who: &str| w.count(&format!("SELECT COUNT(*) FROM member WHERE room_id=? AND membership='join' AND user_id='@slack_T0ACME-{who}:omni.local'"), &room);
        assert_eq!((is("U0BOB"), is("USLACKBOT")), (1, 0));
        assert_eq!(w.body("D0ANA", "1700000160.000100"), "aside");
        assert_eq!(w.body("D0ANA", "1700000200.000200"), "three");
        assert_eq!(w.count("SELECT COUNT(*) FROM event WHERE room_id=? AND redacted=1", &room), 1, "\"two\" was deleted there");
    });
}

#[test]
fn a_gap_stays_until_it_is_read() {
    run(async {
        let (one, missed, after) = ("1700000100.000100", "1700000300.000100", "1700000500.000100");
        let w = World::connected(&[("C0GEN", vec![msg(one, "U0BOB", "one")])]).await;
        let room = w.room("C0GEN");
        w.sl.want_fresh(&room, "T0ACME-C0GEN");
        w.until("the first", || w.content("C0GEN", one).is_some()).await;
        let connection = |latest: &str| {
            let boot = json!({ "channels": [{ "id": "C0GEN", "name": "general", "is_channel": true, "is_member": true }] });
            let counts = json!({ "channels": [{ "id": "C0GEN", "latest": latest, "last_read": one, "mention_count": 0, "has_unreads": true }] });
            let starred = w.sl.take_boot("T0ACME", &boot, &counts);
            w.sl.materialize("T0ACME", &starred);
            w.sl.team("T0ACME", |t| t.gaps.get("C0GEN").cloned()).unwrap()
        };
        // Missed while away, and not read; then one comes, and the app starts again.
        assert_eq!(connection(missed).as_deref(), Some(one));
        w.says(live("C0GEN", after, "U0BOB", "after"));
        w.until("the live one", || w.content("C0GEN", after).is_some()).await;
        assert_eq!(connection(after).as_deref(), Some(one));
        w.server.lock().unwrap().history.insert("C0GEN".into(), vec![msg(one, "U0BOB", "one"), msg(missed, "U0BOB", "missed"), msg(after, "U0BOB", "after")]);
        w.sl.fill_gap("T0ACME", "C0GEN", &room, false).await.unwrap();
        assert_eq!(w.body("C0GEN", missed), "missed");
        assert_eq!(connection(after), None, "read");
    });
}

#[test]
fn a_send_without_an_answer_is_never_a_second_message() {
    run(async {
        let w = World::connected(&[]).await;
        let p = "T0ACME-D0ANA";
        let status = |ev: &str| w.inbox.db().query_row("SELECT status FROM event WHERE event_id=?", [ev], |r| r.get::<_, String>(0)).unwrap();
        let posts = || w.server.lock().unwrap().asked.iter().filter(|a| a.method == "chat.postMessage").count();
        let fails = async |text: &str| {
            w.next("chat.postMessage", json!({ "http": 503 }));
            let (room, ev) = w.pending("D0ANA", text);
            let e = w.sl.send_text(&room, p, &ev, text, &[], Answer::default()).await.unwrap_err();
            w.inbox.sent(&ev, None, Some(&e.to_string()));
            assert_eq!(status(&ev), "failed");
            let mut taken = live("D0ANA", &format!("{}.000100", now_ms() / 1000 + posts() as i64), "U0ME", text);
            taken["client_msg_id"] = json!(w.asked("chat.postMessage").unwrap().form["client_msg_id"]);
            (room, ev, taken)
        };
        // Slack had taken it: its echo says so.
        let (room, ev, echo) = fails("one").await;
        let ts = echo["ts"].as_str().unwrap().to_string();
        w.says(echo);
        w.until("sent after all", || status(&ev) == "sent").await;
        assert_eq!(w.inbox.event_of(&room, &ts), Some(ev));

        // No echo came, and the user sends it again: Slack is asked whether it has it.
        let (room, ev, taken) = fails("two").await;
        let ts = taken["ts"].as_str().unwrap().to_string();
        w.server.lock().unwrap().history.insert("D0ANA".into(), vec![taken]);
        assert_eq!(w.sl.send_text(&room, p, &ev, "two", &[], Answer::default()).await.unwrap(), ts);
        assert_eq!((posts(), status(&ev).as_str()), (2, "sent"));

        // Slack never had it: sent again, under the same ID.
        let (room, ev, never) = fails("three").await;
        w.sl.send_text(&room, p, &ev, "three", &[], Answer::default()).await.unwrap();
        assert_eq!(posts(), 4);
        assert_eq!(json!(w.asked("chat.postMessage").unwrap().form["client_msg_id"]), never["client_msg_id"]);

        // A file shared, its answer lost.
        w.next("files.share", json!({ "http": 503 }));
        let (room, ev) = w.pending("D0ANA", "photo.png");
        let file = Outgoing { data: b"PNG".to_vec(), name: "photo.png", mime: "image/png", voice: false, caption: "", mentions: &[] };
        let e = w.sl.send_file(&room, p, &ev, file, Answer::default()).await.unwrap_err();
        w.inbox.sent(&ev, None, Some(&e.to_string()));
        let shared = |ts: &str| {
            let mut m = live("D0ANA", ts, "U0ME", "");
            m["files"] = json!([{ "id": "F0UP", "name": "photo.png", "mimetype": "image/png", "url_private": "https://files.slack.com/p.png" }]);
            m
        };
        w.says(shared("1700002000.000100"));
        w.until("the file", || status(&ev) == "sent").await;
        assert_eq!(w.inbox.event_of(&room, "1700002000.000100"), Some(ev.clone()));
        // The same file shared again later is another message.
        w.says(shared("1700002500.000100"));
        w.until("shared again", || w.content("D0ANA", "1700002500.000100").is_some()).await;
        assert_eq!(w.inbox.event_of(&room, "1700002000.000100"), Some(ev));
        assert_eq!(w.count("SELECT COUNT(*) FROM event WHERE room_id=? AND state_key IS NULL", &room), 5);
    });
}

#[test]
fn the_users_old_threads_are_caught_up() {
    run(async {
        let w = World::connected(&[]).await;
        let now = now_ms() / 1000;
        let at = |ago: i64| format!("{}.000100", now - ago);
        let (root, mine, missed, last) = (at(5000), at(4000), at(300), at(200));
        let room = w.room("C0GEN");
        w.says(live("C0GEN", &root, "U0BOB", "a question"));
        let mut m = live("C0GEN", &mine, "U0ME", "my answer");
        m["thread_ts"] = json!(root);
        w.says(m);
        w.until("the thread", || w.content("C0GEN", &mine).is_some()).await;
        // Missed: two answers, on two pages; the channel itself has nothing new.
        let reply = |ts: &str, text: &str| {
            let mut m = msg(ts, "U0BOB", text);
            m["thread_ts"] = json!(root);
            m
        };
        w.next("conversations.replies", json!({ "ok": true, "messages": [msg(&root, "U0BOB", "a question"), reply(&missed, "missed")], "response_metadata": { "next_cursor": "c2" } }));
        w.next("conversations.replies", json!({ "ok": true, "messages": [reply(&last, "last")], "response_metadata": { "next_cursor": "" } }));
        w.sl.team("T0ACME", |t| t.gaps.insert("C0GEN".into(), root.clone()));
        w.sl.fill_gap("T0ACME", "C0GEN", &room, false).await.unwrap();
        assert_eq!((w.body("C0GEN", &missed).as_str(), w.body("C0GEN", &last).as_str()), ("missed", "last"));
        let asked: Vec<Asked> = w.server.lock().unwrap().asked.iter().filter(|a| a.method == "conversations.replies").cloned().collect();
        assert_eq!((asked[0].form["oldest"].as_str(), asked[1].form["cursor"].as_str()), (mine.as_str(), "c2"));
    });
}

#[test]
fn a_file_of_another_organisation_is_asked_for() {
    run(async {
        let w = World::connected(&[]).await;
        w.next("files.info", json!({ "ok": true, "file": { "id": "F0EXT", "name": "plan.png", "mimetype": "image/png", "url_private": "https://files.slack.com/plan.png" } }));
        let mut m = live("D0ANA", "1700003000.000100", "U0ANA", "");
        m["files"] = json!([{ "id": "F0EXT", "file_access": "check_file_info" }]);
        w.says(m);
        w.until("the picture", || w.content("D0ANA", "1700003000.000100").is_some_and(|c| c["msgtype"] == "m.image")).await;
        assert_eq!(w.asked("files.info").unwrap().form["file"], "F0EXT");
    });
}

#[test]
fn a_public_picture_is_asked_only_from_slack() {
    run(async {
        let w = World::connected(&[]).await;
        for url in ["https://evil.example/a.png", "http://emoji.slack-edge.com/a.png", "https://slack-edge.com.evil.example/a.png"] {
            assert!(w.sl.fetch_cdn(url).await.is_err_and(|e| e.to_string().contains("not allowed")), "{url}");
        }
    });
}

#[test]
fn slack_out_of_reach_never_ends_a_session() {
    run(async {
        let w = World::new(&[]).await;
        // The token is refused, and a new one can't be asked for now.
        w.next("client.userBoot", json!({ "ok": false, "error": "invalid_auth" }));
        w.next("auth", json!({ "http": 503 }));
        let config = json!({ "teams": { "T0ACME": { "token": "xoxc-secret-1", "name": "Acme", "user_id": "U0ME" } } }).to_string();
        w.sl.connect(Some(Login { cookie: "xoxd-cookie".into(), config, ..Default::default() })).await.unwrap();
        w.until("asked for a new token", || w.asked("auth").is_some()).await;
        w.until("connected all the same", || w.sl.bridge_state() == "CONNECTED").await;
        assert!(w.sl.paired());
    });
}

#[test]
fn a_file_answers_in_a_thread_with_its_mentions() {
    run(async {
        let w = World::connected(&[("C0GEN", vec![msg("1700000300.000100", "U0BOB", "the plan?")])]).await;
        let (room, p) = (w.room("C0GEN"), "T0ACME-C0GEN");
        w.sl.want_fresh(&room, p);
        w.until("the question", || w.content("C0GEN", "1700000300.000100").is_some()).await;
        let answer = Answer { to: Some("1700000300.000100"), in_channel: true };
        let (_, ev) = w.pending("C0GEN", "plan.pdf");
        let named = [("Bob".to_string(), "T0ACME-U0BOB".to_string())];
        let file = Outgoing { data: b"PDF".to_vec(), name: "plan.pdf", mime: "application/pdf", voice: false, caption: "here @Bob :party: #general", mentions: &named };
        let ts = w.sl.send_file(&room, p, &ev, file, answer).await.unwrap();
        let shared = w.asked("files.share").unwrap().form;
        assert_eq!((shared["thread_ts"].as_str(), shared["broadcast"].as_str()), ("1700000300.000100", "true"));
        let blocks: Value = serde_json::from_str(&shared["blocks"]).unwrap();
        let kinds: Vec<&str> = blocks[0]["elements"][0]["elements"].as_array().unwrap().iter().map(|e| e["type"].as_str().unwrap()).filter(|t| *t != "text").collect();
        assert_eq!(kinds, ["user", "emoji", "channel"]);
        assert!(!w.asked("files.getUploadURL").unwrap().form.contains_key("subtype"));
        // Known here as an answer of the thread, with the workspace's emoji to draw.
        let c = w.content("C0GEN", &ts).unwrap();
        assert_eq!((c[content::KEY]["thread"].as_str(), c[content::KEY]["emojis"][0]["t"].as_str()), (Some("1700000300.000100"), Some(":party:")));
        // Its echo is the same message.
        let mut echo = live("C0GEN", &ts, "U0ME", "here");
        echo["files"] = json!([{ "id": "F0UP", "name": "plan.pdf", "mimetype": "application/pdf", "url_private": "https://files.slack.com/plan.pdf" }]);
        w.says(echo);
        w.says(live("C0GEN", "1700002001.000100", "U0BOB", "thanks"));
        w.until("after", || w.content("C0GEN", "1700002001.000100").is_some()).await;
        assert_eq!(w.count("SELECT COUNT(*) FROM event WHERE room_id=? AND state_key IS NULL", &room), 3);

        // A text shown in the channel too.
        let (_, ev) = w.pending("C0GEN", "done");
        w.sl.send_text(&room, p, &ev, "done", &[], answer).await.unwrap();
        assert_eq!(w.asked("chat.postMessage").unwrap().form["reply_broadcast"], "true");
    });
}

#[test]
fn a_voice_note_goes_as_slacks_own_clips() {
    run(async {
        let w = World::connected(&[]).await;
        let (room, ev) = w.pending("D0ANA", "Voice message");
        let voice = Outgoing { data: b"AACDATA".to_vec(), name: "voice-1.aac", mime: "audio/mp4", voice: true, caption: "", mentions: &[] };
        w.sl.send_file(&room, "T0ACME-D0ANA", &ev, voice, Answer::default()).await.unwrap();
        let place = w.asked("files.getUploadURL").unwrap().form;
        assert_eq!((place["filename"].as_str(), place["subtype"].as_str()), ("voice-1.m4a", "slack_audio"));
        assert!(w.asked("files.completeUpload").unwrap().form["files"].contains("slack_audio"));
        assert!(!w.asked("files.share").unwrap().form.contains_key("blocks"));
    });
}

#[test]
fn channels_are_made_joined_and_told_about() {
    assert_eq!(Chan::of(&json!({ "id": "C1", "name": "été", "name_normalized": "ete", "is_channel": true })).name, "été");
    run(async {
        let w = World::connected(&[]).await;
        let topic = |chan: &str| -> String {
            let room = w.room(chan);
            w.inbox.db().query_row("SELECT topic FROM room WHERE room_id=?", [room], |r| r.get(0)).unwrap()
        };
        w.sl.set_topic("T0ACME-C0GEN", " Q&A ").await.unwrap();
        assert_eq!((w.asked("conversations.setTopic").unwrap().form["topic"].as_str(), topic("C0GEN").as_str()), ("Q&A", "Q&A"));
        let mut e = live("C0GEN", "1700000700.000100", "U0BOB", "<@U0BOB> set the channel topic: new");
        (e["subtype"], e["topic"]) = (json!("channel_topic"), json!("ask <@U0ANA>"));
        w.says(e);
        w.until("changed there", || topic("C0GEN") == "ask @Ana").await;

        let room = w.sl.create_channel("T0ACME", "#My Team", true).await.unwrap();
        let asked = w.asked("conversations.create").unwrap().form;
        assert_eq!((asked["name"].as_str(), asked["is_private"].as_str()), ("my-team", "true"));
        assert_eq!(room, w.room("C0NEW"));
        w.next("conversations.create", json!({ "ok": false, "error": "name_taken" }));
        assert_eq!(w.sl.create_channel("T0ACME", "general", false).await.unwrap_err().to_string(), "A channel already has this name.");

        let page = |id: &str, name: &str, cursor: &str| json!({ "ok": true, "channels": [{ "id": id, "name": name, "num_members": 4, "topic": { "value": "a &amp; b" } }], "response_metadata": { "next_cursor": cursor } });
        w.next("conversations.list", page("C0RND", "random", "c2"));
        w.next("conversations.list", page("C0GEN", "general", ""));
        let l = w.sl.channels("T0ACME", "").await.unwrap();
        assert_eq!(l.iter().map(|c| (c["name"].as_str().unwrap(), c["joined"].as_bool().unwrap())).collect::<Vec<_>>(), [("general", true), ("random", false)]);
        assert_eq!((l[1]["topic"].as_str(), l[1]["members"].as_i64()), (Some("a & b"), Some(4)));
        // Kept for a while: a search asks nothing more.
        assert_eq!(w.sl.channels("T0ACME", "#RAN").await.unwrap().len(), 1);
        assert_eq!(w.server.lock().unwrap().asked.iter().filter(|a| a.method == "conversations.list").count(), 2);
        assert_eq!(w.sl.join("T0ACME", "C0RND").await.unwrap(), w.room("C0RND"));
    });
}

#[test]
fn a_huddle_that_ends_says_so_once() {
    run(async {
        let w = World::connected(&[]).await;
        let mut m = live("D0ANA", "1700000800.000100", "U0ANA", "A huddle started");
        m["subtype"] = json!("huddle_thread");
        w.says(m.clone());
        w.until("started", || w.body("D0ANA", "1700000800.000100") == "Started a call").await;
        let ended = |at: i64| {
            let mut n = m.clone();
            n["room"] = json!({ "has_ended": true, "date_end": at });
            json!({ "type": "message", "subtype": "message_changed", "channel": "D0ANA", "message": n, "previous_message": { "text": "" } })
        };
        w.says(ended(1_700_000_900));
        w.says(live("D0ANA", "1700000901.000100", "U0ANA", "old news"));
        w.until("old news", || w.content("D0ANA", "1700000901.000100").is_some()).await;
        assert!(w.content("D0ANA", "1700000800.000100/ended").is_none(), "long ago");
        w.says(ended(now_ms() / 1000));
        w.says(ended(now_ms() / 1000));
        w.until("ended", || w.body("D0ANA", "1700000800.000100/ended") == "Call ended").await;
        assert_eq!(w.body("D0ANA", "1700000800.000100"), "Started a call");
        // Deleted, both lines go.
        w.says(json!({ "type": "message", "subtype": "message_deleted", "channel": "D0ANA", "deleted_ts": "1700000800.000100" }));
        w.until("gone", || w.body("D0ANA", "1700000800.000100/ended") != "Call ended").await;
    });
}
