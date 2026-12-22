//! A small dynamic compact-Thrift codec, for Meta's call signalling (`mw.rs`).
//!
//! Structs keep their fields in the order read, unknown ones included, so a message decodes
//! and encodes back to the same bytes. Compact protocol: field headers `(delta << 4) | type`
//! (or the type then a zigzag varint id when the delta is not 1..15), zigzag varints for the
//! integers, varint-sized binaries, `(size << 4) | elem` list headers (`0xF0 | elem` then a
//! varint past 14), maps as a varint size then `(key << 4) | value` (a single 0 when empty).

pub const T_TRUE: u8 = 1;
pub const T_FALSE: u8 = 2;
pub const T_BYTE: u8 = 3;
pub const T_I16: u8 = 4;
pub const T_I32: u8 = 5;
pub const T_I64: u8 = 6;
pub const T_DOUBLE: u8 = 7;
pub const T_BINARY: u8 = 8;
pub const T_LIST: u8 = 9;
pub const T_SET: u8 = 10;
pub const T_MAP: u8 = 11;
pub const T_STRUCT: u8 = 12;

/// How deep structs and collections may nest in what we read.
const MAX_DEPTH: usize = 64;

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Bool(bool),
    Byte(i8),
    I16(i16),
    I32(i32),
    I64(i64),
    Double(f64),
    Bin(Vec<u8>),
    /// A list (or a set, `set` true) of elements of the compact type `elem`.
    List { elem: u8, set: bool, items: Vec<Value> },
    Map { key: u8, value: u8, entries: Vec<(Value, Value)> },
    Struct(Struct),
}

impl Value {
    pub fn str(s: &str) -> Self {
        Value::Bin(s.as_bytes().to_vec())
    }

    pub fn list(elem: u8, items: Vec<Value>) -> Self {
        Value::List { elem, set: false, items }
    }

    pub fn set(elem: u8, items: Vec<Value>) -> Self {
        Value::List { elem, set: true, items }
    }

    pub fn empty_map() -> Self {
        Value::Map { key: 0, value: 0, entries: vec![] }
    }

    pub fn as_int(&self) -> Option<i64> {
        match *self {
            Value::Byte(v) => Some(v as i64),
            Value::I16(v) => Some(v as i64),
            Value::I32(v) => Some(v as i64),
            Value::I64(v) => Some(v),
            _ => None,
        }
    }

    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Value::Bin(b) => Some(b),
            _ => None,
        }
    }

    pub fn as_struct(&self) -> Option<&Struct> {
        match self {
            Value::Struct(s) => Some(s),
            _ => None,
        }
    }

    /// The compact type of the value in a field header (booleans carry their value there).
    fn field_type(&self) -> u8 {
        match self {
            Value::Bool(true) => T_TRUE,
            Value::Bool(false) => T_FALSE,
            v => v.elem_type(),
        }
    }

    fn elem_type(&self) -> u8 {
        match self {
            Value::Bool(_) => T_TRUE,
            Value::Byte(_) => T_BYTE,
            Value::I16(_) => T_I16,
            Value::I32(_) => T_I32,
            Value::I64(_) => T_I64,
            Value::Double(_) => T_DOUBLE,
            Value::Bin(_) => T_BINARY,
            Value::List { set: false, .. } => T_LIST,
            Value::List { set: true, .. } => T_SET,
            Value::Map { .. } => T_MAP,
            Value::Struct(_) => T_STRUCT,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Struct {
    pub fields: Vec<(i16, Value)>,
}

impl Struct {
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets field `id`, in place when present, else in id order.
    pub fn set(mut self, id: i16, v: Value) -> Self {
        self.put(id, v);
        self
    }

    pub fn put(&mut self, id: i16, v: Value) {
        if let Some(f) = self.fields.iter_mut().find(|f| f.0 == id) {
            f.1 = v;
            return;
        }
        let at = self.fields.iter().position(|f| f.0 > id).unwrap_or(self.fields.len());
        self.fields.insert(at, (id, v));
    }

    pub fn get(&self, id: i16) -> Option<&Value> {
        self.fields.iter().find(|f| f.0 == id).map(|f| &f.1)
    }

    pub fn has(&self, id: i16) -> bool {
        self.get(id).is_some()
    }

    pub fn int(&self, id: i16) -> i64 {
        self.get(id).and_then(Value::as_int).unwrap_or(0)
    }

    pub fn bytes(&self, id: i16) -> &[u8] {
        self.get(id).and_then(Value::as_bytes).unwrap_or(&[])
    }

    pub fn string(&self, id: i16) -> String {
        String::from_utf8_lossy(self.bytes(id)).into_owned()
    }

    pub fn bool(&self, id: i16) -> bool {
        matches!(self.get(id), Some(Value::Bool(true)))
    }

    pub fn sub(&self, id: i16) -> Option<&Struct> {
        self.get(id).and_then(Value::as_struct)
    }

    pub fn items(&self, id: i16) -> &[Value] {
        match self.get(id) {
            Some(Value::List { items, .. }) => items,
            _ => &[],
        }
    }

    pub fn entries(&self, id: i16) -> &[(Value, Value)] {
        match self.get(id) {
            Some(Value::Map { entries, .. }) => entries,
            _ => &[],
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.write(&mut out);
        out
    }

    pub fn write(&self, out: &mut Vec<u8>) {
        let mut last = 0i16;
        for (id, v) in &self.fields {
            let delta = *id as i32 - last as i32;
            let t = v.field_type();
            if (1..=15).contains(&delta) {
                out.push(((delta as u8) << 4) | t);
            } else {
                out.push(t);
                varint(zigzag(*id as i64), out);
            }
            last = *id;
            if !matches!(v, Value::Bool(_)) {
                write_value(v, out);
            }
        }
        out.push(0);
    }

    /// Decodes one struct and returns it with the bytes after it.
    pub fn decode(b: &[u8]) -> Result<(Struct, &[u8]), String> {
        let mut r = Reader { b, at: 0 };
        let s = r.read_struct(0)?;
        Ok((s, &b[r.at..]))
    }
}

fn varint(mut v: u64, out: &mut Vec<u8>) {
    while v >= 0x80 {
        out.push(v as u8 | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn zigzag(v: i64) -> u64 {
    ((v << 1) ^ (v >> 63)) as u64
}

fn write_value(v: &Value, out: &mut Vec<u8>) {
    match v {
        Value::Bool(b) => out.push(if *b { T_TRUE } else { T_FALSE }),
        Value::Byte(x) => out.push(*x as u8),
        Value::I16(x) => varint(zigzag(*x as i64), out),
        Value::I32(x) => varint(zigzag(*x as i64), out),
        Value::I64(x) => varint(zigzag(*x), out),
        Value::Double(x) => out.extend_from_slice(&x.to_le_bytes()),
        Value::Bin(b) => {
            varint(b.len() as u64, out);
            out.extend_from_slice(b);
        }
        Value::List { elem, items, .. } => {
            if items.len() < 15 {
                out.push(((items.len() as u8) << 4) | elem);
            } else {
                out.push(0xF0 | elem);
                varint(items.len() as u64, out);
            }
            for i in items {
                write_value(i, out);
            }
        }
        Value::Map { key, value, entries } => {
            if entries.is_empty() {
                out.push(0);
                return;
            }
            varint(entries.len() as u64, out);
            out.push((key << 4) | value);
            for (k, v) in entries {
                write_value(k, out);
                write_value(v, out);
            }
        }
        Value::Struct(s) => s.write(out),
    }
}

struct Reader<'a> {
    b: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn byte(&mut self) -> Result<u8, String> {
        let v = *self.b.get(self.at).ok_or("truncated")?;
        self.at += 1;
        Ok(v)
    }

    fn uvarint(&mut self) -> Result<u64, String> {
        let mut v = 0u64;
        for shift in (0..64).step_by(7) {
            let c = self.byte()?;
            v |= ((c & 0x7f) as u64) << shift;
            if c & 0x80 == 0 {
                return Ok(v);
            }
        }
        Err("varint too long".into())
    }

    fn zz(&mut self) -> Result<i64, String> {
        let v = self.uvarint()?;
        Ok((v >> 1) as i64 ^ -((v & 1) as i64))
    }

    /// A collection or binary size, which can't exceed the bytes left (one byte per element at least).
    fn size(&mut self) -> Result<usize, String> {
        let n = self.uvarint()?;
        if n > (self.b.len() - self.at) as u64 {
            return Err(format!("size {n} past the end"));
        }
        Ok(n as usize)
    }

    fn read_struct(&mut self, depth: usize) -> Result<Struct, String> {
        if depth > MAX_DEPTH {
            return Err("nested too deep".into());
        }
        let mut s = Struct::new();
        let mut last = 0i16;
        loop {
            let h = self.byte()?;
            if h == 0 {
                return Ok(s);
            }
            let t = h & 0x0f;
            let delta = h >> 4;
            let id = if delta == 0 { self.zz()? as i16 } else { last.wrapping_add(delta as i16) };
            last = id;
            let v = match t {
                T_TRUE => Value::Bool(true),
                T_FALSE => Value::Bool(false),
                _ => self.read_value(t, depth)?,
            };
            s.fields.push((id, v));
        }
    }

    fn read_value(&mut self, t: u8, depth: usize) -> Result<Value, String> {
        // Lists and maps nest too, not only structs.
        if depth > MAX_DEPTH {
            return Err("nested too deep".into());
        }
        Ok(match t {
            // A boolean element of a collection is one byte.
            T_TRUE | T_FALSE => Value::Bool(self.byte()? == T_TRUE),
            T_BYTE => Value::Byte(self.byte()? as i8),
            T_I16 => Value::I16(self.zz()? as i16),
            T_I32 => Value::I32(self.zz()? as i32),
            T_I64 => Value::I64(self.zz()?),
            T_DOUBLE => {
                let end = self.at + 8;
                let b = self.b.get(self.at..end).ok_or("truncated")?;
                self.at = end;
                Value::Double(f64::from_le_bytes(b.try_into().unwrap()))
            }
            T_BINARY => {
                let n = self.size()?;
                let v = self.b[self.at..self.at + n].to_vec();
                self.at += n;
                Value::Bin(v)
            }
            T_LIST | T_SET => {
                let h = self.byte()?;
                let elem = h & 0x0f;
                let n = if h >> 4 == 15 { self.size()? } else { (h >> 4) as usize };
                let mut items = Vec::with_capacity(n.min(1024));
                for _ in 0..n {
                    items.push(self.read_value(elem, depth + 1)?);
                }
                Value::List { elem, set: t == T_SET, items }
            }
            T_MAP => {
                let n = self.size()?;
                if n == 0 {
                    return Ok(Value::empty_map());
                }
                let kv = self.byte()?;
                let (key, value) = (kv >> 4, kv & 0x0f);
                let mut entries = Vec::with_capacity(n.min(1024));
                for _ in 0..n {
                    let k = self.read_value(key, depth + 1)?;
                    let v = self.read_value(value, depth + 1)?;
                    entries.push((k, v));
                }
                Value::Map { key, value, entries }
            }
            T_STRUCT => Value::Struct(self.read_struct(depth + 1)?),
            _ => return Err(format!("unknown compact type {t}")),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_of_every_type() {
        let inner = Struct::new().set(1, Value::str("x")).set(40, Value::I64(-5));
        let s = Struct::new()
            .set(1, Value::I32(-1))
            .set(2, Value::Bool(true))
            .set(3, Value::Bool(false))
            .set(4, Value::I16(300))
            .set(5, Value::I64(1 << 40))
            .set(6, Value::Bin(vec![0, 1, 2]))
            .set(7, Value::list(T_TRUE, vec![Value::Bool(true), Value::Bool(false)]))
            .set(8, Value::set(T_I32, vec![]))
            .set(9, Value::list(T_I32, (0..20).map(Value::I32).collect()))
            .set(10, Value::Map { key: T_BINARY, value: T_STRUCT, entries: vec![(Value::str("k"), Value::Struct(inner))] })
            .set(11, Value::empty_map())
            .set(12, Value::Struct(Struct::new()))
            .set(13, Value::Double(1.5))
            .set(14, Value::Byte(-3));
        let b = s.encode();
        let (got, rest) = Struct::decode(&b).unwrap();
        assert!(rest.is_empty());
        assert_eq!(got, s);
        assert_eq!(got.encode(), b);
        assert_eq!(got.int(4), 300);
        assert!(got.bool(2) && !got.bool(3));
        assert_eq!(got.items(9).len(), 20);
        assert_eq!(got.entries(10)[0].1.as_struct().unwrap().int(40), -5);
    }

    #[test]
    fn known_bytes() {
        // {9: {2: 0}}: a ring response's body.
        let b = Struct::new().set(9, Value::Struct(Struct::new().set(2, Value::I32(0)))).encode();
        assert_eq!(b, [0x9c, 0x25, 0x00, 0x00, 0x00]);
        // A field id jump past 15 takes the long header; a negative i32 is zigzagged.
        let b = Struct::new().set(1, Value::I32(-1)).set(20, Value::str("a")).encode();
        assert_eq!(b, [0x15, 0x01, 0x08, 0x28, 0x01, b'a', 0x00]);
    }

    #[test]
    fn truncated_and_absurd_input_is_refused() {
        let b = Struct::new().set(1, Value::str(&"a".repeat(100))).set(2, Value::list(T_I64, vec![Value::I64(1), Value::I64(2)])).encode();
        for i in 0..b.len() {
            assert!(Struct::decode(&b[..i]).is_err(), "truncated at {i} decoded");
        }
        assert!(Struct::decode(&[0x19, 0xf5, 0xff, 0xff, 0xff, 0xff, 0x0f]).is_err());
        assert!(Struct::decode(&[0x1b, 0xff, 0xff, 0xff, 0xff, 0x0f]).is_err());
    }
}
