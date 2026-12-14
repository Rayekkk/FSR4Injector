// SPDX-License-Identifier: BSD-3-Clause
//! What errno values mean, as glibc words them (Python's `os.strerror` on SteamOS); musl words some differently.

/// `strerror` of glibc for errno 0..133 (generated with `python3.14 -c "import os; os.strerror(n)"` on glibc).
pub(crate) const STRERROR: [&str; 134] = [
    "Success",
    "Operation not permitted",
    "No such file or directory",
    "No such process",
    "Interrupted system call",
    "Input/output error",
    "No such device or address",
    "Argument list too long",
    "Exec format error",
    "Bad file descriptor",
    "No child processes",
    "Resource temporarily unavailable",
    "Cannot allocate memory",
    "Permission denied",
    "Bad address",
    "Block device required",
    "Device or resource busy",
    "File exists",
    "Invalid cross-device link",
    "No such device",
    "Not a directory",
    "Is a directory",
    "Invalid argument",
    "Too many open files in system",
    "Too many open files",
    "Inappropriate ioctl for device",
    "Text file busy",
    "File too large",
    "No space left on device",
    "Illegal seek",
    "Read-only file system",
    "Too many links",
    "Broken pipe",
    "Numerical argument out of domain",
    "Numerical result out of range",
    "Resource deadlock avoided",
    "File name too long",
    "No locks available",
    "Function not implemented",
    "Directory not empty",
    "Too many levels of symbolic links",
    "Unknown error 41",
    "No message of desired type",
    "Identifier removed",
    "Channel number out of range",
    "Level 2 not synchronized",
    "Level 3 halted",
    "Level 3 reset",
    "Link number out of range",
    "Protocol driver not attached",
    "No CSI structure available",
    "Level 2 halted",
    "Invalid exchange",
    "Invalid request descriptor",
    "Exchange full",
    "No anode",
    "Invalid request code",
    "Invalid slot",
    "Unknown error 58",
    "Bad font file format",
    "Device not a stream",
    "No data available",
    "Timer expired",
    "Out of streams resources",
    "Machine is not on the network",
    "Package not installed",
    "Object is remote",
    "Link has been severed",
    "Advertise error",
    "Srmount error",
    "Communication error on send",
    "Protocol error",
    "Multihop attempted",
    "RFS specific error",
    "Bad message",
    "Value too large for defined data type",
    "Name not unique on network",
    "File descriptor in bad state",
    "Remote address changed",
    "Can not access a needed shared library",
    "Accessing a corrupted shared library",
    ".lib section in a.out corrupted",
    "Attempting to link in too many shared libraries",
    "Cannot exec a shared library directly",
    "Invalid or incomplete multibyte or wide character",
    "Interrupted system call should be restarted",
    "Streams pipe error",
    "Too many users",
    "Socket operation on non-socket",
    "Destination address required",
    "Message too long",
    "Protocol wrong type for socket",
    "Protocol not available",
    "Protocol not supported",
    "Socket type not supported",
    "Operation not supported",
    "Protocol family not supported",
    "Address family not supported by protocol",
    "Address already in use",
    "Cannot assign requested address",
    "Network is down",
    "Network is unreachable",
    "Network dropped connection on reset",
    "Software caused connection abort",
    "Connection reset by peer",
    "No buffer space available",
    "Transport endpoint is already connected",
    "Transport endpoint is not connected",
    "Cannot send after transport endpoint shutdown",
    "Too many references: cannot splice",
    "Connection timed out",
    "Connection refused",
    "Host is down",
    "No route to host",
    "Operation already in progress",
    "Operation now in progress",
    "Stale file handle",
    "Structure needs cleaning",
    "Not a XENIX named type file",
    "No XENIX semaphores available",
    "Is a named type file",
    "Remote I/O error",
    "Disk quota exceeded",
    "No medium found",
    "Wrong medium type",
    "Operation canceled",
    "Required key not available",
    "Key has expired",
    "Key has been revoked",
    "Key was rejected by service",
    "Owner died",
    "State not recoverable",
    "Operation not possible due to RF-kill",
    "Memory page has hardware error",
];

pub(crate) const ENOENT: i32 = 2;
pub(crate) const EACCES: i32 = 13;
pub(crate) const EEXIST: i32 = 17;

/// glibc's text for an errno, as Python's `OSError.strerror` has it.
pub fn strerror(errno: i32) -> String {
    match usize::try_from(errno).ok().and_then(|n| STRERROR.get(n)) {
        Some(text) => (*text).to_owned(),
        None => format!("Unknown error {errno}"),
    }
}

/// The class Python raises for an `OSError` with this errno (PEP 3151).
pub fn python_name(errno: Option<i32>) -> &'static str {
    match errno {
        Some(2) => "FileNotFoundError",
        Some(17) => "FileExistsError",
        Some(1 | 13) => "PermissionError",
        Some(21) => "IsADirectoryError",
        Some(20) => "NotADirectoryError",
        Some(4) => "InterruptedError",
        Some(10) => "ChildProcessError",
        Some(11 | 114 | 115) => "BlockingIOError",
        Some(111) => "ConnectionRefusedError",
        Some(104) => "ConnectionResetError",
        Some(103) => "ConnectionAbortedError",
        Some(32 | 108) => "BrokenPipeError",
        Some(110) => "TimeoutError",
        Some(3) => "ProcessLookupError",
        _ => "OSError",
    }
}

/// The Linux errno of an I/O error. On Windows (a development host) the closest one by kind.
pub fn errno_of(error: &std::io::Error) -> Option<i32> {
    #[cfg(unix)]
    if let Some(code) = error.raw_os_error() {
        return Some(code);
    }
    use std::io::ErrorKind as K;
    Some(match error.kind() {
        K::NotFound => ENOENT,
        K::PermissionDenied => EACCES,
        K::AlreadyExists => EEXIST,
        K::IsADirectory => 21,
        K::NotADirectory => 20,
        K::DirectoryNotEmpty => 39,
        K::Interrupted => 4,
        K::WouldBlock => 11,
        K::ConnectionRefused => 111,
        K::ConnectionReset => 104,
        K::ConnectionAborted => 103,
        K::BrokenPipe => 32,
        K::TimedOut => 110,
        K::StorageFull => 28,
        K::ReadOnlyFilesystem => 30,
        K::CrossesDevices => 18,
        K::InvalidInput => 22,
        K::InvalidFilename => 36,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts_are_glibcs() {
        assert_eq!(strerror(5), "Input/output error"); // musl: "I/O error"
        assert_eq!(strerror(2), "No such file or directory");
        assert_eq!(strerror(28), "No space left on device");
        assert_eq!(strerror(999), "Unknown error 999");
        assert_eq!(python_name(Some(13)), "PermissionError");
        assert_eq!(python_name(None), "OSError");
    }
}
