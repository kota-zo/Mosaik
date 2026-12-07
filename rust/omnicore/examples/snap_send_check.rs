//! Verify a single captured Snapchat CHAT exchange in memory. Input is the selected room UUID
//! (36 ASCII bytes), then the request and response, each prefixed with a four-byte BE size.
//! Output contains only shape and confirmation, never text, keys or account identifiers.
#[allow(dead_code)]
#[path = "../src/snap/wire.rs"]
mod wire;
#[allow(dead_code)]
#[path = "../src/snap/send_ack.rs"]
mod send_ack;

use std::io::{self, Read};

fn read_frame(input: &mut impl Read) -> Result<Vec<u8>, &'static str> {
    let mut size = [0; 4];
    input.read_exact(&mut size).map_err(|_| "missing exchange length")?;
    let size = u32::from_be_bytes(size) as usize;
    if size == 0 || size > 16 * 1024 * 1024 {
        return Err("invalid exchange length");
    }
    let mut bytes = vec![0; size];
    input.read_exact(&mut bytes).map_err(|_| "truncated exchange")?;
    Ok(bytes)
}

fn oneof_tag(input: &[u8]) -> Result<Option<u32>, &'static str> {
    let mut fields = wire::Fields::new(input);
    let tag = fields.next().transpose()?.map(|field| field.0);
    if fields.next().is_some() { return Err("ambiguous encryption mode"); }
    Ok(tag)
}

fn verify() -> Result<(), &'static str> {
    let mut input = io::stdin().lock();
    let mut room = [0; 36];
    input.read_exact(&mut room).map_err(|_| "missing selected conversation")?;
    let room = str::from_utf8(&room).map_err(|_| "invalid selected conversation")?;
    let request = read_frame(&mut input)?;
    let response = read_frame(&mut input)?;
    if input.read(&mut [0]).map_err(|_| "input error")? != 0 { return Err("trailing input"); }
    send_ack::verify_text_exchange(&request, &response, room)?;
    // Describe only the top-level encryption selectors. Do not traverse key material.
    let mut raw = request.as_slice();
    let (_, body) = wire::frame(&mut raw)?;
    let dest = wire::bytes(body, 3)?.ok_or("missing destination")?;
    let envelope = wire::bytes(body, 4)?.ok_or("missing envelope")?;
    let content_mode = oneof_tag(wire::bytes(envelope, 3)?.unwrap_or_default())?;
    let destination_mode = oneof_tag(wire::bytes(dest, 99)?.unwrap_or_default())?;
    println!("Selected conversation and client request matched; server accepted the CHAT.");
    println!("Envelope encryption arm {content_mode:?}; destination encryption arm {destination_mode:?}");
    Ok(())
}

fn main() {
    if let Err(error) = verify() {
        eprintln!("Exchange verification failed: {error}");
        std::process::exit(1);
    }
}
