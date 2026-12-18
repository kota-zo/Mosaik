//! "pblite", the JSON form of protobuf messages that Google Messages for web speaks on some of
//! its calls: a message is an array whose element `n - 1` is field `n` (null when unset), a
//! nested message is a nested array, bytes are base64 (standard alphabet), and fields beyond
//! the array's length may come in a trailing object keyed by their number.

use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use serde_json::{Map, Value, json};

/// A message being written: its fields by number.
#[derive(Default)]
pub struct W(Vec<(usize, Value)>);

impl W {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn str(mut self, n: usize, v: &str) -> Self {
        self.0.push((n, json!(v)));
        self
    }
    pub fn int(mut self, n: usize, v: i64) -> Self {
        self.0.push((n, json!(v)));
        self
    }
    pub fn bytes(mut self, n: usize, v: &[u8]) -> Self {
        self.0.push((n, json!(B64.encode(v))));
        self
    }
    pub fn msg(mut self, n: usize, v: W) -> Self {
        self.0.push((n, v.done()));
        self
    }
    pub fn raw(mut self, n: usize, v: Value) -> Self {
        self.0.push((n, v));
        self
    }
    /// The array, as long as its highest field.
    pub fn done(self) -> Value {
        let len = self.0.iter().map(|(n, _)| *n).max().unwrap_or(0);
        let mut a = vec![Value::Null; len];
        for (n, v) in self.0 {
            a[n - 1] = v;
        }
        Value::Array(a)
    }
}

/// Field `n` of a message, when set.
pub fn f(v: &Value, n: usize) -> Option<&Value> {
    let a = v.as_array()?;
    // Messages are arrays, never objects: an object is the trailing map of sparse fields.
    if let Some(x) = a.get(n - 1).filter(|x| !x.is_null() && !x.is_object()) {
        return Some(x);
    }
    match a.last() {
        Some(Value::Object(o)) => o.get(&n.to_string()).filter(|x| !x.is_null()),
        _ => None,
    }
}

pub fn int(v: &Value, n: usize) -> i64 {
    match f(v, n) {
        Some(Value::Number(x)) => x.as_i64().unwrap_or(0),
        Some(Value::String(s)) => s.parse().unwrap_or(0),
        Some(Value::Bool(b)) => *b as i64,
        _ => 0,
    }
}

pub fn string(v: &Value, n: usize) -> String {
    f(v, n).and_then(Value::as_str).unwrap_or_default().to_string()
}

pub fn bytes(v: &Value, n: usize) -> Vec<u8> {
    f(v, n).and_then(Value::as_str).and_then(|s| B64.decode(s).ok()).unwrap_or_default()
}

/// An empty message ([]).
pub fn empty() -> Value {
    Value::Array(vec![])
}

#[allow(dead_code)]
pub fn object(m: Map<String, Value>) -> Value {
    Value::Object(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_and_reads_fields_by_number() {
        let v = W::new().str(1, "id").int(3, 7).bytes(6, b"tok").msg(7, W::new().int(3, 2026).int(9, 6)).done();
        assert_eq!(v, json!(["id", null, 7, null, null, "dG9r", [null, null, 2026, null, null, null, null, null, 6]]));
        assert_eq!(string(&v, 1), "id");
        assert_eq!(int(&v, 3), 7);
        assert_eq!(bytes(&v, 6), b"tok");
        assert_eq!(int(f(&v, 7).unwrap(), 9), 6);
        assert!(f(&v, 2).is_none() && f(&v, 40).is_none());
        // Numbers as strings, and a sparse field in a trailing object.
        let v = json!(["x", "12", { "23": [null, 5] }]);
        assert_eq!(int(&v, 2), 12);
        assert_eq!(int(f(&v, 23).unwrap(), 2), 5);
    }
}
