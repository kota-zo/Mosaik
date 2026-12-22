//! A minimal protobuf wire reader/writer, enough for the hand-written Messenger message layers
//! (`e2ee_proto.rs`) and the Messenger ClientPayload. No codegen: each message encodes and
//! decodes its own fields, unknown fields are skipped.

/// Protobuf wire writer.
#[derive(Default)]
pub struct W(pub Vec<u8>);

impl W {
    pub fn new() -> Self {
        W(Vec::new())
    }
    pub fn varint(&mut self, mut v: u64) {
        while v >= 0x80 {
            self.0.push((v as u8) | 0x80);
            v >>= 7;
        }
        self.0.push(v as u8);
    }
    fn tag(&mut self, field: u32, wire: u8) {
        self.varint(((field as u64) << 3) | wire as u64);
    }
    pub fn uint(&mut self, field: u32, v: u64) {
        self.tag(field, 0);
        self.varint(v);
    }
    pub fn int(&mut self, field: u32, v: i64) {
        self.uint(field, v as u64);
    }
    pub fn boolean(&mut self, field: u32, v: bool) {
        self.uint(field, v as u64);
    }
    pub fn bytes(&mut self, field: u32, v: &[u8]) {
        self.tag(field, 2);
        self.varint(v.len() as u64);
        self.0.extend_from_slice(v);
    }
    pub fn string(&mut self, field: u32, v: &str) {
        self.bytes(field, v.as_bytes());
    }
    pub fn opt_str(&mut self, field: u32, v: &Option<String>) {
        if let Some(v) = v {
            self.string(field, v);
        }
    }
    /// A nested message, written by `f`.
    pub fn msg(&mut self, field: u32, f: impl FnOnce(&mut W)) {
        let mut inner = W::new();
        f(&mut inner);
        self.bytes(field, &inner.0);
    }
    pub fn finish(self) -> Vec<u8> {
        self.0
    }
}

/// One decoded field value.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum V<'a> {
    Varint(u64),
    Fixed64(u64),
    Bytes(&'a [u8]),
    Fixed32(u32),
}

impl<'a> V<'a> {
    pub fn u64(self) -> u64 {
        match self {
            V::Varint(v) | V::Fixed64(v) => v,
            V::Fixed32(v) => v as u64,
            V::Bytes(_) => 0,
        }
    }
    pub fn bytes(self) -> &'a [u8] {
        match self {
            V::Bytes(b) => b,
            _ => &[],
        }
    }
    pub fn string(self) -> String {
        String::from_utf8_lossy(self.bytes()).into_owned()
    }
    pub fn f64(self) -> f64 {
        match self {
            V::Fixed64(v) => f64::from_bits(v),
            _ => 0.0,
        }
    }
}

#[derive(Debug, thiserror::Error, PartialEq)]
#[error("malformed protobuf: {0}")]
pub struct PbError(pub &'static str);

/// Iterates over the fields of one message.
pub struct R<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> R<'a> {
    pub fn new(buf: &'a [u8]) -> Self {
        R { buf, pos: 0 }
    }
    fn varint(&mut self) -> Result<u64, PbError> {
        let mut v = 0u64;
        for shift in (0..64).step_by(7) {
            let b = *self.buf.get(self.pos).ok_or(PbError("truncated varint"))?;
            self.pos += 1;
            v |= ((b & 0x7f) as u64) << shift;
            if b < 0x80 {
                return Ok(v);
            }
        }
        Err(PbError("varint too long"))
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8], PbError> {
        let end = self.pos.checked_add(n).filter(|e| *e <= self.buf.len()).ok_or(PbError("truncated field"))?;
        let s = &self.buf[self.pos..end];
        self.pos = end;
        Ok(s)
    }
    /// The next `(field number, value)`, or `None` at the end.
    pub fn next_field(&mut self) -> Result<Option<(u32, V<'a>)>, PbError> {
        if self.pos >= self.buf.len() {
            return Ok(None);
        }
        let key = self.varint()?;
        let field = (key >> 3) as u32;
        let v = match key & 7 {
            0 => V::Varint(self.varint()?),
            1 => V::Fixed64(u64::from_le_bytes(self.take(8)?.try_into().unwrap())),
            2 => {
                let n = usize::try_from(self.varint()?).map_err(|_| PbError("truncated field"))?;
                V::Bytes(self.take(n)?)
            }
            5 => V::Fixed32(u32::from_le_bytes(self.take(4)?.try_into().unwrap())),
            _ => return Err(PbError("unsupported wire type")),
        };
        if field == 0 {
            return Err(PbError("field 0"));
        }
        Ok(Some((field, v)))
    }
}

/// Calls `f` for every field of `buf`.
pub fn each<'a>(buf: &'a [u8], mut f: impl FnMut(u32, V<'a>) -> Result<(), PbError>) -> Result<(), PbError> {
    let mut r = R::new(buf);
    while let Some((n, v)) = r.next_field()? {
        f(n, v)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_scalars_and_nested() {
        let mut w = W::new();
        w.uint(1, 300);
        w.string(2, "héllo");
        w.msg(3, |m| m.boolean(1, true));
        w.uint(31, 772021112871879);
        let buf = w.finish();
        // field 1 varint 300 = 08 ac 02
        assert_eq!(&buf[..3], &[0x08, 0xac, 0x02]);
        let mut seen = vec![];
        each(&buf, |n, v| {
            seen.push(n);
            match n {
                1 => assert_eq!(v.u64(), 300),
                2 => assert_eq!(v.string(), "héllo"),
                3 => each(v.bytes(), |n2, v2| {
                    assert_eq!((n2, v2.u64()), (1, 1));
                    Ok(())
                })?,
                31 => assert_eq!(v.u64(), 772021112871879),
                _ => unreachable!(),
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(seen, vec![1, 2, 3, 31]);
    }

    #[test]
    fn truncated_input_is_an_error() {
        assert!(each(&[0x0a, 0x05, 1, 2], |_, _| Ok(())).is_err());
        assert!(each(&[0x08, 0xff], |_, _| Ok(())).is_err());
    }
}
