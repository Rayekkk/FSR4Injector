// SPDX-License-Identifier: BSD-3-Clause
// Shared from DeckyKit (shared/rust/dk): change it there, then `kit sync`.

//! JSON as the Python plugins read and write it, so a file stays the same when a plugin moves to Rust and back.
//!
//! - [`parse`] is `dk_fs.parse_json`: UTF-8 (a BOM allowed), no duplicate keys, no NaN/Infinity, at most
//!   [`MAX_DEPTH`] levels; every refusal is a `Damaged` error. Keys keep their order.
//! - [`dumps`] is `json.dumps(value, ensure_ascii=False, indent=...)`: the same bytes, floats as Python's `repr`
//!   (`1e-05`, `1e+16`, `2.0`), `\u00XX` only for control characters.
//!
//! Deliberately not here (each a `shortcut:`, see the code): integers beyond 64 bits and lone surrogates (`"\ud800"`),
//! which Python reads and serde_json does not; parser messages, which say the same in other words
//! (`Expecting value: line 1 column 1 (char 0)` in Python).

use std::cell::RefCell;
use std::fmt::Write as _;

use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Number, Value};

use crate::Error;

/// Nesting deeper than this is refused (`dk_fs.MAX_JSON_DEPTH`).
pub const MAX_DEPTH: usize = 64;
/// The class of an error for content that cannot be used (`dk_fs.Damaged`, a `ValueError`).
pub const DAMAGED: &str = "Damaged";

/// A `Damaged` error.
pub fn damaged(message: impl Into<String>) -> Error {
    Error::new(DAMAGED, message)
}

/// Refuses content that parses: its error text says why (`validate=` of dk_fs).
pub type Validate<'a> = &'a dyn Fn(&Value) -> Result<(), String>;

/// Strict JSON from bytes, then `validate`, whose error also means `Damaged`.
pub fn parse(data: &[u8], validate: Option<Validate>) -> Result<Value, Error> {
    let data = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data);
    let text = std::str::from_utf8(data).map_err(|e| damaged(utf8_message(data, &e)))?;
    let duplicate = RefCell::new(None);
    let mut reader = serde_json::Deserializer::from_str(text);
    // shortcut: an integer beyond 64 bits becomes a float, Python keeps it whole; exact once a store needs such numbers
    let value = Strict(&duplicate)
        .deserialize(&mut reader)
        .and_then(|value| reader.end().map(|()| value));
    let value = match value {
        Ok(value) => value,
        // shortcut: a lone surrogate (`"\ud800"`) is refused here and read by Python; no plugin writes one
        Err(e) => return Err(damaged(duplicate.take().unwrap_or_else(|| e.to_string()))),
    };
    check_depth(&value)?;
    if let Some(validate) = validate {
        validate(&value).map_err(damaged)?;
    }
    Ok(value)
}

/// A `validate` for stores whose root must be a JSON object (`dk_fs.require_object`).
pub fn require_object(value: &Value) -> Result<(), String> {
    match value.is_object() {
        true => Ok(()),
        false => Err("the root is not a JSON object".into()),
    }
}

/// `Damaged` when `value` nests deeper than [`MAX_DEPTH`] levels (`dk_fs._check_depth`).
pub fn check_depth(value: &Value) -> Result<(), Error> {
    let mut stack = vec![(value, 1)];
    while let Some((item, depth)) = stack.pop() {
        let children: Box<dyn Iterator<Item = &Value>> = match item {
            Value::Object(map) => Box::new(map.values()),
            Value::Array(list) => Box::new(list.iter()),
            _ => continue,
        };
        for child in children.filter(|c| c.is_object() || c.is_array()) {
            if depth >= MAX_DEPTH {
                return Err(damaged(format!("nested deeper than {MAX_DEPTH} levels")));
            }
            stack.push((child, depth + 1));
        }
    }
    Ok(())
}

/// `str(e)` of the `UnicodeDecodeError` Python's `data.decode()` raises where `e` stops (also for TOML and text).
pub fn utf8_message(data: &[u8], e: &std::str::Utf8Error) -> String {
    let at = e.valid_up_to();
    let byte = data[at];
    let reason = match e.error_len() {
        None => "unexpected end of data",
        Some(_) if (0xc2..=0xf4).contains(&byte) => "invalid continuation byte",
        Some(_) => "invalid start byte",
    };
    format!("'utf-8' codec can't decode byte 0x{byte:02x} in position {at}: {reason}")
}

/// Builds a `Value` that refuses a key seen twice in one object.
struct Strict<'a>(&'a RefCell<Option<String>>);

impl<'de> DeserializeSeed<'de> for Strict<'_> {
    type Value = Value;
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<Value, D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Strict<'_> {
    type Value = Value;

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("JSON")
    }
    fn visit_bool<E>(self, v: bool) -> Result<Value, E> {
        Ok(Value::Bool(v))
    }
    fn visit_i64<E>(self, v: i64) -> Result<Value, E> {
        Ok(Value::Number(v.into()))
    }
    fn visit_u64<E>(self, v: u64) -> Result<Value, E> {
        Ok(Value::Number(v.into()))
    }
    fn visit_f64<E: de::Error>(self, v: f64) -> Result<Value, E> {
        Number::from_f64(v)
            .map(Value::Number)
            .ok_or_else(|| E::custom("not a finite number"))
    }
    fn visit_str<E>(self, v: &str) -> Result<Value, E> {
        Ok(Value::String(v.to_owned()))
    }
    fn visit_string<E>(self, v: String) -> Result<Value, E> {
        Ok(Value::String(v))
    }
    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let mut list = vec![];
        while let Some(item) = seq.next_element_seed(Strict(self.0))? {
            list.push(item);
        }
        Ok(Value::Array(list))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let mut object = Map::new();
        while let Some(key) = map.next_key::<String>()? {
            if object.contains_key(&key) {
                let message = format!("duplicate key {}", py_repr(&key));
                *self.0.borrow_mut() = Some(message.clone());
                return Err(de::Error::custom(message));
            }
            let value = map.next_value_seed(Strict(self.0))?;
            object.insert(key, value);
        }
        Ok(Value::Object(object))
    }
}

/// Python's `repr()` of a str.
pub fn py_repr(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::from(quote);
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                write!(out, "\\x{:02x}", c as u32).expect("a String")
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

/// `json.dumps(value, ensure_ascii=False, indent=indent)`: with `None` on one line (`", "`, `": "`).
pub fn dumps(value: &Value, indent: Option<usize>) -> String {
    let mut out = String::new();
    write_value(&mut out, value, indent, 0);
    out
}

fn write_value(out: &mut String, value: &Value, indent: Option<usize>, level: usize) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => match n.as_f64().filter(|_| n.is_f64()) {
            Some(f) => out.push_str(&float_repr(f)),
            None => out.push_str(&n.to_string()),
        },
        Value::String(s) => write_str(out, s),
        Value::Array(list) if list.is_empty() => out.push_str("[]"),
        Value::Object(map) if map.is_empty() => out.push_str("{}"),
        Value::Array(list) => {
            out.push('[');
            for (i, item) in list.iter().enumerate() {
                separate(out, i, indent, level + 1);
                write_value(out, item, indent, level + 1);
            }
            close(out, indent, level);
            out.push(']');
        }
        Value::Object(map) => {
            out.push('{');
            for (i, (key, item)) in map.iter().enumerate() {
                separate(out, i, indent, level + 1);
                write_str(out, key);
                out.push_str(": ");
                write_value(out, item, indent, level + 1);
            }
            close(out, indent, level);
            out.push('}');
        }
    }
}

fn separate(out: &mut String, i: usize, indent: Option<usize>, level: usize) {
    match indent {
        Some(n) => {
            out.push_str(if i == 0 { "\n" } else { ",\n" });
            out.push_str(&" ".repeat(n * level));
        }
        None if i > 0 => out.push_str(", "),
        None => {}
    }
}

fn close(out: &mut String, indent: Option<usize>, level: usize) {
    if let Some(n) = indent {
        out.push('\n');
        out.push_str(&" ".repeat(n * level));
    }
}

fn write_str(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => write!(out, "\\u{:04x}", c as u32).expect("a String"),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Python's `repr(float)`: the shortest digits that read back the same; fixed notation from 1e-4 to below 1e16.
pub fn float_repr(f: f64) -> String {
    if f.is_nan() {
        return "NaN".into();
    }
    if f.is_infinite() {
        return if f > 0.0 { "Infinity" } else { "-Infinity" }.into();
    }
    let sci = format!("{f:e}"); // shortest round-trip digits: "-1.2345e-7"
    let (mantissa, exp) = sci.split_once('e').expect("{:e} has an exponent");
    let exp: i32 = exp.parse().expect("an integer exponent");
    let (sign, mantissa) = match mantissa.strip_prefix('-') {
        Some(m) => ("-", m),
        None => ("", mantissa),
    };
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    if !(-4..16).contains(&exp) {
        let (first, rest) = digits.split_at(1);
        let dot = if rest.is_empty() {
            String::new()
        } else {
            format!(".{rest}")
        };
        let esign = if exp < 0 { '-' } else { '+' };
        return format!("{sign}{first}{dot}e{esign}{:02}", exp.abs());
    }
    if exp < 0 {
        return format!("{sign}0.{}{digits}", "0".repeat((-exp - 1) as usize));
    }
    let point = exp as usize + 1;
    if digits.len() <= point {
        return format!("{sign}{digits}{}.0", "0".repeat(point - digits.len()));
    }
    format!("{sign}{}.{}", &digits[..point], &digits[point..])
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The right side is Python 3.14's `repr(float)`.
    #[test]
    fn floats_read_like_pythons_repr() {
        for (f, text) in [
            (1.0, "1.0"),
            (0.1, "0.1"),
            (-0.0, "-0.0"),
            (1e-5, "1e-05"),
            (0.0001, "0.0001"),
            (1e16, "1e+16"),
            (1e15, "1000000000000000.0"),
            (123456789.125, "123456789.125"),
            (1.5e300, "1.5e+300"),
            (-2.5e-7, "-2.5e-07"),
            (1.2345678901234568e17, "1.2345678901234568e+17"),
            (5e-324, "5e-324"),
            (0.30000000000000004, "0.30000000000000004"),
            (1734120000.1234567, "1734120000.1234567"),
        ] {
            assert_eq!(float_repr(f), text, "{f}");
        }
    }

    /// The right side is `json.dumps(json.loads(left), ensure_ascii=False, indent=...)`.
    #[test]
    fn dumps_writes_pythons_bytes() {
        let value = parse(br#"{"b": [1, 2.0, {}], "a": {"x": []}, "s": "z\u017c\"\\\n\u0001\u007f", "n": null, "t": true}"#, None).unwrap();
        assert_eq!(
            dumps(&value, Some(1)),
            "{\n \"b\": [\n  1,\n  2.0,\n  {}\n ],\n \"a\": {\n  \"x\": []\n },\n \"s\": \"zż\\\"\\\\\\n\\u0001\u{7f}\",\n \"n\": null,\n \"t\": true\n}"
        );
        assert_eq!(dumps(&json!({"a": [1, 2]}), None), "{\"a\": [1, 2]}");
        assert_eq!(
            dumps(&json!({"a": [1, {"b": 1}]}), Some(4)),
            "{\n    \"a\": [\n        1,\n        {\n            \"b\": 1\n        }\n    ]\n}"
        );
        assert_eq!(dumps(&json!(-5), None), "-5");
    }

    #[test]
    fn json_is_read_strictly() {
        for (data, message) in [
            (&b"{\"a\": 1, \"a\": 2}"[..], "duplicate key 'a'"),
            (b"{\"it's\": 1, \"it's\": 2}", "duplicate key \"it's\""),
            (b"[NaN]", ""),
            (b"[Infinity]", ""),
            (
                b"\xff",
                "'utf-8' codec can't decode byte 0xff in position 0: invalid start byte",
            ),
            (
                b"{\"a\": \"\xc3(\"}",
                "'utf-8' codec can't decode byte 0xc3 in position 7: invalid continuation byte",
            ),
            (b"[1] 2", ""),
            (b"", ""),
        ] {
            let e = parse(data, None).unwrap_err();
            assert_eq!(e.name(), DAMAGED);
            if !message.is_empty() {
                assert_eq!(e.message(), message);
            }
        }
        assert_eq!(
            parse(b"\xef\xbb\xbf{\"a\": 1}", None).unwrap(),
            json!({"a": 1})
        );
        let deep = format!("{}{}", "[".repeat(64), "]".repeat(64));
        assert!(parse(deep.as_bytes(), None).is_ok());
        let deeper = format!("{}{}", "[".repeat(65), "]".repeat(65));
        assert_eq!(
            parse(deeper.as_bytes(), None).unwrap_err().message(),
            "nested deeper than 64 levels"
        );
        let order = parse(b"{\"z\": 1, \"a\": 2}", None).unwrap();
        assert_eq!(
            order.as_object().unwrap().keys().collect::<Vec<_>>(),
            ["z", "a"]
        );
    }

    #[test]
    fn validate_refuses_content_that_parses() {
        let e = parse(b"[]", Some(&require_object)).unwrap_err();
        assert_eq!(
            (e.name(), e.message()),
            (DAMAGED, "the root is not a JSON object")
        );
    }
}
