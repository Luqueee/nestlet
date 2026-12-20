//! A virtio-fs mount beneath a root directory, made from inside the agent.
//!
//! The destination is resolved one directory at a time with
//! `openat2(RESOLVE_BENEATH | RESOLVE_NO_MAGICLINKS)` from a descriptor of the root, creating
//! what is missing, so an absolute link, a `..` or a magic link that leaves the root fails. The
//! mount is then made on `/proc/self/fd/<fd>` of the directory that resolution reached: a path
//! that is renamed or replaced meanwhile cannot redirect it. Nothing here runs a program.

use std::ffi::CString;
use std::io;
use std::os::fd::{AsRawFd, OwnedFd};

use nestlet_protocol::v3::ProcessRoot;

use super::files::{open_at, root_fd};

const MAX_PATH: usize = 4096;

fn invalid(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

/// The components of an absolute, canonical path: no `.`, `..`, empty part, trailing slash or
/// NUL, and not the root itself.
fn components(path: &str) -> io::Result<Vec<&str>> {
    let rest = path
        .strip_prefix('/')
        .filter(|_| path.len() <= MAX_PATH && !path.contains('\0'))
        .ok_or_else(|| {
            invalid("the path must be absolute, at most 4096 bytes and free of NUL".into())
        })?;
    let parts: Vec<&str> = rest.split('/').collect();
    if parts
        .iter()
        .any(|part| part.is_empty() || *part == "." || *part == "..")
    {
        return Err(invalid(
            "the path must be normalized and name a directory beneath the root".into(),
        ));
    }
    Ok(parts)
}

/// A virtio-fs tag as the host sends it: 1 to 36 bytes, graphic ASCII, no comma.
fn check_tag(tag: &str) -> io::Result<()> {
    if (1..=36).contains(&tag.len()) && tag.bytes().all(|b| b.is_ascii_graphic() && b != b',') {
        Ok(())
    } else {
        Err(invalid(format!("invalid filesystem tag {tag:?}")))
    }
}

fn directory(parent: &OwnedFd, name: &std::ffi::CStr) -> io::Result<OwnedFd> {
    open_at(parent, name, libc::O_PATH | libc::O_DIRECTORY, 0)
}

/// A descriptor of the directory `path` names beneath `root`, creating the missing ones (0755).
pub(super) fn directory_in(root: &OwnedFd, path: &str) -> io::Result<OwnedFd> {
    let mut current = directory(root, c".")?;
    for part in components(path)? {
        let name = CString::new(part).expect("a component has no NUL");
        current = match directory(&current, &name) {
            Ok(fd) => fd,
            Err(error) if error.raw_os_error() == Some(libc::ENOENT) => {
                let made = unsafe { libc::mkdirat(current.as_raw_fd(), name.as_ptr(), 0o755) };
                let error = io::Error::last_os_error();
                // Another writer may have made it first; what is there is resolved again.
                if made != 0 && error.raw_os_error() != Some(libc::EEXIST) {
                    return Err(error);
                }
                directory(&current, &name)?
            }
            Err(error) => return Err(error),
        };
    }
    Ok(current)
}

fn magic_link(fd: &OwnedFd) -> CString {
    CString::new(format!("/proc/self/fd/{}", fd.as_raw_fd())).expect("digits")
}

fn is_fuse(fd: &OwnedFd) -> io::Result<bool> {
    let mut stat = std::mem::MaybeUninit::<libc::statfs>::uninit();
    if unsafe { libc::fstatfs(fd.as_raw_fd(), stat.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // libc's f_type is signed on glibc and unsigned on musl.
    Ok(unsafe { stat.assume_init() }.f_type == 0x6573_5546)
}

/// Mount the virtio-fs filesystem `tag` at `path` beneath the root `root`. With `replace_stale`, a
/// virtio-fs mount already there is detached first; anything else there is mounted over.
pub(crate) fn mount(
    root: ProcessRoot,
    path: &str,
    tag: &str,
    read_only: bool,
    replace_stale: bool,
) -> io::Result<()> {
    check_tag(tag)?;
    mount_in(&root_fd(root)?, path, tag, read_only, replace_stale)
}

fn mount_in(
    root: &OwnedFd,
    path: &str,
    tag: &str,
    read_only: bool,
    replace_stale: bool,
) -> io::Result<()> {
    let mut target = directory_in(root, path)?;
    if replace_stale && is_fuse(&target)? {
        if unsafe { libc::umount2(magic_link(&target).as_ptr(), libc::MNT_DETACH) } != 0 {
            let error = io::Error::last_os_error();
            return Err(io::Error::new(
                error.kind(),
                format!("detach the stale mount at {path}: {error}"),
            ));
        }
        // The descriptor still names the detached mount; the directory itself is what is next.
        target = directory_in(root, path)?;
    }
    let source = CString::new(tag).expect("a tag has no NUL");
    let flags = libc::MS_NOSUID | libc::MS_NODEV | if read_only { libc::MS_RDONLY } else { 0 };
    if unsafe {
        libc::mount(
            source.as_ptr(),
            magic_link(&target).as_ptr(),
            c"virtiofs".as_ptr(),
            flags,
            std::ptr::null(),
        )
    } != 0
    {
        let error = io::Error::last_os_error();
        return Err(io::Error::new(
            error.kind(),
            format!("mount filesystem {tag} at {path}: {error}"),
        ));
    }
    Ok(())
}

#[cfg(test)]
#[path = "../../../tests/unit/mount.rs"]
mod tests;
