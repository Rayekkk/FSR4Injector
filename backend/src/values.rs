// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
// Copyright (c) 2026 Rayek

//! How FSR4Injector reads the values the panel sends and the files it reads: what counts as set, dict keys, text,
//! splitting words, hex numbers and text lines.

use dk::Error;
use serde_json::Value;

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

/// A dict key: `Some(n)` for a value equal to the integer `n` (an int, a bool, a whole float), `None` for one that
/// equals no integer key, `TypeError` for a list or dict.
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

/// `str.split()`.
pub fn split(text: &str) -> Vec<&str> {
    text.split(space).filter(|w| !w.is_empty()).collect()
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

/// Whether a value counts as set: false for null, false, 0, "", an empty list or object.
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

/// The text the plugin shows for a JSON value: a string as it is, anything else as `None`, `True` or `[...]`.
pub fn str_of(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        other => repr(other),
    }
}

fn repr(value: &Value) -> String {
    match value {
        Value::Null => "None".into(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        Value::Number(n) if n.is_f64() => float_text(n.as_f64().unwrap_or_default()),
        Value::Number(n) => n.to_string(),
        Value::String(s) => quoted(s),
        Value::Array(items) => format!(
            "[{}]",
            items.iter().map(repr).collect::<Vec<_>>().join(", ")
        ),
        Value::Object(map) => format!(
            "{{{}}}",
            map.iter()
                .map(|(k, v)| format!("{}: {}", quoted(k), repr(v)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// A string inside a list or object: single quotes, or double ones for a string that holds a single quote only.
pub fn quoted(text: &str) -> String {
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
                out.push_str(&format!("\\x{:02x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

/// A float as the plugin writes it: the shortest digits that read back the same.
pub fn float_text(f: f64) -> String {
    if f.is_nan() {
        return "NaN".into();
    }
    if f.is_infinite() {
        return if f > 0.0 { "Infinity" } else { "-Infinity" }.into();
    }
    let sci = format!("{f:e}");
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

/// Whitespace: Unicode whitespace and the four ASCII information separators.
pub fn space(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\x1c'..='\x1f')
}

/// Trims whitespace from both ends.
pub fn strip(text: &str) -> &str {
    text.trim_matches(space)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::{collection::vec, prelude::*};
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
        assert_eq!(
            key(&json!({})).unwrap_err().message(),
            "unhashable type: 'dict'"
        );
        assert_eq!(type_name(&json!(1.0)), "float");
        assert_eq!(type_name(&json!(null)), "NoneType");
        assert_eq!(hex_int("0x1002\n"), Some(0x1002));
        assert_eq!(hex_int(" 1_0_02 "), Some(0x1002));
        assert_eq!(hex_int("-0X_1"), Some(-1));
        for bad in ["", "0x", "1__0", "_1", "1_", "g", "0x 1"] {
            assert_eq!(hex_int(bad), None, "{bad}");
        }
        assert_eq!(lines(b"a\r\nb\rc\n\xff"), ["a", "b", "c", "\u{f7ff}"]);
    }

    proptest! {
        #[test]
        fn hex_numbers_read_back(n in any::<i64>(), prefix in "(0[xX]_?)?", space in "[ \t\n]{0,2}") {
            let sign = if n < 0 { "-" } else { "" };
            let digits = format!("{:x}", n.unsigned_abs());
            prop_assert_eq!(hex_int(&format!("{space}{sign}{prefix}{digits}{space}")), Some(n.into()));
        }

        #[test]
        fn hex_int_never_panics(any in any::<String>(), like in "[-+ ]{0,2}[0-9a-fA-FxX_é]{0,48}") {
            let _ = (hex_int(&any), hex_int(&like));
        }

        #[test]
        fn lines_read_back_whatever_ends_them(
            want in vec(vec(any::<u8>().prop_filter("a line end", |b| !b"\r\n".contains(b)), 0..12), 0..8),
            end in prop::sample::select(vec!["\n", "\r\n", "\r"]),
        ) {
            let data: Vec<u8> = want.iter().flat_map(|l| [l, end.as_bytes()].concat()).collect();
            let want: Vec<String> = want.iter().map(|l| crate::paths::decode(l)).collect();
            prop_assert_eq!(lines(&data), want);
        }
    }
}
