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

/// Whether `path` is the recipe's DLL (its size, then its SHA-256, always read from the disk).
pub fn is_valid(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.len() == RECIPE.dll_size)
        && hash(path).is_ok_and(|sha| sha == RECIPE.sha256)
}

/// A file as it was hashed: its device and inode (every game on the drive links one copy), size and time.
#[cfg(unix)]
type Seen = (u64, u64, u64, i64, i64);
#[cfg(unix)]
static HASHED: std::sync::Mutex<Vec<(Seen, String)>> = std::sync::Mutex::new(Vec::new());

#[cfg(unix)]
fn seen(path: &Path) -> Option<Seen> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::metadata(path).ok()?;
    // worth remembering only for AMD's library (85 MB, 1-2 s on an SD card)
    (m.len() >= 1 << 20).then(|| (m.dev(), m.ino(), m.len(), m.mtime(), m.mtime_nsec()))
}

/// The file's SHA-256, read from the disk and remembered for `digest`.
fn hash(path: &Path) -> Result<String, Error> {
    #[cfg(unix)]
    let before = seen(path);
    let sha = dk::fs::sha256_file(path)?;
    #[cfg(unix)]
    if let Some(file) = before.filter(|b| seen(path).as_ref() == Some(b)) {
        let mut hashed = HASHED.lock().unwrap_or_else(|e| e.into_inner());
        hashed.retain(|(f, _)| (f.0, f.1) != (file.0, file.1));
        hashed.push((file, sha.clone()));
    }
    Ok(sha)
}

/// The file's SHA-256, without reading it again when this very file was hashed since Decky started and has not changed.
pub fn digest(path: &Path) -> Result<String, Error> {
    #[cfg(unix)]
    if let Some(file) = seen(path) {
        let hashed = HASHED.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, sha)) = hashed.iter().find(|(f, _)| *f == file) {
            return Ok(sha.clone());
        }
    }
    hash(path)
}

/// The DLL decoded from the packed range, read by dk::fs's write: it reaches its end only with the pinned SHA-256;
/// anything else is an error, so the write never publishes it.
struct Decoded<'a, R: Read> {
    stream: R,
    cancel: &'a Cancel,
    skip: u64,
    left: u64,
    digest: sha2::Sha256,
}

impl<R: Read> Read for Decoded<'_, R> {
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
        if self.skip > 0 {
            let mut sink = vec![0; self.skip.min(1 << 20) as usize];
            while self.skip > 0 {
                self.go_on()?;
                let want = self.skip.min(sink.len() as u64) as usize;
                let n = self.stream.read(&mut sink[..want]).map_err(failed)?;
                if n == 0 {
                    return Err(failed(std::io::ErrorKind::UnexpectedEof.into()));
                }
                self.skip -= n as u64;
            }
        }
        self.go_on()?;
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

impl<R: Read> Decoded<'_, R> {
    /// Cancel also stops the seconds of unpacking after the download.
    fn go_on(&self) -> std::io::Result<()> {
        match self.cancel.is_cancelled() {
            true => Err(fetch_error("cancelled").into()),
            false => Ok(()),
        }
    }
}

/// Decode the DLL from the packed range and publish it at `dest` (0644); a `FetchError` with the reason.
pub fn decode(packed: impl Read, dest: &Path, cancel: &Cancel) -> Result<(), Error> {
    // the range ends inside its last chunk and the decoder reads whole chunks: zeros fill it, the DLL ends before them
    let input = packed.chain(std::io::repeat(0).take(3 << 20));
    let lzma2 = lzma_rust2::Lzma2Reader::new(input, RECIPE.dict_size, None);
    let stream = lzma_rust2::filter::bcj::BcjReader::new_x86(
        lzma2,
        (RECIPE.unpacked_offset % (1 << 32)) as usize,
    );
    let mut decoded = Decoded {
        stream,
        cancel,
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
    let (dest, cancel): (PathBuf, _) = (dest.to_owned(), cancel.clone());
    // decoding takes seconds: off the thread that answers the panel
    tokio::task::spawn_blocking(move || decode(rewound(packed)?, &dest, &cancel))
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
    use proptest::{collection::vec, prelude::*};

    /// The real packed range: `DK_FSR4_PACKED=packed.bin cargo test --release -- --ignored real_range` (see
    /// dk/tests/xz.rs for how to fetch it).
    #[test]
    #[ignore]
    fn real_range_decodes_to_the_pinned_dll() {
        let path = std::env::var("DK_FSR4_PACKED").expect("DK_FSR4_PACKED names the packed range");
        let dir = std::env::temp_dir().join(format!("fsr4-dll-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let dest = dir.join("amdxcffx64.dll");
        decode(File::open(&path).unwrap(), &dest, &Cancel::new()).unwrap();
        assert!(is_valid(&dest));
        // the same range one byte off is refused and leaves nothing
        let mut data = std::fs::read(&path).unwrap();
        data[1000] ^= 1;
        let e = decode(&data[..], &dir.join("bad.dll"), &Cancel::new()).unwrap_err();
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
        let e = decode(Broken, &dir.join("amdxcffx64.dll"), &Cancel::new()).unwrap_err();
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
    fn cancel_stops_the_unpacking_and_keeps_what_was_there() {
        let dir = crate::service::tests::TempDir::new();
        let dest = dir.join("amdxcffx64.dll");
        std::fs::write(&dest, "old").unwrap();
        // the cancel comes while the packed range is read: one uncompressed LZMA2 chunk after another, without end
        struct Chunks(Cancel, u32);
        impl Read for Chunks {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                self.1 += 1;
                assert!(self.1 < 100_000, "still unpacking after the cancel");
                if self.1 == 8 {
                    self.0.cancel();
                }
                buf.fill(1); // a chunk "1, size 0x0101 + 1, data": reset, then 258 bytes as they are
                Ok(buf.len())
            }
        }
        let cancel = Cancel::new();
        let e = decode(Chunks(cancel.clone(), 0), &dest, &cancel).unwrap_err();
        assert_eq!((e.name(), e.message()), ("FetchError", "cancelled"));
        assert_eq!(std::fs::read(&dest).unwrap(), b"old");
        assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn an_unchanged_library_is_hashed_once_and_a_changed_one_again() {
        let dir = crate::service::tests::TempDir::new();
        let (file, link) = (dir.join("amdxcffx64.dll"), dir.join("linked.dll"));
        std::fs::write(&file, vec![1; 1 << 20]).unwrap();
        let first = digest(&file).unwrap();
        std::fs::hard_link(&file, &link).unwrap();
        let time = std::fs::metadata(&file).unwrap().modified().unwrap();
        // other bytes under the same time: only a second read could tell, so the answer shows there was none
        std::fs::write(&file, vec![2; 1 << 20]).unwrap();
        let open = File::options().write(true).open(&file).unwrap();
        open.set_modified(time).unwrap();
        assert_eq!(digest(&link).unwrap(), first);
        let second = hash(&file).unwrap();
        assert_ne!(second, first, "a check asked for reads it");
        assert_eq!(digest(&link).unwrap(), second, "and replaces the answer");
        open.set_modified(time + std::time::Duration::from_secs(1))
            .unwrap();
        std::fs::write(&file, vec![3; 1 << 20]).unwrap();
        let changed = digest(&link).unwrap();
        assert_eq!(changed, dk::fs::sha256_file(&file).unwrap());
        assert_ne!(changed, first);
    }

    #[cfg(unix)]
    #[test]
    fn a_small_file_is_read_every_time() {
        let dir = crate::service::tests::TempDir::new();
        let file = dir.join("amdxc64.dll");
        std::fs::write(&file, "one").unwrap();
        let first = digest(&file).unwrap();
        let time = std::fs::metadata(&file).unwrap().modified().unwrap();
        std::fs::write(&file, "two").unwrap();
        let open = File::options().write(true).open(&file).unwrap();
        open.set_modified(time).unwrap();
        assert_ne!(digest(&file).unwrap(), first);
    }

    #[test]
    fn another_file_of_the_dlls_size_is_not_valid() {
        let dir = crate::service::tests::TempDir::new();
        let file = dir.join("amdxcffx64.dll");
        File::create(&file)
            .unwrap()
            .set_len(RECIPE.dll_size)
            .unwrap();
        assert!(!is_valid(&file));
    }

    /// The range ends inside its last chunk: the DLL is still unpacked to its end, and only then refused.
    #[test]
    fn a_range_cut_inside_its_last_chunk_is_unpacked_to_the_end() {
        struct Chunks(Vec<u8>, usize);
        impl Read for Chunks {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let n = (&self.0[self.1..]).read(buf)?;
                self.1 = (self.1 + n) % self.0.len();
                Ok(n)
            }
        }
        let dir = crate::service::tests::TempDir::new();
        let chunk = [&[1, 0xFF, 0xFF][..], &[0; 1 << 16]].concat(); // 64 KiB stored as they are
        let size = RECIPE.dll_offset + RECIPE.dll_size;
        assert_ne!(size % (1 << 16), 0);
        let packed = Chunks(chunk, 0).take(size + 3 * size.div_ceil(1 << 16));
        let e = decode(packed, &dir.join("amdxcffx64.dll"), &Cancel::new()).unwrap_err();
        assert_eq!((e.name(), e.message()), ("FetchError", MISMATCH));
        assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn the_new_dll_is_readable_even_in_place_of_a_private_file() {
        use std::os::unix::fs::PermissionsExt;
        /// The modes of the folder's files while the new one is written.
        struct Modes<'a>(&'a Path, Vec<u32>);
        impl Read for Modes<'_> {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                self.1 = std::fs::read_dir(self.0)?
                    .map(|e| Ok(e?.metadata()?.permissions().mode() & 0o777))
                    .collect::<std::io::Result<_>>()?;
                self.1.sort();
                Err(std::io::Error::from_raw_os_error(5))
            }
        }
        let dir = crate::service::tests::TempDir::new();
        let dest = dir.join("amdxcffx64.dll");
        std::fs::write(&dest, "old").unwrap();
        std::fs::set_permissions(&dest, PermissionsExt::from_mode(0o600)).unwrap();
        let mut modes = Modes(&dir.0, vec![]);
        decode(&mut modes, &dest, &Cancel::new()).unwrap_err();
        assert_eq!(modes.1, [0o600, 0o644]);
    }

    /// The request itself is in order (its range fits its limit), so the cancel is the answer.
    #[test]
    fn a_cancelled_download_does_not_start() {
        let dir = crate::service::tests::TempDir::new();
        let cancel = Cancel::new();
        cancel.cancel();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let dest = dir.join("amdxcffx64.dll");
        let started = |_| panic!("the download started");
        let e = runtime
            .block_on(fetch(&dest, &cancel, &started))
            .unwrap_err();
        assert_eq!((e.name(), e.message()), ("FetchError", "cancelled"));
        assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 0);
    }

    #[test]
    fn something_else_is_refused_and_nothing_is_kept() {
        let dir = std::env::temp_dir().join(format!("fsr4-dll-x-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let dest = dir.join("amdxcffx64.dll");
        let e = decode(&b"not lzma2 at all"[..], &dest, &Cancel::new()).unwrap_err();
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

    proptest! {
        // each case allocates the recipe's 16 MiB dictionary
        #![proptest_config(ProptestConfig::with_cases(24))]

        #[test]
        fn no_other_package_is_published(
            any in vec(any::<u8>(), 0..64),
            chunks in vec(vec(any::<u8>(), 1..200), 0..4), // stored LZMA2 chunks, each after a dictionary reset
            cut in any::<prop::sample::Index>(),
            old in any::<bool>(),
        ) {
            let valid: Vec<u8> = chunks
                .iter()
                .flat_map(|c| [&[1, 0, (c.len() - 1) as u8], &c[..]].concat())
                .collect();
            let cut = &valid[..cut.index(valid.len() + 1)];
            let dir = crate::service::tests::TempDir::new();
            let dest = dir.join("amdxcffx64.dll");
            if old {
                std::fs::write(&dest, "old").unwrap();
            }
            for data in [&any, &valid, cut, &[&valid[..], &any].concat()] {
                let e = super::decode(data, &dest, &Cancel::new()).unwrap_err();
                prop_assert_eq!(e.name(), "FetchError");
                prop_assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), usize::from(old));
                prop_assert!(!old || std::fs::read(&dest).unwrap() == b"old");
            }
        }
    }

    proptest! {
        /// The end of the read is what publishes the DLL: only the pinned SHA-256 reaches it.
        #[test]
        fn another_dll_of_the_right_size_is_a_mismatch(
            data in vec(any::<u8>(), 0..600), skip in 0u64..400, left in 0u64..400,
        ) {
            let cancel = Cancel::new();
            let mut decoded =
                Decoded { stream: &data[..], cancel: &cancel, skip, left, digest: sha2::Sha256::new() };
            let mut read = vec![];
            // the bound only ends a read that would never end
            let e = Error::from(decoded.by_ref().take(1000).read_to_end(&mut read).unwrap_err());
            let whole = data.len() as u64 >= skip + left;
            let want = if whole { MISMATCH } else { "download ended before the DLL was complete" };
            prop_assert_eq!((e.name(), e.message()), ("FetchError", want));
            let dll = data.iter().skip(skip as usize).take(left as usize);
            prop_assert!(read.iter().eq(dll));
        }

        /// As `Read` asks: no room in the buffer is not the end of the data.
        #[test]
        fn an_empty_buffer_is_not_a_cut_download(data in vec(any::<u8>(), 1..60)) {
            let (cancel, left) = (Cancel::new(), data.len() as u64);
            let mut decoded =
                Decoded { stream: &data[..], cancel: &cancel, skip: 0, left, digest: sha2::Sha256::new() };
            prop_assert_eq!(decoded.read(&mut []).unwrap(), 0);
        }
    }
}
