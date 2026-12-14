// SPDX-License-Identifier: BSD-3-Clause
// Shared from DeckyKit (shared/rust/dk): change it there, then `kit sync`.

//! DeckyKit's shared backend code for Rayek's plugins whose backend is in Rust: a port of `shared/backend/dk_*.py`,
//! answer for answer, so a plugin ported from Python gives the panel the same answers and leaves the same files.
//!
//! - [`rpc`]: the RPC contract D2 (`dk_rpc`): `ok`/`fail`, calls wait for the plugin's start, errors never reach the
//!   panel except refusals written for users.
//! - [`args`]: a method's arguments with their defaults, refused like Python's `TypeError`.
//! - [`fs`]: atomic writes, JSON stores with `.last-good` and `.corrupt-*` copies (`dk_fs`).
//! - [`json`]: strict JSON reading and writing byte for byte as Python's `json` module writes it.
//! - [`process`]: other programs with the system's libraries and a timeout (`dk_process`).
//! - [`net`]: HTTPS with verified TLS, bounded in size and time (`dk_net`), and plain requests.
//! - [`update`]: the plugin's own update from GitHub to the user's Downloads (`dk_update`).
//! - [`sys`]: system calls without a safe interface (an amdgpu query), the only `unsafe` code here.
//!
//! Every error is an [`Error`] named like the exception Python raises in the same place, so a refusal and an
//! unexpected error read the same in the panel and in the log.

pub mod args;
mod errno;
pub mod fs;
pub mod json;
pub mod net;
pub mod process;
pub mod rpc;
pub mod sys;
pub mod update;

use std::borrow::Cow;
use std::fmt;

pub use errno::{python_name, strerror};
pub use serde_json::{Map, Value, json};

/// An error as Python would raise it: its exception class, its text and, for an `OSError`, its errno.
#[derive(Clone, Debug, PartialEq)]
pub struct Error(Box<Inner>);

#[derive(Clone, Debug, PartialEq)]
struct Inner {
    name: Cow<'static, str>,
    message: String,
    errno: Option<i32>,
    refusal: bool,
    extra: Map<String, Value>,
}

impl Error {
    /// An exception of class `name` (`"TypeError"`, `"ValueError"`, the plugin's own) with `str(e)` = `message`.
    pub fn new(name: impl Into<Cow<'static, str>>, message: impl Into<String>) -> Self {
        Self(Box::new(Inner {
            name: name.into(),
            message: message.into(),
            errno: None,
            refusal: false,
            extra: Map::new(),
        }))
    }

    /// A refusal written for users (`dk_rpc.boundary(shown=...)`): the panel shows its text as it is.
    pub fn refusal(message: impl Into<String>) -> Self {
        Self::new("RuntimeError", message).into_refusal()
    }

    /// An `OSError` with this errno, as the system raises it: its class follows the errno (PEP 3151).
    pub fn os(errno: Option<i32>, detail: &str) -> Self {
        let message = match errno {
            Some(n) if detail.is_empty() => format!("[Errno {n}] {}", strerror(n)),
            Some(n) => format!("[Errno {n}] {}: {detail}", strerror(n)),
            None => detail.to_owned(),
        };
        let mut error = Self::new(python_name(errno), message);
        error.0.errno = errno;
        error
    }

    /// This error, answered to the panel as a refusal (its type is among the boundary's `shown` ones).
    pub fn into_refusal(mut self) -> Self {
        self.0.refusal = true;
        self
    }

    /// A field the refusal's answer carries beside `error` (`dk_rpc.boundary(extra=...)`); `ok`, `error` and
    /// `state` are never replaced.
    pub fn with(mut self, key: &str, value: impl Into<Value>) -> Self {
        self.0.extra.insert(key.to_owned(), value.into());
        self
    }

    /// The exception's class, as `type(e).__name__`.
    pub fn name(&self) -> &str {
        &self.0.name
    }

    /// `str(e)`.
    pub fn message(&self) -> &str {
        &self.0.message
    }

    /// An `OSError`'s errno.
    pub fn errno(&self) -> Option<i32> {
        self.0.errno
    }

    /// Whether the panel shows this error's text.
    pub fn is_refusal(&self) -> bool {
        self.0.refusal
    }

    /// The refusal's extra fields.
    pub fn extra(&self) -> &Map<String, Value> {
        &self.0.extra
    }

    /// The text for users (`dk_fs.shown`): an `OSError` names its full path, so only its description (glibc's
    /// strerror, else its class); `UnsafePath` names no folder above its file, so it stays; anything else as it is.
    pub fn shown(&self) -> String {
        if self.is_os() && self.name() != fs::UNSAFE_PATH {
            return match self.errno() {
                Some(n) => strerror(n),
                None => self.name().to_owned(),
            };
        }
        self.message().to_owned()
    }

    /// Whether Python would raise this as an `OSError` (or a subclass: `UnsafePath`, `FileNotFoundError`...).
    pub fn is_os(&self) -> bool {
        let name = self.name();
        self.errno().is_some()
            || name == fs::UNSAFE_PATH
            || name == "OSError"
            || python_name_is_os(name)
    }
}

fn python_name_is_os(name: &str) -> bool {
    (1..=133).any(|n| python_name(Some(n)) == name)
}

impl fmt::Display for Error {
    /// As the last line of Python's traceback: `FileNotFoundError: [Errno 2] No such file or directory`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.message().is_empty() {
            return f.write_str(self.name());
        }
        write!(f, "{}: {}", self.name(), self.message())
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        // an error of ours wrapped in io::Error (a file object's read) comes back as it was
        if error.get_ref().is_some_and(|inner| inner.is::<Error>()) {
            return *error
                .into_inner()
                .and_then(|inner| inner.downcast::<Error>().ok())
                .expect("checked above");
        }
        match errno::errno_of(&error) {
            Some(n) => Self::os(Some(n), ""),
            None => Self::os(None, &error.to_string()),
        }
    }
}

impl From<Error> for std::io::Error {
    fn from(error: Error) -> Self {
        std::io::Error::other(error)
    }
}

/// A folder of its own for each test, removed afterwards.
#[cfg(test)]
pub(crate) struct TempDir(pub std::path::PathBuf);

#[cfg(test)]
impl TempDir {
    pub(crate) fn new() -> Self {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let n = COUNT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("dk-test-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    pub(crate) fn join(&self, name: &str) -> std::path::PathBuf {
        self.0.join(name)
    }
}

#[cfg(test)]
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `Result` with an [`Error`].
pub type Result<T, E = Error> = std::result::Result<T, E>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn os_errors_are_named_and_shown_like_pythons() {
        let e = Error::from(std::io::Error::from(std::io::ErrorKind::NotFound));
        assert_eq!(e.name(), "FileNotFoundError");
        assert_eq!(e.shown(), "No such file or directory");
        assert_eq!(
            e.to_string(),
            "FileNotFoundError: [Errno 2] No such file or directory"
        );
        let e = Error::os(Some(5), "'/home/deck/x'");
        assert_eq!(
            (e.name(), e.shown().as_str()),
            ("OSError", "Input/output error")
        );
        assert_eq!(Error::new("ValueError", "bad").shown(), "bad");
        let e = Error::from(std::io::Error::other("odd"));
        assert_eq!((e.name(), e.shown().as_str()), ("OSError", "OSError"));
    }

    #[test]
    fn an_error_survives_a_trip_through_io() {
        let e = Error::new("Damaged", "x");
        assert_eq!(Error::from(std::io::Error::from(e.clone())), e);
    }
}
