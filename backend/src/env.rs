// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
// Copyright (c) 2026 Rayek

//! What FSR4 was last confirmed working with, so an update to SteamOS or Proton is noticed before the user wonders.
//! A fingerprint comes from the status of a session where FSR4 ran: the SteamOS build, the Proton the
//! game was launched with (the shim records Steam's STEAM_COMPAT_TOOL_PATHS) and its version file, the shim version.

use std::path::Path;

use serde::Serialize;
use serde_json::Value;

use crate::install::Status;
use crate::manifest::text;

pub const OS_RELEASE: &str = "/etc/os-release";

/// '3.9.5 (20261023.100)', or '' when it cannot be read.
pub fn steamos_build(path: &Path) -> String {
    let Ok(data) = std::fs::read(path) else {
        return String::new();
    };
    let data = String::from_utf8_lossy(&data);
    let mut values = std::collections::HashMap::new();
    for (key, value) in data.lines().filter_map(|line| line.trim().split_once('=')) {
        values.insert(key, value.trim_matches('"').to_owned());
    }
    let get = |k: &str| values.get(k).cloned().unwrap_or_default();
    let (version, build) = (get("VERSION_ID"), get("BUILD_ID"));
    match (version.is_empty(), build.is_empty()) {
        (false, false) => format!("{version} ({build})"),
        (false, true) => version,
        _ => build,
    }
}

/// Proton's own version string ('proton-11.0-2e') from its folder, or '' when unknown.
pub fn proton_version(folder: &str) -> String {
    if folder.is_empty() {
        return String::new();
    }
    let Ok(data) = std::fs::read(Path::new(folder).join("version")) else {
        return String::new();
    };
    let text = String::from_utf8_lossy(&data);
    text.split_whitespace().last().unwrap_or("").to_owned()
}

/// What a session ran with, an unknown part as "".
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Fingerprint {
    pub steamos: String,
    pub proton_dir: String,
    pub proton: String,
    pub shim: String,
}

impl Fingerprint {
    /// The fingerprint of a session where FSR4 ran.
    pub fn of(status: &Status, os_release: &Path) -> Self {
        Self {
            steamos: steamos_build(os_release),
            proton_dir: status.compat_tool.clone(),
            proton: proton_version(&status.compat_tool),
            shim: status.shim.clone(),
        }
    }

    /// One saved in the list of games set up, field by field.
    pub fn read(saved: &Value) -> Option<Self> {
        let saved = saved.as_object()?;
        Some(Self {
            steamos: text(saved.get("steamos")),
            proton_dir: text(saved.get("proton_dir")),
            proton: text(saved.get("proton")),
            shim: text(saved.get("shim")),
        })
    }

    /// What differs now, for people to read.
    pub fn changes(&self, os_release: &Path) -> Vec<String> {
        [
            ("SteamOS", &self.steamos, steamos_build(os_release)),
            ("Proton", &self.proton, proton_version(&self.proton_dir)),
        ]
        .into_iter()
        .filter(|(_, before, now)| !before.is_empty() && !now.is_empty() && *before != now)
        .map(|(label, before, now)| format!("{label} {before} → {now}"))
        .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::{collection::vec, prelude::*};
    use serde_json::json;

    #[test]
    fn builds_and_versions_are_read_and_compared() {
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
        let tool = dir.to_string_lossy().into_owned();
        assert_eq!(proton_version(&tool), "proton-11.0-2e");
        assert_eq!(proton_version(""), "");
        assert_eq!(proton_version("a\0b"), "");
        let read = |saved: Value| Fingerprint::read(&saved);
        let verified =
            read(json!({"steamos": "3.9.4 (1)", "proton_dir": tool, "proton": "proton-10"}));
        assert_eq!(
            verified.unwrap().changes(&release),
            ["SteamOS 3.9.4 (1) → x", "Proton proton-10 → proton-11.0-2e"]
        );
        assert!(read(json!({})).unwrap().changes(&release).is_empty());
        // a part of a wrong kind costs only that part
        let damaged =
            read(json!({"steamos": ["3.9.4"], "proton_dir": tool, "proton": "proton-10"}));
        let changes = damaged.unwrap().changes(&release);
        assert_eq!(changes, ["Proton proton-10 → proton-11.0-2e"]);
        assert_eq!(read(json!("x")), None);
        let status = Status {
            compat_tool: tool.clone(),
            shim: "1.4".into(),
            ..Status::default()
        };
        assert_eq!(
            json!(Fingerprint::of(&status, &release)),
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
            let tool = dir.0.to_str().unwrap();
            std::fs::write(dir.join("version"), &before).unwrap();
            prop_assert!(!proton_version(tool).contains(char::is_whitespace));
            let data = [&before[..], b" ", version.as_bytes(), end.as_bytes()].concat();
            std::fs::write(dir.join("version"), data).unwrap();
            prop_assert_eq!(proton_version(tool), version);
        }
    }
}
