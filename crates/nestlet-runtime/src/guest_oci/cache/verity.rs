//! Linux fs-verity sealing for cached disks.
//!
//! The kernel hashes the file once when sealing and then verifies every read, so
//! a later lookup reads one digest instead of rehashing the whole disk.

use std::{fs::File, io};

use rustix::{
    io::Errno,
    ioctl::{Direction, Opcode, Setter, Updater, ioctl, opcode},
};

const SHA256: u32 = 1;
const DIGEST_LEN: usize = 32;
const BLOCK_SIZE: u32 = 4096;

/// `struct fsverity_enable_arg` from `<linux/fsverity.h>`.
#[repr(C)]
struct Enable {
    version: u32,
    hash_algorithm: u32,
    block_size: u32,
    salt_size: u32,
    salt_ptr: u64,
    sig_size: u32,
    reserved1: u32,
    sig_ptr: u64,
    reserved2: [u64; 11],
}

/// `struct fsverity_digest` followed by room for the digest.
#[repr(C)]
struct Measure {
    algorithm: u16,
    size: u16,
    digest: [u8; DIGEST_LEN],
}

const ENABLE: Opcode = opcode::write::<Enable>(b'f', 133);
// The kernel's `_IOWR` size is the four-byte header; the digest follows it.
const MEASURE: Opcode = opcode::from_components(Direction::ReadWrite, b'f', 134, 4);

/// Seal a file that is not open for writing and return whether the kernel did.
///
/// The caller must have write permission on the file and must restore a
/// read-only mode afterwards. `Ok(false)` means the file system lacks
/// fs-verity support, so the caller must keep verifying content by hashing.
pub(super) fn enable(file: &File) -> io::Result<bool> {
    #[cfg(test)]
    if disabled::get() {
        return Ok(false);
    }
    let arg = Enable {
        version: 1,
        hash_algorithm: SHA256,
        block_size: BLOCK_SIZE,
        salt_size: 0,
        salt_ptr: 0,
        sig_size: 0,
        reserved1: 0,
        sig_ptr: 0,
        reserved2: [0; 11],
    };
    // SAFETY: `ENABLE` is FS_IOC_ENABLE_VERITY and `Enable` is its argument.
    match unsafe { ioctl(file, Setter::<ENABLE, Enable>::new(arg)) } {
        Ok(()) => Ok(true),
        Err(Errno::EXIST) => Ok(true),
        Err(Errno::OPNOTSUPP | Errno::NOTTY) => Ok(false),
        Err(error) => Err(error.into()),
    }
}

/// Read the kernel's verified SHA-256 root digest, or `None` when the file is
/// not sealed or the file system cannot seal files.
pub(super) fn measure(file: &File) -> io::Result<Option<[u8; DIGEST_LEN]>> {
    #[cfg(test)]
    if disabled::get() {
        return Ok(None);
    }
    let mut out = Measure {
        algorithm: 0,
        size: DIGEST_LEN as u16,
        digest: [0; DIGEST_LEN],
    };
    // SAFETY: `MEASURE` is FS_IOC_MEASURE_VERITY; `Measure` starts with the
    // header the kernel reads and has room for the declared digest size.
    match unsafe { ioctl(file, Updater::<MEASURE, Measure>::new(&mut out)) } {
        Ok(()) if u32::from(out.algorithm) == SHA256 && usize::from(out.size) == DIGEST_LEN => {
            Ok(Some(out.digest))
        }
        Ok(()) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unsupported fs-verity digest",
        )),
        Err(Errno::NODATA | Errno::OPNOTSUPP | Errno::NOTTY) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// Test switch that makes this thread see a file system without fs-verity, to
/// exercise the path that other hosts always take.
#[cfg(test)]
pub(super) mod disabled {
    use std::cell::Cell;

    thread_local!(static DISABLED: Cell<bool> = const { Cell::new(false) });

    pub(super) fn get() -> bool {
        DISABLED.with(Cell::get)
    }

    pub(crate) struct Guard;

    impl Guard {
        pub(crate) fn new() -> Self {
            DISABLED.with(|flag| flag.set(true));
            Self
        }
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            DISABLED.with(|flag| flag.set(false));
        }
    }
}
