// SPDX-License-Identifier: BSD-3-Clause
// Shared from DeckyKit (shared/rust/dk): change it there, then `kit sync`.

//! System calls the standard library has no safe interface for. This is the only `unsafe` code of DeckyKit's Rust
//! (2f design, question 6): one reviewed block per call, each with a test, and a safe function around it.
//!
//! - [`amdgpu_info`]: `DRM_IOCTL_AMDGPU_INFO` on a render node, the query RADV (and FSR4Injector 1.x in Python)
//!   makes to read the GPU's family and revision. It only reads; nothing is written to the GPU.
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

#[cfg(test)]
mod tests {
    use super::*;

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
