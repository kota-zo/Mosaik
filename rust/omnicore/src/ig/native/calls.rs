//! Calls as the Android app takes them: Meta's "multiway" signalling (`msgr/mw.rs`) on the DGW
//! stream `https://gateway.instagram.com/rpsignaling`, an HTTP/2 POST whose bodies carry the DGW
//! frames, opened with the app's Bearer token (auth type 6:0, as the app's DGW streams: seen in
//! mautrix-meta, AGPL, facts only). Checked live: the stream opens ("200") and a call to the
//! account rings there (RING on a "ROOM:…" conference, type 15), then DISMISS when it stops.
//! The app's MQTT topic for the same messages is `/t_rtc_multi`, number 98 (APK 458's topic map).

use base64::Engine as _;
use serde_json::json;

use tokio::sync::mpsc;

use super::{APP_ID, APP_VERSION, Native, R, err};
use crate::msgr::mw::Message;
use crate::msgr::rpsig::{self, Signaling};

/// The DGW host of Instagram.
pub(crate) const DGW_HOST: &str = "gateway.instagram.com";

/// The call socket's address: the parameters the web pages put in the query, the app's ids.
pub(crate) fn rpsignaling_url(fbid: &str, device_id: &str, logging_id: &str) -> String {
    format!(
        "wss://{DGW_HOST}/ws/rpsignaling?x-dgw-appid={APP_ID}&x-dgw-appversion=0&x-dgw-authtype=6:0&x-dgw-version=5\
         &x-dgw-uuid={fbid}&x-dgw-tier=prod&x-dgw-loggingid={logging_id}&x-dgw-deviceid={device_id}&x-dgw-app-stream-group=group1"
    )
}

/// The headers the app's DGW streams carry: its Bearer token wrapped as `{"authorization": …}`
/// in unpadded base64url, and its ids.
pub(crate) fn dgw_headers(authorization: &str, fbid: &str, device_id: &str, family_device_id: &str, user_agent: &str, trace: &str) -> Vec<(&'static str, String)> {
    let auth = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(json!({ "authorization": authorization }).to_string());
    vec![
        ("authorization", auth),
        ("user-agent", user_agent.to_string()),
        ("x-dgw-authtype", "6:0".into()),
        ("x-dgw-uuid", fbid.to_string()),
        ("x-dgw-appid", APP_ID.into()),
        ("x-dgw-appversion", APP_VERSION.into()),
        ("x-dgw-deviceid", device_id.to_string()),
        ("x-dgw-fdid", family_device_id.to_string()),
        ("x-dgw-version", "9".into()),
        ("x-dgw-streamgrouptraceid", trace.to_string()),
        ("x-dgw-loggingid", trace.to_string()),
        ("x-dgw-app-stream-group", "group1".into()),
        ("x-fb-http-engine", "Tigon/MNS/TCP".into()),
    ]
}

impl Native {
    /// Opens the call signalling stream for the account whose Facebook id is `fbid`.
    pub(crate) async fn open_call_stream(&self, fbid: &str) -> R<(Signaling, mpsc::UnboundedReceiver<Message>)> {
        let s = self.saved_session().ok_or_else(|| err("Instagram: no native session, log in again"))?;
        let trace = crate::instagram::uuid4();
        let mut h = dgw_headers(&s.authorization, fbid, &self.device.device_id, &self.device.phone_id, &self.hardware.user_agent(&self.locale), &trace);
        h.push(("x-fb-friendly-name", "StreamGroup:establishStream".into()));
        rpsig::open_http(&self.http, &format!("https://{DGW_HOST}/rpsignaling"), &h, "instagram").await.map_err(err)
    }

    /// The account's Facebook id (`interop_messaging_user_fbid`), which the DGW sockets name
    /// the user by.
    pub(crate) async fn own_fbid(&self) -> R<String> {
        let me = self.saved_session().map(|s| s.user_id).filter(|u| !u.is_empty()).ok_or_else(|| err("Instagram: no native session, log in again"))?;
        let v = self.authed_get(&format!("users/{me}/info/"), &[]).await?;
        v.pointer("/user/interop_messaging_user_fbid")
            .or_else(|| v.pointer("/user/fbid_v2"))
            .and_then(super::direct::id_str)
            .filter(|s| !s.is_empty() && s != "0")
            .ok_or_else(|| err("Instagram gave no Facebook id for the account"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::msgr::dgw;
    use futures_util::{SinkExt, StreamExt};

    #[test]
    fn the_call_socket_carries_the_apps_token_and_ids() {
        let u = rpsignaling_url("100000000000001", "dev-uuid", "log");
        assert!(u.starts_with("wss://gateway.instagram.com/ws/rpsignaling?"));
        assert!(u.contains(&format!("x-dgw-appid={APP_ID}")) && u.contains("x-dgw-authtype=6:0") && u.contains("x-dgw-uuid=100000000000001"));
        let h = dgw_headers("Bearer IGT:2:abc", "1", "d", "f", "ua", "t");
        let auth = &h.iter().find(|(k, _)| *k == "authorization").unwrap().1;
        let raw = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(auth).unwrap();
        assert_eq!(serde_json::from_slice::<serde_json::Value>(&raw).unwrap()["authorization"], "Bearer IGT:2:abc");
    }

    /// Asks for a call room for test_account's chat with the website's InstagramEnterCallMutation
    /// sent to the app's GraphQL by its relay doc id. A room alone rings no one. Prints whether
    /// a room came back.
    ///   IG_LIVE_DIR=... IG_LIVE_CALL=test_account cargo test --lib ig::native::calls::tests::live_enter_call_probe -- --ignored --nocapture
    #[tokio::test]
    #[ignore = "asks Instagram for a call room"]
    async fn live_enter_call_probe() {
        if std::env::var("IG_LIVE_CALL").as_deref() != Ok(crate::ig::native::TEST_ACCOUNT) {
            return println!("(set IG_LIVE_CALL=test_account)");
        }
        let Ok(dir) = std::env::var("IG_LIVE_DIR") else { return println!("(set IG_LIVE_DIR)") };
        struct Quiet;
        impl crate::inbox::ChangeListener for Quiet {
            fn on_change(&self, _: String) {}
        }
        let inbox = std::sync::Arc::new(crate::inbox::Inbox::open(std::path::Path::new(&dir), std::sync::Arc::new(Quiet)).unwrap());
        let n = Native::new(inbox, 0).unwrap();
        let fbid = n.own_fbid().await.expect("fbid");
        let page = n.inbox(None, 20).await.expect("inbox");
        let Some(t) = page.threads.iter().find(|t| !t.is_group && t.users.len() == 1 && t.users[0].username == crate::ig::native::TEST_ACCOUNT) else {
            return println!("(no chat with test_account in the first page)");
        };
        let peer_pk = t.users[0].pk.clone();
        let peer_fbid = n
            .authed_get(&format!("users/{peer_pk}/info/"), &[])
            .await
            .ok()
            .and_then(|v| v.pointer("/user/interop_messaging_user_fbid").and_then(super::super::direct::id_str))
            .unwrap_or_default();
        println!("peer fbid given: {}", !peer_fbid.is_empty());
        let my_pk = n.saved_session().map(|s| s.user_id).unwrap_or_default();
        for (label, peer, actor) in [("fbid/fbid", peer_fbid.as_str(), fbid.as_str()), ("pk/pk", peer_pk.as_str(), my_pk.as_str()), ("fbid/pk", peer_fbid.as_str(), my_pk.as_str())] {
            if peer.is_empty() {
                continue;
            }
            let vars = json!({ "input": { "ig_thread_id": t.thread_id, "peer_id": peer, "server_info_data": null, "actor_id": actor, "client_mutation_id": "1" } });
            for url in ["https://i.instagram.com/graphql/query"] {
                let rb = n.http.post(url).header("X-FB-Friendly-Name", "InstagramEnterCallMutation").form(&[
                    ("doc_id", "28121577240779920".to_string()),
                    ("variables", vars.to_string()),
                    ("fb_api_req_friendly_name", "InstagramEnterCallMutation".to_string()),
                    ("method", "post".to_string()),
                    ("format", "json".to_string()),
                    ("server_timestamps", "true".to_string()),
                ]);
                match n.authed_send("InstagramEnterCallMutation", rb).await {
                    Ok(v) => {
                        let room = v.pointer("/data/instagram_enter_call_mutation/room_id").and_then(serde_json::Value::as_str).unwrap_or("");
                        let errs = v.get("errors").map(|e| e.to_string()).unwrap_or_default();
                        println!("[{label}, {url}] room: {} (prefix {:?}); errors: {}; keys {:?}; data {}", !room.is_empty(), room.split(':').next(), &errs[..errs.len().min(300)], v.as_object().map(|o| o.keys().cloned().collect::<Vec<_>>()), v.get("extensions").map(|d| d.to_string().chars().take(400).collect::<String>()).unwrap_or_default());
                    }
                    Err(e) => println!("[{label}, {url}] ERROR {}", e.to_string().chars().take(300).collect::<String>()),
                }
            }
        }
    }

    /// Holds the app's call stream open for `IG_LIVE_LISTEN_S` seconds (default 300) and prints
    /// the multiway messages that come: for a RING, how its conference is named (the part before
    /// the ':' only), its conference type, and whether a caller and thread are given. Answers
    /// nothing, so a call only rings. Run with:
    ///   IG_LIVE_DIR=... cargo test --lib ig::native::calls::tests::live_ring_listen -- --ignored --nocapture
    #[tokio::test]
    #[ignore = "listens on Instagram's call stream"]
    async fn live_ring_listen() {
        let Ok(dir) = std::env::var("IG_LIVE_DIR") else { return println!("(set IG_LIVE_DIR)") };
        let secs: u64 = std::env::var("IG_LIVE_LISTEN_S").ok().and_then(|s| s.parse().ok()).unwrap_or(300);
        struct Quiet;
        impl crate::inbox::ChangeListener for Quiet {
            fn on_change(&self, _: String) {}
        }
        let inbox = std::sync::Arc::new(crate::inbox::Inbox::open(std::path::Path::new(&dir), std::sync::Arc::new(Quiet)).unwrap());
        let n = Native::new(inbox, 0).unwrap();
        let Some(s) = n.saved_session() else { return println!("(no saved session)") };
        let fbid = n.own_fbid().await.expect("fbid");
        let ua = n.hardware.user_agent("fr_FR");
        let until = tokio::time::Instant::now() + std::time::Duration::from_secs(secs);
        let started = tokio::time::Instant::now();
        let mut opened = 0;
        'streams: while tokio::time::Instant::now() < until {
            opened += 1;
            let trace = crate::instagram::uuid4();
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
            let body = futures_util::stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|b| (Ok::<_, std::io::Error>(b), rx)) });
            // The client's 40 s request timeout would cut the stream: a call stream lives for hours.
            let mut rb = n.http.post(format!("https://{DGW_HOST}/rpsignaling")).timeout(std::time::Duration::from_secs(24 * 3600)).body(wreq::Body::wrap_stream(body));
            for (k, v) in dgw_headers(&s.authorization, &fbid, &n.device.device_id, &n.device.phone_id, &ua, &trace) {
                rb = rb.header(k, if k == "x-dgw-version" { "9".to_string() } else { v });
            }
            rb = rb.header("x-fb-friendly-name", "StreamGroup:establishStream");
            tx.send(dgw::frame(dgw::T_OPEN, 0, b"{}")).unwrap();
            let resp = match rb.send().await {
                Ok(r) => r,
                Err(e) => {
                    println!("[{}s] stream {opened} error: {e}", started.elapsed().as_secs());
                    tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                    continue;
                }
            };
            println!("[{}s] stream {opened}: HTTP {} — call the account now", started.elapsed().as_secs(), resp.status().as_u16());
            let mut stream = resp.bytes_stream();
            let mut ping = tokio::time::interval(std::time::Duration::from_secs(10));
            let mut buf: Vec<u8> = Vec::new();
            loop {
                tokio::select! {
                    _ = tokio::time::sleep_until(until) => break 'streams,
                    _ = ping.tick() => { let _ = tx.send(vec![dgw::T_PING]); }
                    chunk = stream.next() => {
                        let chunk = match chunk {
                            Some(Ok(c)) => c,
                            Some(Err(e)) => { println!("[{}s] stream {opened} error: {e}", started.elapsed().as_secs()); break }
                            None => { println!("[{}s] stream {opened} ended", started.elapsed().as_secs()); break }
                        };
                        buf.extend_from_slice(&chunk);
                        let (frames, used) = dgw::complete_frames(&buf);
                        let frames: Vec<(u8, u16, Vec<u8>)> = frames.iter().map(|f| (f.kind, f.stream, f.body.to_vec())).collect();
                        buf.drain(..used);
                        for (kind, stream_id, fbody) in frames {
                            let f = dgw::Frame { kind, stream: stream_id, body: &fbody };
                            match f.kind {
                                dgw::T_PING => { let _ = tx.send(vec![dgw::T_PONG]); }
                                dgw::T_PONG => {}
                                dgw::T_DATA | dgw::T_XDATA => {
                                    let Some((seq, want_ack, body)) = f.data() else { continue };
                                    if want_ack {
                                        let _ = tx.send(dgw::ack(f.stream, seq));
                                    }
                                    match crate::msgr::mw::unwrap(body) {
                                        Ok(m) => {
                                            let conf = m.conference();
                                            print!("[{}s] ← kind {} (conference prefix {:?})", started.elapsed().as_secs(), m.kind(), conf.split(':').next().unwrap_or(""));
                                            if m.kind() == crate::msgr::mw::RING {
                                                if let Ok(r) = crate::msgr::mw::Ring::parse(&m) {
                                                    print!(" RING type {}, video {}, caller given {}, peer given {}, server_info given {}", r.conference_type, r.video, !r.caller.is_empty(), !r.peer_id.is_empty(), !r.server_info.is_empty());
                                                }
                                            }
                                            println!();
                                        }
                                        Err(e) => println!("data frame of {} bytes not read: {e}", body.len()),
                                    }
                                }
                                k => println!("[{}s] frame kind {k} ({:02x?})", started.elapsed().as_secs(), &f.body[..f.body.len().min(16)]),
                            }
                        }
                    }
                }
            }
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
        println!("done");
    }

    /// Holds three call streams open side by side for `IG_LIVE_HOLD_S` seconds (default 120),
    /// reopening each when it drops, and prints how long each one lived: (a) as now, (b) with
    /// the region hint and the app's full header set, (c) as (b) without our own pings.
    ///   IG_LIVE_DIR=... cargo test --lib ig::native::calls::tests::live_stream_hold -- --ignored --nocapture
    #[tokio::test]
    #[ignore = "holds Instagram's call streams open"]
    async fn live_stream_hold() {
        let Ok(dir) = std::env::var("IG_LIVE_DIR") else { return println!("(set IG_LIVE_DIR)") };
        let secs: u64 = std::env::var("IG_LIVE_HOLD_S").ok().and_then(|s| s.parse().ok()).unwrap_or(120);
        struct Quiet;
        impl crate::inbox::ChangeListener for Quiet {
            fn on_change(&self, _: String) {}
        }
        let inbox = std::sync::Arc::new(crate::inbox::Inbox::open(std::path::Path::new(&dir), std::sync::Arc::new(Quiet)).unwrap());
        let n = std::sync::Arc::new(Native::new(inbox, 0).unwrap());
        let s = n.saved_session().expect("session");
        let fbid = n.own_fbid().await.expect("fbid");
        let doc = "52232106014967282544118369806";
        let rb = n
            .http
            .post("https://i.instagram.com/graphql_www")
            .header("X-FB-Friendly-Name", "IGRealtimeRegionHintQuery")
            .header("X-Root-Field-Name", "xdt_igd_msg_region")
            .header("X-GraphQL-Client-Library", "pando")
            .header("X-Client-Doc-Id", doc)
            .form(&[
                ("method", "post".to_string()),
                ("format", "json".to_string()),
                ("server_timestamps", "true".to_string()),
                ("locale", "user".to_string()),
                ("fb_api_req_friendly_name", "IGRealtimeRegionHintQuery".to_string()),
                ("client_doc_id", doc.to_string()),
                ("variables", "{}".to_string()),
            ]);
        let region = n.authed_send("IGRealtimeRegionHintQuery", rb).await.ok().and_then(|v| v.pointer("/data/xdt_igd_msg_region/region").and_then(serde_json::Value::as_str).map(String::from)).unwrap_or_default();
        println!("region hint: {}", if region.is_empty() { "none".to_string() } else { format!("given ({} chars)", region.len()) });
        let ua = n.hardware.user_agent("fr_FR");
        let until = tokio::time::Instant::now() + std::time::Duration::from_secs(secs);
        let run = |label: &'static str, full: bool, pings: bool| {
            let (n, s, fbid, ua, region) = (n.clone(), s.clone(), fbid.clone(), ua.clone(), region.clone());
            async move {
                let mut lives = Vec::new();
                while tokio::time::Instant::now() < until {
                    let start = tokio::time::Instant::now();
                    let trace = crate::instagram::uuid4();
                    let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
                    let body = futures_util::stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|b| (Ok::<_, std::io::Error>(b), rx)) });
                    let mut rb = n.http.post(format!("https://{DGW_HOST}/rpsignaling")).timeout(std::time::Duration::from_secs(24 * 3600)).body(wreq::Body::wrap_stream(body));
                    for (k, v) in dgw_headers(&s.authorization, &fbid, &n.device.device_id, &n.device.phone_id, &ua, &trace) {
                        rb = rb.header(k, if k == "x-dgw-version" { "9".to_string() } else { v });
                    }
                    rb = rb.header("x-fb-friendly-name", "StreamGroup:establishStream");
                    if full {
                        rb = rb
                            .header("x-fb-request-analytics-tags", format!(r#"{{"network_tags":{{"product":"{APP_ID}","purpose":"none","retry_attempt":"0"}},"application_tags":"distribgw"}}"#))
                            .header("x-fb-client-ip", "True")
                            .header("x-fb-server-cluster", "True");
                        if !region.is_empty() {
                            rb = rb.header("x-dgw-regionhint", region.clone());
                        }
                    }
                    tx.send(dgw::frame(dgw::T_OPEN, 0, b"{}")).unwrap();
                    let resp = match rb.send().await {
                        Ok(r) => r,
                        Err(e) => {
                            lives.push(format!("err({})", e.to_string().chars().take(40).collect::<String>()));
                            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                            continue;
                        }
                    };
                    let mut stream = resp.bytes_stream();
                    let mut ping = tokio::time::interval(std::time::Duration::from_secs(10));
                    let mut end = String::new();
                    loop {
                        tokio::select! {
                            _ = tokio::time::sleep_until(until) => { end = "held".into(); break }
                            _ = ping.tick(), if pings => { let _ = tx.send(vec![dgw::T_PING]); }
                            chunk = stream.next() => match chunk {
                                Some(Ok(c)) => for f in dgw::frames(&c) {
                                    if f.kind == dgw::T_PING { let _ = tx.send(vec![dgw::T_PONG]); }
                                    if f.kind == dgw::T_DRAIN || f.kind == dgw::T_END || f.kind == dgw::T_DEAUTH { end = format!("frame {}", f.kind); }
                                },
                                Some(Err(_)) => { if end.is_empty() { end = "reset".into() } break }
                                None => { if end.is_empty() { end = "ended".into() } break }
                            }
                        }
                    }
                    lives.push(format!("{}s {end}", start.elapsed().as_secs()));
                    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                }
                println!("[{label}] lives: {}", lives.join(", "));
            }
        };
        tokio::join!(run("a now", false, true), run("b full+region", true, true), run("c full, no pings", true, false));
    }

    /// Whether the inbox's users carry their Facebook (messaging) id: prints the key names only.
    #[tokio::test]
    #[ignore = "reads the inbox"]
    async fn live_inbox_user_ids() {
        let Ok(dir) = std::env::var("IG_LIVE_DIR") else { return println!("(set IG_LIVE_DIR)") };
        struct Quiet;
        impl crate::inbox::ChangeListener for Quiet {
            fn on_change(&self, _: String) {}
        }
        let inbox = std::sync::Arc::new(crate::inbox::Inbox::open(std::path::Path::new(&dir), std::sync::Arc::new(Quiet)).unwrap());
        let n = Native::new(inbox, 0).unwrap();
        let v = n.authed_get("direct_v2/inbox/", &[("limit", "5".to_string())]).await.expect("inbox");
        let u = v.pointer("/inbox/threads/0/users/0").cloned().unwrap_or_default();
        let keys: Vec<_> = u.as_object().map(|o| o.keys().filter(|k| k.contains("fb") || k.contains("interop") || k.contains("id")).cloned().collect()).unwrap_or_default();
        println!("user id keys: {keys:?}; interop given {}", u.get("interop_messaging_user_fbid").is_some_and(|x| !x.is_null()));
    }

    /// The app's DGW streams are HTTP/2 POSTs whose request and answer bodies carry the DGW
    /// frames (seen in mautrix-meta, AGPL, facts only). Opens one on each path asked, with the
    /// app's token, asks for its stream and prints what the gateway answers. Places no call.
    ///   IG_LIVE_DIR=... cargo test --lib ig::native::calls::tests::live_dgw_http_probe -- --ignored --nocapture
    #[tokio::test]
    #[ignore = "opens Instagram's DGW streams"]
    async fn live_dgw_http_probe() {
        let Ok(dir) = std::env::var("IG_LIVE_DIR") else { return println!("(set IG_LIVE_DIR)") };
        struct Quiet;
        impl crate::inbox::ChangeListener for Quiet {
            fn on_change(&self, _: String) {}
        }
        let inbox = std::sync::Arc::new(crate::inbox::Inbox::open(std::path::Path::new(&dir), std::sync::Arc::new(Quiet)).unwrap());
        let n = Native::new(inbox, 0).unwrap();
        let Some(s) = n.saved_session() else { return println!("(no saved session)") };
        let fbid = match n.own_fbid().await {
            Ok(f) => f,
            Err(e) => return println!("FBID error: {e}"),
        };
        let ua = n.hardware.user_agent("fr_FR");
        for (path, group) in [("lightspeed", "lightspeed"), ("rpsignaling", "group1"), ("rpsignaling", "rpsignaling")] {
            let trace = crate::instagram::uuid4();
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
            let body = futures_util::stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|b| (Ok::<_, std::io::Error>(b), rx)) });
            let mut rb = n.http.post(format!("https://{DGW_HOST}/{path}")).body(wreq::Body::wrap_stream(body));
            for (k, v) in dgw_headers(&s.authorization, &fbid, &n.device.device_id, &n.device.phone_id, &ua, &trace) {
                let v = match k {
                    "x-dgw-version" => "9".to_string(),
                    "x-dgw-app-stream-group" => group.to_string(),
                    _ => v,
                };
                rb = rb.header(k, v);
            }
            rb = rb.header("x-fb-friendly-name", "StreamGroup:establishStream");
            tx.send(dgw::frame(dgw::T_OPEN, 0, b"{}")).unwrap();
            print!("[{path}, group {group}] ");
            let resp = match tokio::time::timeout(std::time::Duration::from_secs(15), rb.send()).await {
                Ok(Ok(r)) => r,
                Ok(Err(e)) => {
                    println!("ERROR {e}");
                    continue;
                }
                Err(_) => {
                    println!("no answer in 15 s");
                    continue;
                }
            };
            println!("HTTP {} {:?}", resp.status().as_u16(), resp.version());
            let mut stream = resp.bytes_stream();
            let until = tokio::time::Instant::now() + std::time::Duration::from_secs(8);
            let mut buf = Vec::new();
            while let Ok(Some(Ok(chunk))) = tokio::time::timeout_at(until, stream.next()).await {
                buf.extend_from_slice(&chunk);
                for f in dgw::frames(&buf) {
                    if f.kind == dgw::T_OPEN {
                        println!("  stream answer: {:?}", String::from_utf8_lossy(&f.body[..f.body.len().min(200)]));
                    } else {
                        println!("  frame kind {} ({} bytes)", f.kind, f.body.len());
                    }
                }
                if dgw::frames(&buf).is_empty() {
                    println!("  raw {} bytes: {:02x?}", buf.len(), &buf[..buf.len().min(48)]);
                }
                buf.clear();
            }
            drop(tx);
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        }
    }

    /// Opens the call socket with the app's token and asks for its stream, then listens 20 s:
    /// prints whether the gateway took the token and the kinds of frames it sent. Places no
    /// call. Run with:
    ///   IG_LIVE_DIR=... cargo test --lib ig::native::calls::tests::live_rpsignaling_probe -- --ignored --nocapture
    #[tokio::test]
    #[ignore = "opens Instagram's call socket"]
    async fn live_rpsignaling_probe() {
        let Ok(dir) = std::env::var("IG_LIVE_DIR") else { return println!("(set IG_LIVE_DIR)") };
        struct Quiet;
        impl crate::inbox::ChangeListener for Quiet {
            fn on_change(&self, _: String) {}
        }
        let inbox = std::sync::Arc::new(crate::inbox::Inbox::open(std::path::Path::new(&dir), std::sync::Arc::new(Quiet)).unwrap());
        let n = Native::new(inbox, 0).unwrap();
        let Some(s) = n.saved_session() else { return println!("(no saved session)") };
        let fbid = match n.own_fbid().await {
            Ok(f) => f,
            Err(e) => return println!("FBID error: {e}"),
        };
        println!("fbid: given");
        let ua = n.hardware.user_agent("fr_FR");
        // (wrapped token, dgw version, parameters in the query too, path)
        for (wrapped, version, query, path) in [
            (true, "9", false, "rpsignaling"),
            (false, "9", false, "rpsignaling"),
            (false, "5", true, "rpsignaling"),
            (true, "5", true, "rpsignaling"),
            (true, "9", false, "lightspeed"),
        ] {
            let trace = crate::instagram::uuid4();
            let url = if query { rpsignaling_url(&fbid, &n.device.device_id, &trace).replace("/ws/rpsignaling", &format!("/ws/{path}")) } else { format!("wss://{DGW_HOST}/ws/{path}") };
            let mut b = tokio_websockets::ClientBuilder::new().uri(&url).unwrap();
            for (k, v) in dgw_headers(&s.authorization, &fbid, &n.device.device_id, &n.device.phone_id, &ua, &trace) {
                let v = match k {
                    "authorization" if !wrapped => s.authorization.clone(),
                    "x-dgw-version" => version.to_string(),
                    "x-dgw-app-stream-group" if path == "lightspeed" => "lightspeed".into(),
                    _ => v,
                };
                b = b.add_header(http::HeaderName::from_static(k), http::HeaderValue::from_str(&v).unwrap()).unwrap();
            }
            print!("[wrapped {wrapped}, v{version}, query {query}, {path}] ");
            let mut ws = match b.connect().await {
                Ok((ws, _)) => ws,
                Err(e) => {
                    println!("SOCKET refused: {e}");
                    continue;
                }
            };
            ws.send(tokio_websockets::Message::binary(dgw::frame(dgw::T_OPEN, 0, b"{}"))).await.unwrap();
            let until = tokio::time::Instant::now() + std::time::Duration::from_secs(8);
            let mut said = false;
            while let Ok(Some(msg)) = tokio::time::timeout_at(until, ws.next()).await {
                let Ok(msg) = msg else { break };
                if msg.is_close() {
                    println!("closed: {:?}", msg.as_close());
                    said = true;
                    break;
                }
                for f in dgw::frames(&msg.as_payload()[..]) {
                    if f.kind == dgw::T_OPEN {
                        let v: serde_json::Value = serde_json::from_slice(f.body).unwrap_or_default();
                        println!("stream answer: code {}", v["code"]);
                        said = true;
                    }
                }
                if said {
                    break;
                }
            }
            if !said {
                println!("no answer in 8 s");
            }
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        }
    }
}
