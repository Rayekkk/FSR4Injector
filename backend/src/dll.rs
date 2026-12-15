// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
// Copyright (c) 2026 Rayek

//! Fetching AMD's amdxcffx64.dll without redistributing it (fsr4_dll.py).
//!
//! The DLL ships only inside AMD's Adrenalin installer, a 1.7 GB 7z SFX compressed as a few solid LZMA2+BCJ blocks.
//! 7-Zip's multithreaded LZMA2 resets its dictionary every so often, so decoding can start at a reset chunk shortly
//! before the DLL. The recipe pins that chunk's offsets, the exact packed range that holds the DLL and the SHA-256 of
//! both (made with tools/find_recipe.py); dk::net spools that range (~43 MiB) beside the destination, it is decoded in
//! one streaming pass, and only the verified DLL is kept (published by dk::fs).

use std::fs::File;
use std::io::{Read, Seek};
use std::path::{Path, PathBuf};
use std::time::Duration;

use dk::Error;
use dk::net::{self, Cancel, NetError};
use sha2::Digest;

/// What to fetch for one version of AMD's library.
pub struct Recipe {
    pub driver: &'static str,
    pub fsr: &'static str,
    pub url: &'static str,
    pub referer: &'static str,
    /// LZMA2 dictionary-reset chunk, absolute file offset.
    pub packed_offset: u64,
    /// Bytes from that chunk until the DLL is decoded completely.
    pub packed_size: u64,
    pub packed_sha256: &'static str,
    /// Position of that chunk in the block's decoded stream (BCJ needs it).
    pub unpacked_offset: u64,
    /// The 7z block's LZMA2 dictionary.
    pub dict_size: u32,
    /// DLL start, counted from the chunk.
    pub dll_offset: u64,
    pub dll_size: u64,
    pub sha256: &'static str,
}

pub const RECIPE: Recipe = Recipe {
    driver: "Adrenalin 26.10.1",
    fsr: "4.1.2",
    url: "https://drivers.amd.com/drivers/whql-amd-software-adrenalin-edition-26.10.1-win11-c.exe",
    referer: "https://www.amd.com/",
    packed_offset: 857273233,
    packed_size: 44843008,
    packed_sha256: "820aeb5ad7e077e5a380551d9e604d0cae413c08c3576fa9002dfedf33b84be7",
    unpacked_offset: 1610612736,
    dict_size: 1 << 24,
    dll_offset: 124861144,
    dll_size: 85684104,
    sha256: "c33a287f3048bf02311cae430b6a977500b94ca7b315cd7bff751e6b03e483e3",
};
pub const EULA_URL: &str = "https://www.amd.com/en/legal/eula/amd-software-eula.html";
const HOSTS: &[&str] = &["drivers.amd.com"];
const DEADLINE: Duration = Duration::from_secs(1800); // 43 MiB still arrive at 25 kB/s
const USER_AGENT: &str = "Mozilla/5.0 (FSR4Injector)"; // AMD's CDN is known to answer this one
const MISMATCH: &str = "checksum mismatch: AMD changed the package, a new recipe is needed";

/// `FetchError`: the reason shown in the panel.
fn fetch_error(message: impl Into<String>) -> Error {
    Error::new("FetchError", message)
}

/// Whether `path` is the recipe's DLL (its size, then its SHA-256).
pub fn is_valid(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.len() == RECIPE.dll_size)
        && dk::fs::sha256_file(path).is_ok_and(|sha| sha == RECIPE.sha256)
}

/// The DLL decoded from the packed range, read by dk::fs's write: it reaches its end only with the pinned SHA-256;
/// anything else is an error, so the write never publishes it.
struct Decoded<R: Read> {
    stream: R,
    skip: u64,
    left: u64,
    digest: sha2::Sha256,
}

impl<R: Read> Read for Decoded<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let failed = |e: std::io::Error| -> std::io::Error {
            match e.kind() {
                std::io::ErrorKind::UnexpectedEof => {
                    fetch_error("download ended before the DLL was complete").into()
                }
                // reading the spooled range failed (Python's OSError): "the DLL could not be saved (...)"
                _ if e.raw_os_error().is_some() => e,
                // the decoder refused the data (Python's LZMAError)
                _ => fetch_error(format!("AMD package does not match the recipe ({e})")).into(),
            }
        };
        while self.skip > 0 {
            let mut sink = vec![0; self.skip.min(1 << 20) as usize];
            let n = self.stream.read(&mut sink).map_err(failed)?;
            if n == 0 {
                return Err(failed(std::io::ErrorKind::UnexpectedEof.into()));
            }
            self.skip -= n as u64;
        }
        if self.left == 0 {
            if dk::fs::hex(&self.digest.clone().finalize()) != RECIPE.sha256 {
                return Err(fetch_error(MISMATCH).into());
            }
            return Ok(0);
        }
        let want = buf.len().min(self.left.min(usize::MAX as u64) as usize);
        let n = self.stream.read(&mut buf[..want]).map_err(failed)?;
        if n == 0 && want > 0 {
            return Err(failed(std::io::ErrorKind::UnexpectedEof.into()));
        }
        self.left -= n as u64;
        self.digest.update(&buf[..n]);
        Ok(n)
    }
}

/// Decode the DLL from the packed range and publish it at `dest` (0644); a `FetchError` with the reason.
pub fn decode(packed: impl Read, dest: &Path) -> Result<(), Error> {
    // the range ends inside its last chunk and the decoder reads whole chunks: zeros fill it, the DLL ends before them
    let input = packed.chain(std::io::repeat(0).take(3 << 20));
    let lzma2 = lzma_rust2::Lzma2Reader::new(input, RECIPE.dict_size, None);
    let stream = lzma_rust2::filter::bcj::BcjReader::new_x86(
        lzma2,
        (RECIPE.unpacked_offset % (1 << 32)) as usize,
    );
    let mut decoded = Decoded {
        stream,
        skip: RECIPE.dll_offset,
        left: RECIPE.dll_size,
        digest: sha2::Sha256::new(),
    };
    let options = dk::fs::WriteOptions {
        mode: Some(0o644),
        ..Default::default()
    };
    match dk::fs::write_atomic(dest, dk::fs::Content::Reader(&mut decoded), &options) {
        Ok(_) => Ok(()),
        Err(e) if e.name() == "FetchError" => Err(e),
        Err(e) => Err(fetch_error(format!(
            "the DLL could not be saved ({})",
            e.shown()
        ))),
    }
}

/// Download, decode and verify the DLL into `dest`; nothing is left behind on failure. `progress(done)` follows the
/// download from AMD (of `RECIPE.packed_size` bytes); `cancel` stops it.
pub async fn fetch(dest: &Path, cancel: &Cancel, progress: &dyn Fn(u64)) -> Result<(), Error> {
    let first = RECIPE.packed_offset;
    let options = net::Options {
        headers: vec![
            ("User-Agent".into(), USER_AGENT.into()),
            ("Referer".into(), RECIPE.referer.into()),
        ],
        deadline: DEADLINE,
        cancel: Some(cancel.clone()),
        limit: RECIPE.packed_size as usize,
        range: Some((first, first + RECIPE.packed_size - 1)),
        ..net::Options::hosts(HOSTS)
    };
    let folder = std::path::absolute(dest)
        .unwrap_or_else(|_| dest.to_owned())
        .parent()
        .map(Path::to_owned)
        .unwrap_or_default();
    let packed = net::spool(
        RECIPE.url,
        &folder,
        Some(RECIPE.packed_sha256),
        &options,
        Some(progress),
    )
    .await
    .map_err(|e: NetError| match e.kind {
        "Mismatch" => fetch_error(MISMATCH),
        _ => fetch_error(e.message),
    })?;
    let dest: PathBuf = dest.to_owned();
    // decoding takes seconds: off the thread that answers the panel
    tokio::task::spawn_blocking(move || decode(rewound(packed)?, &dest))
        .await
        .map_err(|e| Error::new("RuntimeError", e.to_string()))?
}

fn rewound(mut file: File) -> Result<File, Error> {
    file.rewind()?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The real packed range: `DK_FSR4_PACKED=packed.bin cargo test --release -- --ignored real_range` (see
    /// dk/tests/xz.rs for how to fetch it).
    #[test]
    #[ignore]
    fn real_range_decodes_to_the_pinned_dll() {
        let path = std::env::var("DK_FSR4_PACKED").expect("DK_FSR4_PACKED names the packed range");
        let dir = std::env::temp_dir().join(format!("fsr4-dll-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let dest = dir.join("amdxcffx64.dll");
        decode(File::open(&path).unwrap(), &dest).unwrap();
        assert!(is_valid(&dest));
        // the same range one byte off is refused and leaves nothing
        let mut data = std::fs::read(&path).unwrap();
        data[1000] ^= 1;
        let e = decode(&data[..], &dir.join("bad.dll")).unwrap_err();
        assert_eq!(e.name(), "FetchError");
        assert!(!dir.join("bad.dll").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A spool that cannot be read is an error of the disk, not of AMD's package.
    struct Broken;

    impl Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::from_raw_os_error(5))
        }
    }

    #[test]
    fn a_read_error_is_not_called_a_bad_package() {
        let dir = std::env::temp_dir().join(format!("fsr4-dll-io-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let e = decode(Broken, &dir.join("amdxcffx64.dll")).unwrap_err();
        assert_eq!(e.name(), "FetchError");
        assert_eq!(
            e.message(),
            format!(
                "the DLL could not be saved ({})",
                Error::from(std::io::Error::from_raw_os_error(5)).shown()
            )
        );
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn something_else_is_refused_and_nothing_is_kept() {
        let dir = std::env::temp_dir().join(format!("fsr4-dll-x-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let dest = dir.join("amdxcffx64.dll");
        let e = decode(&b"not lzma2 at all"[..], &dest).unwrap_err();
        assert_eq!(e.name(), "FetchError");
        assert!(
            e.message()
                .starts_with("AMD package does not match the recipe")
                || e.message() == "download ended before the DLL was complete",
            "{e}"
        );
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        assert!(!is_valid(&dest));
        std::fs::write(&dest, "small").unwrap();
        assert!(!is_valid(&dest));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
