//! Lab: prints a base64 (or hex with "hex:") compact-Thrift blob's structure.
use base64::Engine as _;
fn main() {
    let a = std::env::args().nth(1).unwrap();
    let b = if let Some(h) = a.strip_prefix("hex:") { (0..h.len()).step_by(2).map(|i| u8::from_str_radix(&h[i..i + 2], 16).unwrap()).collect() } else { base64::engine::general_purpose::STANDARD.decode(a.trim()).unwrap() };
    println!("{} bytes", b.len());
    match omnicore::msgr::thrift::Struct::decode(&b) {
        Ok((s, rest)) => { print(&s, 0); println!("rest {} bytes", rest.len()) }
        Err(e) => println!("not thrift: {e}"),
    }
}

fn print(s: &omnicore::msgr::thrift::Struct, d: usize) {
    use omnicore::msgr::thrift::Value;
    for (id, v) in &s.fields {
        let pad = "  ".repeat(d);
        match v {
            Value::Struct(x) => { println!("{pad}{id}: {{"); print(x, d + 1); println!("{pad}}}"); }
            Value::Bin(b) => println!("{pad}{id}: bin {} {}", b.len(), b.iter().take(40).map(|c| format!("{c:02x}")).collect::<String>()),
            other => println!("{pad}{id}: {other:?}"),
        }
    }
}
