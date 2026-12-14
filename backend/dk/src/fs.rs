// SPDX-License-Identifier: BSD-3-Clause
// Shared from DeckyKit (shared/rust/dk): change it there, then `kit sync`.

//! Files that must never be left half-written, read without trusting what is on disk: `dk_fs.py`, guarantee for
//! guarantee and with the same texts.
//!
//! - A write is atomic: a temp file in the same folder (`O_EXCL`, never through a symlink), fsync, rename, fsync of
//!   the folder. A crash leaves the old file or the new one. A failed write removes its temp file. The content is
//!   bytes, a reader, or a function writing into the open temp file (it runs once the file exists; an error cancels).
//! - Symlinks: with `no_links` (default: when running as root) a symlinked file or last folder component is refused
//!   (`UnsafePath`) for writes and reads alike, through `O_NOFOLLOW` on the opened folder. A user plugin reads and
//!   writes through a symlinked file (the link stays, its target is replaced).
//! - Anything but a regular file is never written over or read; a read never blocks on a FIFO.
//! - The folder is opened once and every step works relative to it; [`write_atomic_in`] uses a folder the caller
//!   opened and vetted.
//! - A replaced file keeps its mode and owner (`mode: None`); a new file gets 0644 and the folder's owner; `owner`
//!   sets the new file's owner whatever was there. Folders are made with the umask unless `folder_mode` is given.
//! - Once the new file is in place, a failed folder fsync is not a failed write (`strict_sync` makes it one); the
//!   answer is `false` then.
//! - Temp files of a killed write (older than a minute) are removed by the next write of that file.
//! - Reads take at most `limit` bytes. JSON is read strictly ([`crate::json::parse`]); a JSON write refuses anything
//!   its own reader would refuse, before touching any file.
//! - JSON stores keep `<file>.last-good`: a copy of what was just written (made on the first read too). Only damaged
//!   content starts a recovery, never an I/O error. Recovery saves the damaged bytes to `<file>.corrupt-<time>` and
//!   then puts the good copy back in one atomic step; with no good copy the file stays and is reported lost. An empty
//!   file reads as missing (Decky's first-install file) unless `empty_is_missing` is false.
//! - A last-good copy that is there but unusable as a file is an `UnsafePath` error, never a copy left stale.
//! - `secret` (a store of tokens): 0600, folder 0700, no links, everything must be the process user's, no
//!   `.corrupt-*` copies, [`remove_json`] leaves nothing of it.
//! - The file format is a parameter ([`Format`]): indent, mode and folder mode, since the Python plugins write their
//!   files in different ones (dk_fs: indent 1, 0600/0700; Legion's settings: indent 4, folders 0755).
//! - Error texts name a file or folder, never the folders above it; [`crate::Error::shown`] gives an `OSError`'s text
//!   without its path.
//!
//! Deliberately not here: locking (callers serialise writes to one file), schemas (pass `validate`), logging.

use std::fs::File;
use std::io::{Read, Write as _};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::Value;

use crate::json::{self, damaged};
use crate::{Error, errno};

/// The suffix of a store's good copy.
pub const LAST_GOOD: &str = ".last-good";
/// What a JSON store may weigh.
pub const MAX_JSON_BYTES: usize = 1024 * 1024;
/// Temp files older than this are left over from a killed write.
pub const ORPHAN_AGE: Duration = Duration::from_secs(60);
/// The class of a refused path (`dk_fs.UnsafePath`, an `OSError`).
pub const UNSAFE_PATH: &str = "UnsafePath";
const CHUNK: usize = 1 << 20;

fn unsafe_path(message: String) -> Error {
    Error::new(UNSAFE_PATH, message)
}

/// The content of a write.
pub enum Content<'a> {
    /// These bytes.
    Bytes(&'a [u8]),
    /// Everything this reader gives, copied in chunks.
    Reader(&'a mut dyn Read),
    /// A function that writes into the open temp file; its error cancels the write.
    Writer(&'a mut dyn FnMut(&mut File) -> Result<(), Error>),
}

/// Gives (mode, uid, gid) for a folder [`open_directory`] makes.
pub type Create<'a> = &'a dyn Fn(&str) -> (u32, u32, u32);
/// Vets each folder [`open_directory`] opens.
#[cfg(unix)]
pub type Check<'a> = &'a dyn Fn(std::os::fd::BorrowedFd) -> Result<(), Error>;

/// The rename that publishes a write, run inside the caller's own step (`dk_fs.write_atomic(commit=...)`).
pub type Commit<'a> = &'a dyn Fn(&mut dyn FnMut() -> Result<(), Error>) -> Result<(), Error>;

/// How [`write_atomic`] writes.
#[derive(Clone, Copy, Default)]
pub struct WriteOptions<'a> {
    /// The new file's mode; `None` keeps the replaced file's (0644 for a new one).
    pub mode: Option<u32>,
    /// Refuse symlinks; `None`: only when running as root.
    pub no_links: Option<bool>,
    /// A failed fsync of the folder fails the write.
    pub strict_sync: bool,
    /// The mode of folders made on the way; `None`: the umask's.
    pub folder_mode: Option<u32>,
    /// The new file's (uid, gid), instead of the replaced file's or the folder's.
    pub owner: Option<(u32, u32)>,
    /// Runs the rename (it may fail to cancel the write).
    pub commit: Option<Commit<'a>>,
}

/// Whether this process runs as root.
pub fn is_root() -> bool {
    #[cfg(unix)]
    return nix::unistd::geteuid().is_root();
    #[cfg(not(unix))]
    false
}

fn strict(no_links: Option<bool>) -> bool {
    no_links.unwrap_or_else(is_root)
}

/// `os.path.basename(os.path.normpath(path)) or path`.
fn name(path: &Path) -> String {
    let normal = normalize(path);
    match normal.file_name() {
        Some(leaf) => leaf.to_string_lossy().into_owned(),
        None => path.to_string_lossy().into_owned(),
    }
}

/// `os.path.abspath`: absolute, with `.` and `..` resolved by name.
fn normalize(path: &Path) -> PathBuf {
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// Most links followed on one path before the rest is kept as it is (Linux's own limit).
const MAX_LINKS: usize = 40;

/// `os.path.realpath(path)` (not strict) of an absolute path: every link followed, relative to its folder, also to a
/// file or folder that does not exist yet (that part is kept as named); a loop stops after [`MAX_LINKS`] links.
pub fn realpath(path: &Path) -> PathBuf {
    let parts = |p: &Path| -> Vec<std::ffi::OsString> {
        p.components()
            .filter_map(|c| match c {
                Component::Normal(n) => Some(n.to_owned()),
                Component::ParentDir => Some("..".into()),
                _ => None,
            })
            .collect()
    };
    let mut todo: Vec<std::ffi::OsString> = parts(path).into_iter().rev().collect();
    let mut out = PathBuf::from("/");
    let mut links = 0;
    while let Some(part) = todo.pop() {
        if part == ".." {
            out.pop();
            continue;
        }
        let next = out.join(&part);
        match std::fs::read_link(&next) {
            Ok(target) if links < MAX_LINKS => {
                links += 1;
                if target.is_absolute() {
                    out = PathBuf::from("/");
                }
                todo.extend(parts(&target).into_iter().rev());
            }
            _ => out = next, // not a link, missing, or too many links: kept as named
        }
    }
    out
}

/// (folder, leaf, strict) of a write or read; a user plugin's symlinked file is followed here.
fn target(path: &Path, no_links: Option<bool>) -> Result<(PathBuf, String, bool), Error> {
    let strict = strict(no_links);
    let mut path = normalize(path);
    if !strict && path.is_symlink() {
        path = realpath(&path);
    }
    let leaf = path
        .file_name()
        .map(|l| l.to_string_lossy().into_owned())
        .unwrap_or_default();
    if leaf.is_empty() || leaf == "." || leaf == ".." || leaf.contains('\0') {
        return Err(Error::new(
            "ValueError",
            format!(
                "not a file path: {}",
                json::py_repr(&path.to_string_lossy())
            ),
        ));
    }
    let folder = path.parent().map(Path::to_owned).unwrap_or_default();
    Ok((folder, leaf, strict))
}

fn make_folder(folder: &Path, strict: bool, folder_mode: Option<u32>) -> Result<(), Error> {
    if std::fs::symlink_metadata(folder).is_err() {
        create_folders(folder, folder_mode)?;
    }
    let info = std::fs::symlink_metadata(folder)?;
    if info.file_type().is_symlink() && strict {
        return Err(unsafe_path(format!("{} is a symbolic link", name(folder))));
    }
    if !std::fs::metadata(folder)?.is_dir() {
        return Err(unsafe_path(format!("{} is not a folder", name(folder))));
    }
    Ok(())
}

fn create_folders(folder: &Path, folder_mode: Option<u32>) -> Result<(), Error> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    if let Some(mode) = folder_mode {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        builder.mode(mode);
        builder.create(folder)?;
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(mode))?; // the umask applies to mkdir
        return Ok(());
    }
    let _ = folder_mode;
    builder.create(folder)?;
    Ok(())
}

fn copy_into(data: Content, file: &mut File) -> Result<(), Error> {
    match data {
        Content::Bytes(bytes) => file.write_all(bytes)?,
        Content::Writer(write) => write(file)?,
        Content::Reader(reader) => {
            let mut buf = vec![0; CHUNK];
            loop {
                let n = reader.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                file.write_all(&buf[..n])?;
            }
        }
    }
    file.flush()?;
    file.sync_all()?;
    Ok(())
}

/// Twelve hex digits nobody guesses (`secrets.token_hex(6)`).
/// `secrets.token_hex(bytes)`: random hex digits for a temp name.
pub fn token(bytes: usize) -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut out = String::new();
    while out.len() < bytes * 2 {
        let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
        hasher.write_u128(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos(),
        );
        out.push_str(&format!("{:016x}", hasher.finish()));
    }
    out.truncate(bytes * 2);
    out
}

#[cfg(unix)]
fn orphan(name: &str, leaf: &str, modified: Option<SystemTime>) -> bool {
    let old = modified
        .and_then(|m| SystemTime::now().duration_since(m).ok())
        .is_some_and(|age| age > ORPHAN_AGE);
    name.starts_with(&format!(".{leaf}.")) && name.ends_with(".tmp") && old
}

/// The SHA-256 of a file's content, read in blocks.
pub fn sha256_file(path: &Path) -> Result<String, Error> {
    use sha2::Digest;
    let mut file = File::open(path)?;
    let mut digest = sha2::Sha256::new();
    let mut buf = vec![0; CHUNK];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        digest.update(&buf[..n]);
    }
    Ok(hex(&digest.finalize()))
}

/// Lower-case hex digits of bytes.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Replace `path` with `data` (see the module's guarantees). `true`, or `false` when only the folder's fsync failed.
pub fn write_atomic(path: &Path, data: Content, options: &WriteOptions) -> Result<bool, Error> {
    let (folder, leaf, strict) = target(path, options.no_links)?;
    make_folder(&folder, strict, options.folder_mode)?;
    #[cfg(unix)]
    return unix::write(Where::Path(&folder, strict), &leaf, data, options);
    #[cfg(not(unix))]
    return write_portable(&folder, &leaf, data, options);
}

/// [`write_atomic`] of `leaf`, a bare file name, in a folder the caller opened (`dk_fs.write_atomic(folder_fd=...)`);
/// symlinks are refused there and the descriptor stays the caller's.
#[cfg(unix)]
pub fn write_atomic_in(
    folder: std::os::fd::BorrowedFd,
    leaf: &str,
    data: Content,
    options: &WriteOptions,
) -> Result<bool, Error> {
    if leaf.is_empty() || leaf == "." || leaf == ".." || leaf.contains('/') || leaf.contains('\0') {
        return Err(Error::new(
            "ValueError",
            format!("not a file name for folder_fd: {}", json::py_repr(leaf)),
        ));
    }
    unix::write(Where::Fd(folder), leaf, data, options)
}

/// Windows is a development host only: no folder descriptors, but the same atomic rename.
#[cfg(not(unix))]
fn write_portable(
    folder: &Path,
    leaf: &str,
    data: Content,
    options: &WriteOptions,
) -> Result<bool, Error> {
    let target = folder.join(leaf);
    let existing = std::fs::symlink_metadata(&target).ok();
    if existing.as_ref().is_some_and(|e| !e.is_file()) {
        return Err(unsafe_path(format!("{leaf} is not a regular file")));
    }
    let tmp = folder.join(format!(".{leaf}.{}.{}.tmp", std::process::id(), token(6)));
    let result = (|| {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        copy_into(data, &mut file)?;
        drop(file);
        let mut rename = || std::fs::rename(&tmp, &target).map_err(Error::from);
        match options.commit {
            Some(commit) => commit(&mut rename),
            None => rename(),
        }
    })();
    if std::fs::symlink_metadata(&tmp).is_ok() {
        let _ = std::fs::remove_file(&tmp);
    }
    result.map(|()| true)
}

#[cfg(unix)]
enum Where<'a> {
    Path(&'a Path, bool),
    Fd(std::os::fd::BorrowedFd<'a>),
}

#[cfg(unix)]
mod unix {
    use std::os::fd::{AsFd, BorrowedFd, OwnedFd};

    use nix::errno::Errno;
    use nix::fcntl::{AtFlags, OFlag};
    use nix::sys::stat::{FileStat, Mode, SFlag};
    use nix::unistd::{Gid, Uid, UnlinkatFlags};

    use super::*;

    pub(super) fn os(e: Errno) -> Error {
        Error::os(Some(e as i32), "")
    }

    pub(super) const DIR: OFlag = OFlag::O_RDONLY
        .union(OFlag::O_DIRECTORY)
        .union(OFlag::O_CLOEXEC);

    pub(super) fn is_reg(info: &FileStat) -> bool {
        SFlag::from_bits_truncate(info.st_mode & SFlag::S_IFMT.bits()) == SFlag::S_IFREG
    }

    pub(super) fn mode(bits: u32) -> Mode {
        Mode::from_bits_truncate(bits as _)
    }

    pub(super) fn stat_at(dir: BorrowedFd, name: &str) -> Result<Option<FileStat>, Error> {
        match nix::sys::stat::fstatat(dir, name, AtFlags::AT_SYMLINK_NOFOLLOW) {
            Ok(info) => Ok(Some(info)),
            Err(Errno::ENOENT) => Ok(None),
            Err(e) => Err(os(e)),
        }
    }

    pub(super) fn names(dir: BorrowedFd) -> Result<Vec<String>, Error> {
        let mut found = vec![];
        let mut listing = nix::dir::Dir::openat(dir, ".", DIR, Mode::empty()).map_err(os)?;
        for entry in listing.iter() {
            let entry = entry.map_err(os)?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name != "." && name != ".." {
                found.push(name);
            }
        }
        Ok(found)
    }

    pub(super) fn write(
        at: Where,
        leaf: &str,
        data: Content,
        options: &WriteOptions,
    ) -> Result<bool, Error> {
        let dir: OwnedFd = match at {
            Where::Fd(fd) => fd.try_clone_to_owned()?,
            Where::Path(folder, strict) => {
                let flags = if strict { DIR | OFlag::O_NOFOLLOW } else { DIR };
                match nix::fcntl::open(folder, flags, Mode::empty()) {
                    Ok(fd) => fd,
                    Err(_) if strict && folder.is_symlink() => {
                        return Err(unsafe_path(format!("{} is a symbolic link", name(folder))));
                    }
                    Err(e) => return Err(os(e)),
                }
            }
        };
        let tmp = format!(".{leaf}.{}.{}.tmp", std::process::id(), token(6));
        let result = write_in(dir.as_fd(), leaf, &tmp, data, options);
        match nix::unistd::unlinkat(dir.as_fd(), tmp.as_str(), UnlinkatFlags::NoRemoveDir) {
            Ok(()) | Err(Errno::ENOENT) => {}
            Err(e) if result.is_ok() => return Err(os(e)),
            Err(_) => {}
        }
        result
    }

    fn write_in(
        dir: BorrowedFd,
        leaf: &str,
        tmp: &str,
        data: Content,
        options: &WriteOptions,
    ) -> Result<bool, Error> {
        let existing = stat_at(dir, leaf)?;
        if existing.as_ref().is_some_and(|e| !is_reg(e)) {
            return Err(unsafe_path(format!("{leaf} is not a regular file")));
        }
        for name in names(dir)? {
            let modified = stat_at(dir, &name)
                .ok()
                .flatten()
                .map(|s| UNIX_EPOCH + Duration::from_secs(s.st_mtime.max(0) as u64));
            if orphan(&name, leaf, modified) {
                let _ = nix::unistd::unlinkat(dir, name.as_str(), UnlinkatFlags::NoRemoveDir);
            }
        }
        let (uid, gid) = match (options.owner, &existing) {
            (Some(owner), _) => owner,
            (None, Some(info)) => (info.st_uid, info.st_gid),
            (None, None) => {
                let info = nix::sys::stat::fstat(dir).map_err(os)?;
                (info.st_uid, info.st_gid)
            }
        };
        let flags =
            OFlag::O_WRONLY | OFlag::O_CREAT | OFlag::O_EXCL | OFlag::O_CLOEXEC | OFlag::O_NOFOLLOW;
        let fd = nix::fcntl::openat(dir, tmp, flags, mode(0o600)).map_err(os)?;
        let bits = match (&existing, options.mode) {
            (Some(info), None) => info.st_mode & 0o7777,
            (_, given) => given.filter(|m| *m != 0).unwrap_or(0o644),
        };
        nix::sys::stat::fchmod(&fd, mode(bits)).map_err(os)?;
        if (uid, gid)
            != (
                nix::unistd::geteuid().as_raw(),
                nix::unistd::getegid().as_raw(),
            )
        {
            match nix::unistd::fchown(&fd, Some(Uid::from_raw(uid)), Some(Gid::from_raw(gid))) {
                Ok(()) | Err(Errno::EPERM) => {} // only root can give a file away; a user writes its own anyway
                Err(e) => return Err(os(e)),
            }
        }
        let mut file = File::from(fd);
        copy_into(data, &mut file)?;
        drop(file);
        let mut rename = || nix::fcntl::renameat(dir, tmp, dir, leaf).map_err(os);
        match options.commit {
            Some(commit) => commit(&mut rename)?,
            None => rename()?,
        }
        match nix::unistd::fsync(dir) {
            Ok(()) => Ok(true),
            Err(e) if options.strict_sync => Err(os(e)),
            // the new file is in place and on disk: a failure now would make the caller roll back against it
            Err(_) => Ok(false),
        }
    }

    pub(super) fn read(
        path: &Path,
        folder: &Path,
        leaf: &str,
        strict: bool,
        limit: usize,
    ) -> Result<Vec<u8>, Error> {
        let mut flags = OFlag::O_RDONLY | OFlag::O_CLOEXEC | OFlag::O_NONBLOCK;
        let opened = if strict {
            flags |= OFlag::O_NOFOLLOW;
            let dir = match nix::fcntl::open(folder, DIR | OFlag::O_NOFOLLOW, Mode::empty()) {
                Ok(dir) => dir,
                Err(e) if e != Errno::ENOENT && folder.is_symlink() => {
                    return Err(unsafe_path(format!("{} is a symbolic link", name(folder))));
                }
                Err(e) => return Err(os(e)),
            };
            nix::fcntl::openat(&dir, leaf, flags, Mode::empty())
        } else {
            nix::fcntl::open(path, flags, Mode::empty())
        };
        let fd = match opened {
            Ok(fd) => fd,
            Err(e) if strict && e != Errno::ENOENT && path.is_symlink() => {
                return Err(unsafe_path(format!("{leaf} is a symbolic link"))); // O_NOFOLLOW: ELOOP
            }
            Err(e) => return Err(os(e)),
        };
        if !is_reg(&nix::sys::stat::fstat(&fd).map_err(os)?) {
            return Err(unsafe_path(format!("{leaf} is not a regular file")));
        }
        let mut data = vec![];
        File::from(fd)
            .take(limit as u64 + 1)
            .read_to_end(&mut data)?;
        Ok(data)
    }

    /// Set an existing regular file to `bits` through its descriptor, never through a refused link or blocking.
    pub(super) fn harden(path: &Path, bits: u32, no_links: Option<bool>) -> Result<(), Error> {
        let mut flags = OFlag::O_RDONLY | OFlag::O_CLOEXEC | OFlag::O_NONBLOCK;
        if strict(no_links) {
            flags |= OFlag::O_NOFOLLOW;
        }
        let fd = nix::fcntl::open(path, flags, Mode::empty()).map_err(os)?;
        let info = nix::sys::stat::fstat(&fd).map_err(os)?;
        if is_reg(&info) && info.st_mode & 0o7777 != bits {
            nix::sys::stat::fchmod(&fd, mode(bits)).map_err(os)?;
        }
        Ok(())
    }

    /// A secret store: its folder, file and copy belong to this process's user; the folder is made 0700.
    pub(super) fn private(path: &Path, create: bool) -> Result<(), Error> {
        let full = normalize(path);
        let folder = full.parent().map(Path::to_owned).unwrap_or_default();
        let leaf = full
            .file_name()
            .map(|l| l.to_string_lossy().into_owned())
            .unwrap_or_default();
        if create {
            make_folder(&folder, true, Some(0o700))?;
        }
        let fd = match nix::fcntl::open(&folder, DIR | OFlag::O_NOFOLLOW, Mode::empty()) {
            Ok(fd) => fd,
            Err(Errno::ENOENT) => return Ok(()),
            Err(_) if folder.is_symlink() => {
                return Err(unsafe_path(format!("{} is a symbolic link", name(&folder))));
            }
            Err(e) => return Err(os(e)),
        };
        let uid = nix::unistd::geteuid().as_raw();
        let info = nix::sys::stat::fstat(&fd).map_err(os)?;
        if info.st_uid != uid {
            return Err(unsafe_path(format!(
                "{} belongs to another user",
                name(&folder)
            )));
        }
        for name in [leaf.clone(), format!("{leaf}{LAST_GOOD}")] {
            if stat_at(fd.as_fd(), &name)?.is_some_and(|s| s.st_uid != uid) {
                return Err(unsafe_path(format!("{name} belongs to another user")));
            }
        }
        if info.st_mode & 0o7777 != 0o700 {
            nix::sys::stat::fchmod(&fd, mode(0o700)).map_err(os)?;
        }
        Ok(())
    }

    /// The folder `parts` below `fd` (default /), one component at a time, never through a symlink.
    pub(super) fn open_directory(
        parts: &[&str],
        fd: Option<OwnedFd>,
        create: Option<Create>,
        check: Option<Check>,
    ) -> Result<OwnedFd, Error> {
        let flags = DIR | OFlag::O_NOFOLLOW;
        let mut fd = match fd {
            Some(fd) => fd,
            None => nix::fcntl::open("/", flags, Mode::empty()).map_err(os)?,
        };
        for part in parts {
            let mut owner = None;
            let child = match nix::fcntl::openat(&fd, *part, flags, Mode::empty()) {
                Ok(child) => child,
                Err(Errno::ENOENT) if create.is_some() => {
                    let (bits, uid, gid) = create.expect("checked")(part);
                    nix::sys::stat::mkdirat(&fd, *part, mode(bits)).map_err(os)?;
                    owner = Some((uid, gid));
                    nix::fcntl::openat(&fd, *part, flags, Mode::empty()).map_err(os)?
                }
                Err(e) => return Err(os(e)),
            };
            fd = child;
            if let Some((uid, gid)) = owner {
                nix::unistd::fchown(&fd, Some(Uid::from_raw(uid)), Some(Gid::from_raw(gid)))
                    .map_err(os)?;
            }
            if let Some(check) = check {
                check(fd.as_fd())?;
            }
        }
        Ok(fd)
    }
}

/// The folder `parts` below `fd` (default `/`; taken over), one component at a time, never through a symlink.
/// `create(part)` gives (mode, uid, gid) for a missing one; `check(fd)` vets each (`dk_fs.open_directory`).
#[cfg(unix)]
pub fn open_directory(
    parts: &[&str],
    fd: Option<std::os::fd::OwnedFd>,
    create: Option<Create>,
    check: Option<Check>,
) -> Result<std::os::fd::OwnedFd, Error> {
    unix::open_directory(parts, fd, create, check)
}

/// The content of a regular file, at most `limit` bytes (`Damaged` if larger). Never waits on a FIFO; with
/// `no_links` (default: as root) never follows a symlink. `FileNotFoundError` when there is no file.
pub fn read_bytes(path: &Path, limit: usize, no_links: Option<bool>) -> Result<Vec<u8>, Error> {
    let (folder, leaf, strict) = target(path, no_links)?;
    let full = folder.join(&leaf);
    #[cfg(unix)]
    let data = unix::read(&full, &folder, &leaf, strict, limit)?;
    #[cfg(not(unix))]
    let data = {
        if strict && folder.is_symlink() {
            return Err(unsafe_path(format!("{} is a symbolic link", name(&folder))));
        }
        if strict && std::fs::symlink_metadata(&full)?.file_type().is_symlink() {
            return Err(unsafe_path(format!("{leaf} is a symbolic link")));
        }
        let file = File::open(&full)?;
        if !file.metadata()?.is_file() {
            return Err(unsafe_path(format!("{leaf} is not a regular file")));
        }
        let mut data = vec![];
        file.take(limit as u64 + 1).read_to_end(&mut data)?;
        data
    };
    if data.len() > limit {
        return Err(damaged(format!("{leaf} is larger than {limit} bytes")));
    }
    Ok(data)
}

/// How a JSON store is written: Python's `json.dumps(indent=...)`, its file mode and its folder's.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Format {
    /// `indent=`.
    pub indent: usize,
    /// The file's mode.
    pub mode: u32,
    /// The mode of folders made for it; `None`: the umask's.
    pub folder_mode: Option<u32>,
}

impl Format {
    /// `dk_fs.write_json`: indent 1, 0600, folders 0700.
    pub const DK_FS: Self = Self {
        indent: 1,
        mode: 0o600,
        folder_mode: Some(0o700),
    };
}

impl Default for Format {
    fn default() -> Self {
        Self::DK_FS
    }
}

/// How a JSON store is read and written (`load_json`/`write_json`'s options).
#[derive(Clone, Copy)]
pub struct Json<'a> {
    /// At most this many bytes.
    pub limit: usize,
    /// Refuses content that parses (its error means damaged).
    pub validate: Option<json::Validate<'a>>,
    /// Refuse symlinks; `None`: only as root.
    pub no_links: Option<bool>,
    /// The mode of files a read makes and of an existing file and copy; `None`: the copied file's.
    pub mode: Option<u32>,
    /// An empty file is a first install (Decky's), not damaged.
    pub empty_is_missing: bool,
    /// A store of secrets.
    pub secret: bool,
    /// How it is written.
    pub format: Format,
}

impl Default for Json<'_> {
    fn default() -> Self {
        Self {
            limit: MAX_JSON_BYTES,
            validate: None,
            no_links: None,
            mode: None,
            empty_is_missing: true,
            secret: false,
            format: Format::DK_FS,
        }
    }
}

/// What [`load_json`] found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// The file.
    Ok,
    /// No file (or Decky's empty one) and no copy: the default.
    Missing,
    /// The file was damaged or missing and its good copy was put back.
    Recovered,
    /// Damaged with no good copy, or missing beside a damaged copy: the default, the file left as it is.
    Lost,
}

impl Status {
    /// Python's text for it.
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Ok => "ok",
            Status::Missing => "missing",
            Status::Recovered => "recovered",
            Status::Lost => "lost",
        }
    }
}

/// `dk_fs.Loaded`.
#[derive(Clone, Debug, PartialEq)]
pub struct Loaded {
    /// The store's content, or the default.
    pub value: Value,
    /// What was found.
    pub status: Status,
    /// What happened, naming files only.
    pub detail: String,
    /// The name of the `.corrupt-*` copy of damaged content, or "".
    pub kept: String,
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut text = path.as_os_str().to_owned();
    text.push(suffix);
    PathBuf::from(text)
}

fn basename(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn mode_of(path: &Path) -> Option<u32> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::symlink_metadata(path)
            .ok()
            .map(|m| m.permissions().mode() & 0o7777)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

/// Whether the last-good copy exists; `UnsafePath` when it exists but cannot be used as a file.
fn copy_present(copy: &Path, no_links: Option<bool>) -> Result<bool, Error> {
    let info = match std::fs::symlink_metadata(copy) {
        Ok(info) => info,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    let info = if info.file_type().is_symlink() {
        if strict(no_links) {
            return Err(unsafe_path(format!("{} is a symbolic link", name(copy))));
        }
        match std::fs::metadata(copy) {
            Ok(info) => info,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false), // the next write makes its target
            Err(e) => return Err(e.into()),
        }
    } else {
        info
    };
    if !info.is_file() {
        return Err(unsafe_path(format!("{} is not a regular file", name(copy))));
    }
    Ok(true)
}

fn not_found(e: &Error) -> bool {
    e.errno() == Some(errno::ENOENT)
}

fn is_damaged(e: &Error) -> bool {
    e.name() == json::DAMAGED
}

/// `bytes.strip()` is empty.
fn blank(data: &[u8]) -> bool {
    data.iter().all(|b| b" \t\n\r\x0b\x0c".contains(b))
}

/// `%Y%m%dT%H%M%SZ` of now, then 6 hex digits.
fn stamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let (days, rest) = (secs.div_euclid(86400), secs.rem_euclid(86400));
    // civil from days (H. Hinnant)
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    let (h, m, s) = (rest / 3600, rest / 60 % 60, rest % 60);
    format!(
        "{year:04}{month:02}{day:02}T{h:02}{m:02}{s:02}Z-{}",
        token(3)
    )
}

/// `Loaded(value, status, detail, kept)` of a store (see the module's guarantees). An I/O error (EACCES, EIO,
/// `UnsafePath`...) is returned and nothing is touched: the problem may pass, the content may be fine.
pub fn load_json(path: &Path, default: Value, options: &Json) -> Result<Loaded, Error> {
    let mut options = *options;
    if options.secret {
        options.mode = Some(0o600);
        options.no_links = Some(true);
        #[cfg(unix)]
        unix::private(path, false)?;
    }
    let Json {
        limit,
        validate,
        no_links,
        mode,
        ..
    } = options;
    let copy = with_suffix(path, LAST_GOOD);
    let base = basename(path);
    let (raw, mut problem) = match read_bytes(path, limit, no_links) {
        Ok(raw) => (Some(raw), None),
        Err(e) if not_found(&e) => (None, Some("missing".to_owned())),
        Err(e) if is_damaged(&e) => (None, Some(format!("{base}: {}", e.message()))),
        Err(e) => return Err(e),
    };
    match &raw {
        Some(data) if !blank(data) => match json::parse(data, validate) {
            Err(e) => problem = Some(format!("{base}: {}", e.message())),
            Ok(value) => {
                let present = copy_present(&copy, no_links)?;
                #[cfg(unix)]
                if let Some(mode) = mode {
                    for target in [Some(path), present.then_some(copy.as_path())]
                        .into_iter()
                        .flatten()
                    {
                        let _ = unix::harden(target, mode, no_links); // the content is fine; the next read tries again
                    }
                }
                if !present {
                    // an inherited file gets its good copy at once, not only after the first change
                    let options = WriteOptions {
                        mode: mode.or_else(|| mode_of(path)),
                        no_links,
                        ..Default::default()
                    };
                    let _ = write_atomic(&copy, Content::Bytes(data), &options);
                }
                return Ok(Loaded {
                    value,
                    status: Status::Ok,
                    detail: String::new(),
                    kept: String::new(),
                });
            }
        },
        Some(_) if options.empty_is_missing => problem = Some("missing".into()),
        Some(_) => problem = Some(format!("{base}: the file is empty")),
        None => {}
    }
    let problem = problem.expect("set above");
    let (good, copy_problem, copy_damaged) = match read_bytes(&copy, limit, no_links) {
        Ok(data) => match json::parse(&data, validate) {
            Ok(value) => (Some((data, value)), String::new(), false),
            Err(e) => (None, format!("last-good copy: {}", e.message()), true),
        },
        Err(e) if not_found(&e) => (None, "no last-good copy".to_owned(), false),
        Err(e) if is_damaged(&e) => (None, format!("last-good copy: {}", e.message()), true),
        Err(e) => return Err(e),
    };
    let missing = problem == "missing";
    if good.is_none() && missing && !copy_damaged {
        return Ok(Loaded {
            value: default,
            status: Status::Missing,
            detail: String::new(),
            kept: String::new(),
        });
    }
    if good.is_none() && missing {
        let detail = format!("the file was missing; {copy_problem}"); // the damaged copy stays as it is
        return Ok(Loaded {
            value: default,
            status: Status::Lost,
            detail,
            kept: String::new(),
        });
    }
    // the damaged bytes are saved first: the caller's next write replaces the file
    let kept = match &raw {
        Some(data) if !blank(data) && !options.secret => keep_damaged(path, data, no_links)?,
        _ => String::new(),
    };
    let note = if kept.is_empty() {
        String::new()
    } else {
        format!(" (kept as {kept})")
    };
    let Some((data, value)) = good else {
        let detail = format!("{problem}; {copy_problem}{note}");
        return Ok(Loaded {
            value: default,
            status: Status::Lost,
            detail,
            kept,
        });
    };
    let detail = format!(
        "{}{note}",
        if missing {
            "the file was missing"
        } else {
            &problem
        }
    );
    let exists = std::fs::symlink_metadata(path).is_ok();
    let restored = mode.or_else(|| if exists { None } else { mode_of(&copy) });
    let options = WriteOptions {
        mode: restored,
        no_links,
        ..Default::default()
    };
    write_atomic(path, Content::Bytes(&data), &options)?; // one atomic step: never a moment without the file
    Ok(Loaded {
        value,
        status: Status::Recovered,
        detail,
        kept,
    })
}

/// The name of a `<file>.corrupt-<time>` copy holding `raw`: an existing one with the same bytes, else a new one.
fn keep_damaged(path: &Path, raw: &[u8], no_links: Option<bool>) -> Result<String, Error> {
    let folder = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let prefix = format!("{}.corrupt-", basename(path));
    let mut names: Vec<String> = std::fs::read_dir(folder)?
        .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
        .filter(|n| n.starts_with(&prefix))
        .collect();
    names.sort();
    for name in names {
        if read_bytes(&folder.join(&name), raw.len(), no_links).is_ok_and(|data| data == raw) {
            return Ok(name); // a restart reads the same damaged file again: one copy is enough
        }
    }
    let aside = with_suffix(path, &format!(".corrupt-{}", stamp()));
    write_atomic(
        &aside,
        Content::Bytes(raw),
        &WriteOptions {
            mode: Some(0o600),
            no_links,
            ..Default::default()
        },
    )?;
    Ok(basename(&aside))
}

/// `load_json(...).value`: the file, its last-good copy, or `default`.
pub fn read_json(path: &Path, default: Value, options: &Json) -> Result<Value, Error> {
    Ok(load_json(path, default, options)?.value)
}

/// Write `value` as JSON in `options.format`, then its last-good copy. Refuses anything [`load_json`] would refuse.
/// `true` when the copy was refreshed too; `UnsafePath`, before any write, when the copy cannot be used as a file.
pub fn write_json(path: &Path, value: &Value, options: &Json) -> Result<bool, Error> {
    let Format {
        indent,
        mut mode,
        mut folder_mode,
    } = options.format;
    let mut no_links = options.no_links;
    if options.secret {
        (mode, folder_mode, no_links) = (0o600, Some(0o700), Some(true));
    }
    json::check_depth(value)?;
    let data = format!("{}\n", json::dumps(value, Some(indent))).into_bytes();
    if data.len() > options.limit {
        let message = format!(
            "{} would be larger than {} bytes",
            basename(path),
            options.limit
        );
        return Err(Error::new("ValueError", message));
    }
    json::parse(&data, options.validate)?; // never write what cannot be read
    #[cfg(unix)]
    if options.secret {
        unix::private(path, true)?;
    }
    let copy = with_suffix(path, LAST_GOOD);
    copy_present(&copy, no_links)?;
    let write = WriteOptions {
        mode: Some(mode),
        no_links,
        folder_mode,
        ..Default::default()
    };
    write_atomic(path, Content::Bytes(&data), &write)?;
    let write = WriteOptions {
        folder_mode: None,
        ..write
    };
    match write_atomic(&copy, Content::Bytes(&data), &write) {
        Ok(_) => Ok(true),
        Err(e) if e.is_os() => Ok(false), // the change is on disk; the copy is refreshed by the next read or write
        Err(e) => Err(e),
    }
}

/// Delete the store and its last-good copy (the copy first). Damaged copies stay, unless `secret`: then they and
/// temp files of killed writes go too.
pub fn remove_json(path: &Path, secret: bool) -> Result<(), Error> {
    for candidate in [with_suffix(path, LAST_GOOD), path.to_owned()] {
        match std::fs::remove_file(&candidate) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    if !secret {
        return Ok(());
    }
    let full = normalize(path);
    let (folder, leaf) = (
        full.parent().map(Path::to_owned).unwrap_or_default(),
        basename(&full),
    );
    let entries = match std::fs::read_dir(&folder) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let temp = name.starts_with(&format!(".{leaf}.")) && name.ends_with(".tmp");
        if name.starts_with(&format!("{leaf}.corrupt-")) || temp {
            match std::fs::remove_file(folder.join(&name)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
