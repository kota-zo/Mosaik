//! Reads an engine method's arguments from the JSON object the apps send (by their Rust names).

use serde_json::Value;

fn get<'a>(args: &'a Value, key: &str) -> Result<&'a Value, String> {
    args.get(key).ok_or_else(|| format!("missing argument: {key}"))
}

pub fn str_arg(args: &Value, key: &str) -> Result<String, String> {
    Ok(match get(args, key)? {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        // An object or array for a "…_json" argument: sent as its JSON text.
        v => v.to_string(),
    })
}

pub fn bool_arg(args: &Value, key: &str) -> Result<bool, String> {
    get(args, key)?.as_bool().ok_or_else(|| format!("{key}: expected a boolean"))
}

pub fn i64_arg(args: &Value, key: &str) -> Result<i64, String> {
    let v = get(args, key)?;
    v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)).ok_or_else(|| format!("{key}: expected a number"))
}

pub fn u32_arg(args: &Value, key: &str) -> Result<u32, String> {
    u32::try_from(i64_arg(args, key)?).map_err(|_| format!("{key}: out of range"))
}

pub fn u64_arg(args: &Value, key: &str) -> Result<u64, String> {
    u64::try_from(i64_arg(args, key)?).map_err(|_| format!("{key}: out of range"))
}

pub fn f64_arg(args: &Value, key: &str) -> Result<f64, String> {
    get(args, key)?.as_f64().ok_or_else(|| format!("{key}: expected a number"))
}
