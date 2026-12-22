//! Speech to text while they speak, for the call agent: the call's sound goes as it comes to a
//! service that transcribes it live (Deepgram's streaming API), and says when they finished a
//! sentence. The words are there when they stop: nothing is left to transcribe then.
//!
//! One connection for the whole call (opening it takes a moment), kept open between two turns.
//! Anything wrong with it and the agent goes back to transcribing pieces (agent.rs).

use std::sync::mpsc;
use std::time::Duration;

use serde_json::Value;

/// What the live service says.
#[derive(Debug, PartialEq)]
pub enum Heard {
    /// Words it won't change any more; `end`: it thinks they finished speaking.
    Words { text: String, end: bool },
    /// They stopped speaking (its own pause detection), with nothing more to add.
    End,
    /// The connection failed or closed: transcribe otherwise from now on.
    Broken(String),
}

enum Out {
    Audio(Vec<u8>),
    /// Say now what it has so far (the end of a turn decided here).
    Finalize,
}

/// Sound waiting to go out: about 30 s of it (20 ms at a time). More means the connection
/// hangs: given up rather than piled up in memory.
const WAITING_MAX: usize = 1500;

pub struct Live {
    out: tokio::sync::mpsc::Sender<Out>,
    pub heard: mpsc::Receiver<Heard>,
    _thread: std::thread::JoinHandle<()>,
}

/// The live address and query for Deepgram: linear 16 kHz mono, words final after a short pause.
pub fn deepgram_url(base: &str, model: &str, language: &str, endpointing_ms: u64) -> String {
    let ws = base.replacen("https://", "wss://", 1).replacen("http://", "ws://", 1);
    let model = if model.is_empty() { "nova-3" } else { model };
    let lang = if language.is_empty() { "multi".to_string() } else { language.to_string() };
    format!("{ws}/listen?model={model}&language={lang}&encoding=linear16&sample_rate=16000&channels=1&interim_results=true&smart_format=true&punctuate=true&endpointing={endpointing_ms}&utterance_end_ms=1000&vad_events=true")
}

/// One message from Deepgram, read.
pub fn read_deepgram(text: &str) -> Option<Heard> {
    let v: Value = serde_json::from_str(text).ok()?;
    match v["type"].as_str()? {
        "Results" => {
            if v["is_final"] != true {
                return None;
            }
            let text = v["channel"]["alternatives"][0]["transcript"].as_str().unwrap_or("").trim().to_string();
            let end = v["speech_final"] == true;
            if text.is_empty() && !end {
                return None;
            }
            Some(Heard::Words { text, end })
        }
        "UtteranceEnd" => Some(Heard::End),
        "Error" => Some(Heard::Broken(v["description"].as_str().or(v["message"].as_str()).unwrap_or("error").to_string())),
        _ => None,
    }
}

impl Live {
    /// Opens the connection (waits for it, up to 5 s).
    pub fn open(url: String, key: String) -> Result<Live, String> {
        let (out, mut out_rx) = tokio::sync::mpsc::channel::<Out>(WAITING_MAX);
        let (heard_tx, heard) = mpsc::channel::<Heard>();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
        let thread = std::thread::Builder::new()
            .name("live speech to text".into())
            .spawn(move || {
                let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                    Ok(rt) => rt,
                    Err(e) => {
                        let _ = ready_tx.send(Err(e.to_string()));
                        return;
                    }
                };
                rt.block_on(async move {
                    use futures_util::{SinkExt, StreamExt};
                    use tokio_websockets::Message;
                    let uri: hyper::Uri = match url.parse() {
                        Ok(u) => u,
                        Err(e) => {
                            let _ = ready_tx.send(Err(format!("address: {e}")));
                            return;
                        }
                    };
                    let auth = match hyper::header::HeaderValue::from_str(&format!("Token {key}")) {
                        Ok(v) => v,
                        Err(e) => {
                            let _ = ready_tx.send(Err(e.to_string()));
                            return;
                        }
                    };
                    let builder = match tokio_websockets::ClientBuilder::from_uri(uri).add_header(hyper::header::AUTHORIZATION, auth) {
                        Ok(b) => b,
                        Err(e) => {
                            let _ = ready_tx.send(Err(e.to_string()));
                            return;
                        }
                    };
                    let ws = match tokio::time::timeout(Duration::from_secs(5), builder.connect()).await {
                        Ok(Ok((ws, _))) => ws,
                        Ok(Err(e)) => {
                            let _ = ready_tx.send(Err(format!("refused: {e} (check the key)")));
                            return;
                        }
                        Err(_) => {
                            let _ = ready_tx.send(Err("no answer within 5 s".into()));
                            return;
                        }
                    };
                    let _ = ready_tx.send(Ok(()));
                    let (mut tx, mut rx) = ws.split();
                    // Deepgram closes a connection with no sound for 10 s: kept alive between turns.
                    let mut keep = tokio::time::interval(Duration::from_secs(4));
                    loop {
                        tokio::select! {
                            o = out_rx.recv() => match o {
                                Some(Out::Audio(b)) => {
                                    if tx.send(Message::binary(b)).await.is_err() {
                                        let _ = heard_tx.send(Heard::Broken("the connection closed".into()));
                                        break;
                                    }
                                }
                                Some(Out::Finalize) => {
                                    let _ = tx.send(Message::text(r#"{"type":"Finalize"}"#)).await;
                                }
                                None => {
                                    let _ = tx.send(Message::text(r#"{"type":"CloseStream"}"#)).await;
                                    let _ = tx.close().await;
                                    break;
                                }
                            },
                            _ = keep.tick() => {
                                let _ = tx.send(Message::text(r#"{"type":"KeepAlive"}"#)).await;
                            }
                            m = rx.next() => match m {
                                Some(Ok(m)) => {
                                    if let Some(h) = m.as_text().and_then(read_deepgram) {
                                        let broken = matches!(h, Heard::Broken(_));
                                        if heard_tx.send(h).is_err() || broken {
                                            break;
                                        }
                                    }
                                }
                                Some(Err(e)) => {
                                    let _ = heard_tx.send(Heard::Broken(e.to_string()));
                                    break;
                                }
                                None => {
                                    let _ = heard_tx.send(Heard::Broken("the service closed the connection".into()));
                                    break;
                                }
                            }
                        }
                    }
                });
            })
            .map_err(|e| e.to_string())?;
        match ready_rx.recv_timeout(Duration::from_secs(7)) {
            Ok(Ok(())) => Ok(Live { out, heard, _thread: thread }),
            Ok(Err(e)) => Err(format!("live speech to text: {e}")),
            Err(_) => Err("live speech to text: no answer".into()),
        }
    }

    /// Sends sound (16 kHz mono samples). False: the connection is gone, or too far behind.
    pub fn send(&self, samples: &[i16]) -> bool {
        let bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        self.out.try_send(Out::Audio(bytes)).is_ok()
    }

    /// Asks for what it has so far, now.
    pub fn finalize(&self) {
        let _ = self.out.try_send(Out::Finalize);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deepgram_messages() {
        assert_eq!(
            read_deepgram(r#"{"type":"Results","is_final":true,"speech_final":true,"channel":{"alternatives":[{"transcript":"Bonjour, ça va ?"}]}}"#),
            Some(Heard::Words { text: "Bonjour, ça va ?".into(), end: true })
        );
        // Interim words change still: not taken.
        assert_eq!(read_deepgram(r#"{"type":"Results","is_final":false,"channel":{"alternatives":[{"transcript":"Bonj"}]}}"#), None);
        assert_eq!(read_deepgram(r#"{"type":"Results","is_final":true,"speech_final":false,"channel":{"alternatives":[{"transcript":""}]}}"#), None);
        assert_eq!(read_deepgram(r#"{"type":"UtteranceEnd","last_word_end":2.1}"#), Some(Heard::End));
        assert_eq!(read_deepgram(r#"{"type":"Metadata"}"#), None);
        let u = deepgram_url("https://api.deepgram.com/v1", "", "fr", 300);
        assert!(u.starts_with("wss://api.deepgram.com/v1/listen?model=nova-3&language=fr&encoding=linear16&sample_rate=16000"));
        assert!(u.contains("endpointing=300"));
    }
}
