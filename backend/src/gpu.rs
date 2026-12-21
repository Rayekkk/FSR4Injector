// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
// Copyright (c) 2026 Rayek

//! The GPU's real family and revision, read from the amdgpu kernel driver, and the FSR4 model AMD's DLL will pick
//! (fsr4_gpu.py).
//!
//! amdxcffx64.dll chooses its model from the family/revision AMD's Windows kernel driver reports. Under Wine the shim
//! answers that query; these values come from the same place RADV gets them (AMDGPU_INFO_DEV_INFO, a read-only query
//! in dk::sys), so the choice stays AMD's own. The model rules mirror the IsSupported checks of amdxcffx64
//! 2.4.0.4370 (FSR 4.1.2).

use std::path::Path;

use serde_json::{Value, json};

use crate::values;

pub const DRI: &str = "/dev/dri";
pub const SYSFS: &str = "/sys/class/drm";

/// The model's name for people.
fn model_name(model: &str) -> &'static str {
    match model {
        "FP8" => "FP8",
        "INT8" => "INT8",
        "INT8_NAVI2" => "INT8 (RDNA2)",
        "INT8_LITE" => "INT8 Lite",
        _ => "",
    }
}

/// Families (AMDGPU_FAMILY_*): 143 NV (RDNA1/2), 144 VGH (Van Gogh), 145 GC 11.0 (RDNA3), 150 GC 11.5 (RDNA 3.5),
/// 152 GC 12 (RDNA4).
fn arch(family: u32) -> String {
    match family {
        143 => "RDNA 1/2".into(),
        144 => "RDNA 2 APU (Van Gogh)".into(),
        145 => "RDNA 3".into(),
        148 => "RDNA 3 APU".into(),
        150 => "RDNA 3.5".into(),
        152 => "RDNA 4".into(),
        other => format!("family {other}"),
    }
}

/// (family, revision range) combinations checked on real hardware: Radeon 880M/890M (Strix Point), Legion Go 2.
const VERIFIED: [(u32, u32, u32); 1] = [(150, 1, 0x3F)];
/// Used only if the kernel query fails: values measured with RADV_DEBUG=info (same table as the shim's).
const KNOWN: [(i128, (u32, u32)); 1] = [(0x150E, (150, 20))]; // Radeon 890M, Legion Go 2

/// The model amdxcffx64 4.1.2 accepts for this GPU, in the order it checks them, or None (FSR 3 stays).
pub fn expected_model(family: u32, rev: u32) -> Option<&'static str> {
    if family == 152 {
        return Some("FP8");
    }
    if (family == 145 && (1..=0xFE).contains(&rev))
        || (family == 150 && (0xC0..=0xCF).contains(&rev))
    {
        return Some("INT8");
    }
    if family == 143 && (0x28..=0x4F).contains(&rev) {
        return Some("INT8_NAVI2");
    }
    if (family == 150 && (1..=0x3F).contains(&rev)) || (family == 144 && (1..=0x7F).contains(&rev))
    {
        return Some("INT8_LITE");
    }
    None
}

fn is_verified(family: u32, rev: u32) -> bool {
    VERIFIED
        .iter()
        .any(|(f, lo, hi)| *f == family && (*lo..=*hi).contains(&rev))
}

/// (device_id, family, external_rev) of one render node.
fn query(node: &Path) -> Result<(u32, u32, u32), dk::Error> {
    let mut out = [0u8; 256];
    dk::sys::amdgpu_info(node, dk::sys::AMDGPU_INFO_DEV_INFO, &mut out)?;
    // struct drm_amdgpu_info_device: device_id, chip_rev, external_rev, pci_rev, family
    let word = |i: usize| u32::from_le_bytes(out[i * 4..i * 4 + 4].try_into().expect("4 bytes"));
    Ok((word(0), word(4), word(2)))
}

fn sysfs_int(sysfs: &Path, node: &Path, name: &str) -> Option<i128> {
    let leaf = node.file_name()?;
    let data = std::fs::read(sysfs.join(leaf).join("device").join(name)).ok()?;
    values::hex_int(std::str::from_utf8(&data).ok()?)
}

/// The first AMD GPU as {device, family, rev, arch, model, model_name, verified}, or null when there is none or it
/// cannot be read.
pub fn detect(dri: &Path, sysfs: &Path) -> Value {
    let mut nodes: Vec<String> = std::fs::read_dir(dri)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("renderD"))
        .collect();
    nodes.sort();
    for name in nodes {
        let node = dri.join(&name);
        if sysfs_int(sysfs, &node, "vendor") != Some(0x1002) {
            continue;
        }
        let (device, family, rev) = match query(&node) {
            Ok(found) => found,
            Err(_) => {
                let Some(device) = sysfs_int(sysfs, &node, "device") else {
                    continue;
                };
                let Some((_, (family, rev))) = KNOWN.iter().find(|(d, _)| *d == device) else {
                    continue;
                };
                (device as u32, *family, *rev)
            }
        };
        let model = expected_model(family, rev);
        return json!({"device": device, "family": family, "rev": rev, "arch": arch(family),
                      "model": model, "model_name": model.map_or("", model_name),
                      "verified": is_verified(family, rev)});
    }
    Value::Null
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn models_follow_amds_rules() {
        assert_eq!(expected_model(150, 20), Some("INT8_LITE"));
        assert_eq!(expected_model(150, 0xC4), Some("INT8"));
        assert_eq!(expected_model(150, 0x40), None);
        assert_eq!(expected_model(152, 0), Some("FP8"));
        assert_eq!(expected_model(143, 0x28), Some("INT8_NAVI2"));
        assert_eq!(expected_model(144, 0x80), None);
        assert_eq!(expected_model(148, 1), None);
        assert!(is_verified(150, 0x3F) && !is_verified(150, 0x40));
        for (family, rev, name) in [
            (152, 0, "FP8"),
            (150, 0xC4, "INT8"),
            (143, 0x28, "INT8 (RDNA2)"),
            (150, 20, "INT8 Lite"),
        ] {
            assert_eq!(expected_model(family, rev).map(model_name), Some(name));
        }
    }

    #[test]
    fn a_node_that_is_no_gpu_falls_back_to_the_known_table() {
        let dir = std::env::temp_dir().join(format!("fsr4-gpu-{}", std::process::id()));
        let (dri, sysfs) = (dir.join("dri"), dir.join("drm"));
        for (node, vendor, device) in [
            ("renderD128", "0x8086", "0x150e"),
            ("renderD129", "0x1002\n", "0x150e\n"),
        ] {
            std::fs::create_dir_all(sysfs.join(node).join("device")).unwrap();
            std::fs::create_dir_all(&dri).unwrap();
            std::fs::write(dri.join(node), "").unwrap();
            std::fs::write(sysfs.join(node).join("device/vendor"), vendor).unwrap();
            std::fs::write(sysfs.join(node).join("device/device"), device).unwrap();
        }
        assert_eq!(
            detect(&dri, &sysfs),
            json!({"device": 0x150E, "family": 150, "rev": 20, "arch": "RDNA 3.5", "model": "INT8_LITE",
                   "model_name": "INT8 Lite", "verified": true})
        );
        std::fs::write(sysfs.join("renderD129/device/device"), "0x1681").unwrap();
        assert_eq!(detect(&dri, &sysfs), Value::Null);
        assert_eq!(detect(&dir.join("gone"), &sysfs), Value::Null);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
