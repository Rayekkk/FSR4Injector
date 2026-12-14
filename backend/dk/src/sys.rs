// SPDX-License-Identifier: BSD-3-Clause
// Shared from DeckyKit (shared/rust/dk): change it there, then `kit sync`.

//! System calls the standard library has no safe interface for. This is the only `unsafe` code of DeckyKit's Rust
//! (2f design, question 6): one reviewed block per call, each with a test, and a safe function around it.
//!
//! - [`amdgpu_info`]: `DRM_IOCTL_AMDGPU_INFO` on a render node, the query RADV (and FSR4Injector 1.x in Python)
//!   makes to read the GPU's family and revision. It only reads; nothing is written to the GPU.
//!
//! - [`die_with_plugin`]: `PR_SET_PDEATHSIG` before a child's exec (`dk_process.spawn`), so a long-lived child (DeckyEQ's
//!   PipeWire filter and its event monitor) gets SIGTERM when the plugin ends, even when it is killed outright.
//!
//! Deliberately not here yet (each comes with its first plugin): mmap (LegionGo2Companion's LED).

use std::path::Path;

use crate::Error;

/// `DRM_IOW(DRM_COMMAND_BASE + DRM_AMDGPU_INFO, struct drm_amdgpu_info)`, the struct being 32 bytes.
pub const DRM_IOCTL_AMDGPU_INFO: u32 =
    (1 << 30) | (32 << 16) | ((b'd' as u32) << 8) | (0x40 + 0x05);
/// `AMDGPU_INFO_DEV_INFO`: `struct drm_amdgpu_info_device`.
pub const AMDGPU_INFO_DEV_INFO: u32 = 0x16;

/// Ask the amdgpu driver behind `node` (`/dev/dri/renderD*`, opened read-write as Python did) the query `query`;
/// it writes at most `out.len()` bytes of its answer into `out`. An `OSError` like Python's `fcntl.ioctl` raises
/// when the node cannot be opened or is no amdgpu device (`ENOTTY` for a plain file).
#[cfg(target_os = "linux")]
pub fn amdgpu_info(node: &Path, query: u32, out: &mut [u8]) -> Result<(), Error> {
    use std::os::fd::AsRawFd;

    /// `struct drm_amdgpu_info`: where the answer goes, its size, the query, then the query's own fields (none
    /// for the queries asked here).
    #[repr(C)]
    struct Request {
        pointer: u64,
        size: u32,
        query: u32,
        rest: [u8; 16],
    }
    const _: () = assert!(std::mem::size_of::<Request>() == 32);

    let size =
        u32::try_from(out.len()).map_err(|_| Error::new("ValueError", "answer too large"))?;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(node)?; // O_CLOEXEC is the standard library's default
    let request = Request {
        pointer: out.as_mut_ptr() as u64,
        size,
        query,
        rest: [0; 16],
    };
    // SAFETY: `request` is the 32-byte struct the ioctl's number names, alive for the call; the driver reads it and
    // writes at most `size` bytes to `pointer`, which is `out`, borrowed mutably for the whole call; the descriptor
    // is open until `file` drops after it.
    #[allow(unsafe_code)]
    let done = unsafe {
        nix::libc::ioctl(
            file.as_raw_fd(),
            DRM_IOCTL_AMDGPU_INFO as _,
            &raw const request,
        )
    };
    if done == -1 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}

/// Only Linux has amdgpu: Python's `import fcntl` failed elsewhere.
#[cfg(not(target_os = "linux"))]
pub fn amdgpu_info(_node: &Path, _query: u32, _out: &mut [u8]) -> Result<(), Error> {
    Err(Error::new("ImportError", "No module named 'fcntl'"))
}

/// The child `command` starts gets SIGTERM when the thread that starts it ends (Linux's parent-death signal is per
/// thread): start it from the plugin's event loop (drl-plugin's one thread), never from `spawn_blocking`. When the plugin
/// is already gone by the child's exec, the child does not start (`ESRCH`). Elsewhere nothing is set.
pub fn die_with_plugin(command: &mut tokio::process::Command) {
    #[cfg(target_os = "linux")]
    {
        let parent = nix::unistd::getpid();
        // SAFETY: the closure runs in the forked child before exec and only makes two system calls (prctl, getppid),
        // both async-signal-safe; it allocates nothing (an errno becomes an io::Error without a heap) and touches no
        // lock or memory of the parent.
        #[allow(unsafe_code)]
        unsafe {
            command.pre_exec(move || {
                nix::sys::prctl::set_pdeathsig(nix::sys::signal::Signal::SIGTERM)
                    .map_err(|e| std::io::Error::from_raw_os_error(e as i32))?;
                if nix::unistd::getppid() != parent {
                    return Err(std::io::Error::from_raw_os_error(nix::libc::ESRCH));
                }
                Ok(())
            });
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = command;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(target_os = "linux")]
    fn a_child_tied_to_the_plugin_gets_sigterm_when_its_thread_ends() {
        use std::io::Read;
        let dir = crate::TempDir::new();
        let pid_file = dir.join("pid");
        let script = format!("echo $$ > {}; exec sleep 30", pid_file.display());
        let written = pid_file.clone();
        // the child is started from a thread that then ends: its parent-death signal fires
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(async {
                let mut command = tokio::process::Command::new("/bin/sh");
                command.args(["-c", &script]);
                die_with_plugin(&mut command);
                let child = command.spawn().unwrap();
                std::mem::forget(child); // not killed on drop: only the signal may end it
                for _ in 0..200 {
                    if std::fs::metadata(&written).is_ok_and(|m| m.len() > 0) {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
            });
        })
        .join()
        .unwrap();
        let mut text = String::new();
        std::fs::File::open(&pid_file)
            .unwrap()
            .read_to_string(&mut text)
            .unwrap();
        let pid: i32 = text.trim().parse().unwrap();
        let mut gone = false;
        for _ in 0..300 {
            // it was our child: once dead it is a zombie until we reap it, or reaped already
            let state = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
            if state.is_empty()
                || state
                    .rsplit(')')
                    .next()
                    .is_some_and(|s| s.trim_start().starts_with('Z'))
            {
                gone = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let _ = nix::sys::wait::waitpid(nix::unistd::Pid::from_raw(pid), None);
        assert!(gone, "the child outlived the thread that started it");
    }

    #[test]
    fn the_request_number_is_the_kernels() {
        assert_eq!(DRM_IOCTL_AMDGPU_INFO, 0x4020_6445);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn a_file_that_is_no_gpu_is_refused_like_in_python() {
        let dir = crate::TempDir::new();
        let plain = dir.join("renderD128");
        std::fs::write(&plain, b"").unwrap();
        let mut out = [0u8; 256];
        let e = amdgpu_info(&plain, AMDGPU_INFO_DEV_INFO, &mut out).unwrap_err();
        assert_eq!(
            (e.name(), e.message()),
            ("OSError", "[Errno 25] Inappropriate ioctl for device")
        );
        assert_eq!(out, [0; 256], "nothing was written");
        let e = amdgpu_info(&dir.join("gone"), AMDGPU_INFO_DEV_INFO, &mut out).unwrap_err();
        assert_eq!(e.name(), "FileNotFoundError");
    }
}
