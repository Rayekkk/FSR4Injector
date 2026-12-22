// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
// Copyright (c) 2026 Rayek

//! What FSR4 was last confirmed working with, so an update to SteamOS or Proton is noticed before the user wonders
//! (fsr4_env.py). A fingerprint comes from the status of a session where FSR4 ran: the SteamOS build, the Proton the
//! game was launched with (the shim records Steam's STEAM_COMPAT_TOOL_PATHS) and its version file, the shim version.

use std::path::Path;

use dk::Error;
use serde_json::{Map, Value, json};

use crate::values;

pub const OS_RELEASE: &str = "/etc/os-release";

/// '3.9.5 (20261023.100)', or '' when it cannot be read.
pub fn steamos_build(path: &Path) -> String {
    let Ok(data) = std::fs::read(path) else {
        return String::new();
    };
    let mut values = std::collections::HashMap::new();
    for line in values::lines(&data) {
        let (key, value) = values::strip(&line)
            .split_once('=')
            .unwrap_or((values::strip(&line), ""));
        values.insert(key.to_owned(), value.trim_matches('"').to_owned());
    }
    let get = |k: &str| values.get(k).cloned().unwrap_or_default();
    let (version, build) = (get("VERSION_ID"), get("BUILD_ID"));
    match (version.is_empty(), build.is_empty()) {
        (false, false) => format!("{version} ({build})"),
        (false, true) => version,
        _ => build,
    }
}

/// Proton's own version string ('proton-11.0-2e'), or '' when unknown. A folder that is not text is Python's
/// `TypeError`.
pub fn proton_version(tool_dir: &Value) -> Result<String, Error> {
    if !values::truthy(tool_dir) {
        return Ok(String::new());
    }
    let Value::String(dir) = tool_dir else {
        return Err(Error::new(
            "TypeError",
            "expected str, bytes or os.PathLike object",
        ));
    };
    if dir.contains('\0') {
        return Err(Error::new("ValueError", "embedded null byte"));
    }
    let Ok(data) = std::fs::read(Path::new(dir).join("version")) else {
        return Ok(String::new());
    };
    let text = String::from_utf8_lossy(&data);
    Ok(values::split(&text)
        .last()
        .map(|w| (*w).to_owned())
        .unwrap_or_default())
}

fn get<'a>(map: &'a Map<String, Value>, key: &str, default: &'a Value) -> &'a Value {
    map.get(key).unwrap_or(default)
}

/// The fingerprint of a session where FSR4 ran.
pub fn fingerprint(status: &Map<String, Value>, os_release: &Path) -> Result<Value, Error> {
    let empty = json!("");
    let tool = get(status, "compat_tool", &empty);
    Ok(
        json!({"steamos": steamos_build(os_release), "proton_dir": tool,
              "proton": proton_version(tool)?, "shim": get(status, "shim", &empty)}),
    )
}

/// What differs now from a verified fingerprint, for people to read.
pub fn changes(verified: Option<&Value>, os_release: &Path) -> Result<Vec<String>, Error> {
    let Some(verified) = verified.filter(|v| values::truthy(v)) else {
        return Ok(vec![]);
    };
    let Value::Object(verified) = verified else {
        return Err(Error::new(
            "AttributeError",
            "object has no attribute 'get'",
        ));
    };
    let empty = json!("");
    let now = [
        ("steamos", "SteamOS", steamos_build(os_release)),
        (
            "proton",
            "Proton",
            proton_version(get(verified, "proton_dir", &empty))?,
        ),
    ];
    let mut out = vec![];
    for (key, label, after) in now {
        let before = get(verified, key, &empty);
        if values::truthy(before) && !after.is_empty() && before != &json!(after) {
            out.push(format!("{label} {} → {after}", values::str_of(before)));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::{collection::vec, prelude::*};

    #[test]
    fn builds_and_versions_read_as_in_python() {
        let dir = std::env::temp_dir().join(format!("fsr4-env-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let release = dir.join("os-release");
        std::fs::write(
            &release,
            "NAME=\"SteamOS\"\r\nVERSION_ID=\"3.9.5\"\n BUILD_ID=20261023.100 \n",
        )
        .unwrap();
        assert_eq!(steamos_build(&release), "3.9.5 (20261023.100)");
        std::fs::write(&release, "BUILD_ID=\"\"x\"\"\n").unwrap();
        assert_eq!(steamos_build(&release), "x");
        assert_eq!(steamos_build(&dir.join("gone")), "");
        std::fs::write(dir.join("version"), "1760000000 proton-11.0-2e\n").unwrap();
        let tool = json!(dir.to_string_lossy());
        assert_eq!(proton_version(&tool).unwrap(), "proton-11.0-2e");
        assert_eq!(proton_version(&json!("")).unwrap(), "");
        assert_eq!(proton_version(&json!(5)).unwrap_err().name(), "TypeError");
        let verified = json!({"steamos": "3.9.4 (1)", "proton_dir": tool, "proton": "proton-10"});
        assert_eq!(
            changes(Some(&verified), &release).unwrap(),
            ["SteamOS 3.9.4 (1) → x", "Proton proton-10 → proton-11.0-2e"]
        );
        assert!(changes(Some(&json!({})), &release).unwrap().is_empty());
        let status = json!({"compat_tool": tool, "shim": "1.4"});
        assert_eq!(
            fingerprint(status.as_object().unwrap(), &release).unwrap(),
            json!({"steamos": "x", "proton_dir": tool, "proton": "proton-11.0-2e", "shim": "1.4"})
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A line of any bytes.
    fn junk() -> impl Strategy<Value = Vec<u8>> {
        vec(
            any::<u8>().prop_filter("a line end", |b| !b"\r\n".contains(b)),
            0..40,
        )
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]

        #[test]
        fn strange_lines_do_not_hide_the_build_and_a_cut_file_never_panics(
            (a, b, c) in (junk(), junk(), junk()),
            (version, build) in ("[0-9.]{1,8}", "[0-9.]{1,12}"),
            cut in any::<prop::sample::Index>(),
        ) {
            let dir = crate::service::tests::TempDir::new();
            let file = dir.join("os-release");
            let (version_line, build_line) = (format!("VERSION_ID=\"{version}\""), format!("BUILD_ID={build}"));
            let data = [&a[..], version_line.as_bytes(), &b, build_line.as_bytes(), &c].join(&b'\n');
            std::fs::write(&file, &data).unwrap();
            prop_assert_eq!(steamos_build(&file), format!("{version} ({build})"));
            std::fs::write(&file, &data[..cut.index(data.len())]).unwrap();
            let _ = steamos_build(&file);
        }

        #[test]
        fn proton_s_version_is_the_last_word_after_any_bytes(
            before in vec(any::<u8>(), 0..40), version in "[a-zA-Z0-9.ż-]{1,16}", end in "[ \r\n]{0,2}",
        ) {
            let dir = crate::service::tests::TempDir::new();
            let tool = json!(dir.0.to_str().unwrap());
            std::fs::write(dir.join("version"), &before).unwrap();
            prop_assert!(!proton_version(&tool).unwrap().contains(values::space));
            let data = [&before[..], b" ", version.as_bytes(), end.as_bytes()].concat();
            std::fs::write(dir.join("version"), data).unwrap();
            prop_assert_eq!(proton_version(&tool).unwrap(), version);
        }
    }
}
