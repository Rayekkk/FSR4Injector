// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
// Copyright (c) 2026 Rayek

//! What Python 1.x did with the values the panel sent and the files it read, where an answer or a file shows the
//! result: `str()`, truthiness, `str.split()`/`strip()`, dict keys, `int(text, 16)`, text-mode lines.

use dk::Error;
use dk::json::{float_repr, py_repr};
use serde_json::Value;

/// `str(value)` of a JSON value as Python holds it.
pub fn str_of(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        other => repr(other),
    }
}

/// `repr(value)`.
fn repr(value: &Value) -> String {
    match value {
        Value::Null => "None".into(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        Value::Number(n) => match n.as_f64() {
            Some(f) if n.is_f64() => float_repr(f),
            _ => n.to_string(),
        },
        Value::String(s) => py_repr(s),
        Value::Array(items) => {
            let items: Vec<String> = items.iter().map(repr).collect();
            format!("[{}]", items.join(", "))
        }
        Value::Object(map) => {
            let items: Vec<String> = map
                .iter()
                .map(|(k, v)| format!("{}: {}", py_repr(k), repr(v)))
                .collect();
            format!("{{{}}}", items.join(", "))
        }
    }
}

/// `bool(value)`.
pub fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// Python's type name of a JSON value.
fn type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(n) if n.is_f64() => "float",
        Value::Number(_) => "int",
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}

/// `(value or "")` before a string method: the text, "" for a false value, `AttributeError` for anything else.
pub fn text(value: &Value, method: &str) -> Result<String, Error> {
    match value {
        Value::String(s) => Ok(s.clone()),
        v if !truthy(v) => Ok(String::new()),
        v => Err(Error::new(
            "AttributeError",
            format!("'{}' object has no attribute '{method}'", type_name(v)),
        )),
    }
}

/// `str.isspace()` of one character: Unicode's whitespace and the four ASCII separators 0x1C-0x1F.
pub fn space(c: char) -> bool {
    c.is_whitespace() || ('\x1c'..='\x1f').contains(&c)
}

/// `str.split()`.
pub fn split(text: &str) -> Vec<&str> {
    text.split(space).filter(|w| !w.is_empty()).collect()
}

/// `str.strip()`.
pub fn strip(text: &str) -> &str {
    text.trim_matches(space)
}

/// A dict key: `Some(n)` for a value equal to the integer `n` (an int, a bool, a whole float), `None` for one that
/// matches no app id, `TypeError` for a list or dict.
pub fn key(value: &Value) -> Result<Option<String>, Error> {
    Ok(match value {
        Value::Bool(b) => Some(u8::from(*b).to_string()),
        Value::Number(n) if !n.is_f64() => Some(n.to_string()),
        Value::Number(n) => n
            .as_f64()
            .filter(|f| f.fract() == 0.0 && f.abs() < 1e18)
            .map(|f| (f as i64).to_string()),
        Value::Array(_) | Value::Object(_) => {
            return Err(Error::new(
                "TypeError",
                format!("unhashable type: '{}'", type_name(value)),
            ));
        }
        _ => None,
    })
}

/// `int(text, 16)`: surrounding whitespace, a sign, `0x`, single underscores between digits. A number too large for
/// i128 saturates (it then equals no id).
pub fn hex_int(text: &str) -> Option<i128> {
    let text = strip(text);
    let (negative, text) = match text.as_bytes().first() {
        Some(b'-') => (true, &text[1..]),
        Some(b'+') => (false, &text[1..]),
        _ => (false, text),
    };
    let mut digits = text;
    if let Some(rest) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        digits = rest.strip_prefix('_').unwrap_or(rest);
    }
    if digits.is_empty()
        || digits.starts_with('_')
        || digits.ends_with('_')
        || digits.contains("__")
    {
        return None;
    }
    let mut value: i128 = 0;
    for c in digits.chars().filter(|c| *c != '_') {
        let d = c.to_digit(16)?;
        value = value.saturating_mul(16).saturating_add(i128::from(d));
    }
    Some(if negative { -value } else { value })
}

/// The lines of a text file read in Python's text mode (universal newlines, undecodable bytes as paths.rs keeps them), each
/// without its line end.
pub fn lines(data: &[u8]) -> Vec<String> {
    let text = crate::paths::decode(data)
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let mut lines: Vec<String> = text.split('\n').map(str::to_owned).collect();
    if lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn values_read_as_in_python() {
        assert_eq!(str_of(&json!(null)), "None");
        assert_eq!(str_of(&json!([1, "a", 2.5, true])), "[1, 'a', 2.5, True]");
        assert_eq!(str_of(&json!({"a": 1.0})), "{'a': 1.0}");
        assert!(!truthy(&json!(0.0)) && truthy(&json!([0])) && !truthy(&json!({})));
        assert_eq!(text(&json!(0), "split").unwrap(), "");
        assert_eq!(
            text(&json!(5), "split").unwrap_err().name(),
            "AttributeError"
        );
        assert_eq!(split(" a\x1cb\u{a0}c  "), ["a", "b", "c"]);
        assert_eq!(strip("\x1f a \n"), "a");
        assert_eq!(key(&json!(true)).unwrap(), Some("1".into()));
        assert_eq!(key(&json!(70.0)).unwrap(), Some("70".into()));
        assert_eq!(key(&json!(70.5)).unwrap(), None);
        assert_eq!(key(&json!("70")).unwrap(), None);
        assert_eq!(key(&json!([70])).unwrap_err().name(), "TypeError");
        assert_eq!(hex_int("0x1002\n"), Some(0x1002));
        assert_eq!(hex_int(" 1_0_02 "), Some(0x1002));
        assert_eq!(hex_int("-0X_1"), Some(-1));
        for bad in ["", "0x", "1__0", "_1", "1_", "g", "0x 1"] {
            assert_eq!(hex_int(bad), None, "{bad}");
        }
        assert_eq!(lines(b"a\r\nb\rc\n\xff"), ["a", "b", "c", "\u{f7ff}"]);
    }
}
