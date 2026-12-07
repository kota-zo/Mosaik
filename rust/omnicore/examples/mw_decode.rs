//! Lab: decodes the rpsignaling frames of a capture (capcall.py JSON lines: ev sent/recv,
//! op 2, data base64) into MW messages, with each body's structure (long strings cut).
//! usage: mw_decode <capture.jsonl> [full]   ("full" prints SDPs whole)
use base64::Engine as _;
use omnicore::msgr::{dgw, mw, thrift::{Struct, Value}};

fn show(v: &Value, depth: usize, full: bool, out: &mut String) {
    let pad = "  ".repeat(depth);
    match v {
        Value::Struct(s) => {
            out.push_str("{\n");
            show_struct(s, depth + 1, full, out);
            out.push_str(&format!("{pad}}}"));
        }
        Value::Bin(b) => {
            let s = String::from_utf8_lossy(b);
            let printable = b.iter().all(|c| *c >= 9 && (*c >= 32 || *c == 10 || *c == 13 || *c == 9) || *c >= 128);
            if printable {
                let s = if full || s.len() <= 160 { s.to_string() } else { format!("{}… ({} bytes)", &s[..s.char_indices().nth(160).map(|x| x.0).unwrap_or(s.len())], s.len()) };
                out.push_str(&format!("{:?}", s));
            } else {
                out.push_str(&format!("<{} bytes>", b.len()));
            }
        }
        Value::List { items, set, .. } => {
            out.push_str(if *set { "set[" } else { "[" });
            for (i, it) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                show(it, depth + 1, full, out);
            }
            out.push(']');
        }
        Value::Map { entries, .. } => {
            out.push_str("map{");
            for (k, v) in entries {
                out.push_str(&format!("\n{pad}  "));
                show(k, depth + 1, full, out);
                out.push_str(": ");
                show(v, depth + 1, full, out);
            }
            out.push('}');
        }
        other => out.push_str(&format!("{other:?}")),
    }
}

fn show_struct(s: &Struct, depth: usize, full: bool, out: &mut String) {
    let pad = "  ".repeat(depth);
    for (id, v) in &s.fields {
        out.push_str(&format!("{pad}{id}: "));
        show(v, depth, full, out);
        out.push('\n');
    }
}

fn main() {
    let path = std::env::args().nth(1).expect("capture");
    let full = std::env::args().nth(2).as_deref() == Some("full");
    for line in std::fs::read_to_string(path).unwrap().lines() {
        let r: serde_json::Value = serde_json::from_str(line).unwrap();
        let ev = r["ev"].as_str().unwrap_or("");
        if (ev != "sent" && ev != "recv") || r["op"] != 2 {
            continue;
        }
        let Ok(raw) = base64::engine::general_purpose::STANDARD.decode(r["data"].as_str().unwrap_or("")) else { continue };
        for f in dgw::frames(&raw) {
            let Some((_, _, payload)) = f.data() else { continue };
            if payload.first() == Some(&b'{') {
                println!("{ev} json {}", String::from_utf8_lossy(payload));
                continue;
            }
            match mw::unwrap(payload) {
                Ok(m) => {
                    let mut out = String::new();
                    show_struct(&m.body, 1, full, &mut out);
                    println!("== {ev} {} t={:.1} sock={}\n  header:\n{}  body:\n{}", m.summary(), r["t"].as_f64().unwrap_or(0.0) % 1000.0, r["id"].as_str().unwrap_or(""), {
                        let mut h = String::new();
                        show_struct(&m.header, 2, full, &mut h);
                        h
                    }, out);
                }
                Err(e) => println!("{ev} undecoded ({e}), {} bytes", payload.len()),
            }
        }
    }
}
