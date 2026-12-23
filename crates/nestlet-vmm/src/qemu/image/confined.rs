use std::collections::{HashSet, VecDeque};
use std::ffi::{CString, OsStr, OsString};
use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{FileExt, MetadataExt};
use std::os::unix::process::CommandExt;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use crate::ImageError;

pub(super) const MAX_CHAIN_DEPTH: usize = 16;
const MAX_LINKS: usize = 40;

fn error(stage: &'static str, path: &Path, source: io::Error) -> ImageError {
    ImageError {
        stage,
        path: path.to_owned(),
        source,
        child: None,
        cleanup: None,
    }
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

fn resolve_root(root: &Path) -> io::Result<PathBuf> {
    let proc_fds = PathBuf::from(format!("/proc/{}/fd", std::process::id()));
    if let Ok(relative) = root.strip_prefix(&proc_fds) {
        let mut components = relative.components();
        let fd = match components.next() {
            Some(Component::Normal(fd))
                if !fd.is_empty() && fd.as_bytes().iter().all(u8::is_ascii_digit) =>
            {
                fd
            }
            _ => return Err(invalid("invalid descriptor-backed root")),
        };
        // Detached mounts have no canonical pathname; retain their descriptor and refuse
        // symlinked intermediate directories when resolving the authorized root.
        let mut dir = OwnedFd::from(File::open(proc_fds.join(fd))?);
        if !File::from(dir.try_clone()?).metadata()?.is_dir() {
            return Err(invalid("authorized root is not a directory"));
        }
        for component in components {
            let Component::Normal(name) = component else {
                return Err(invalid("invalid descriptor-backed root"));
            };
            dir = open_component(
                &dir,
                name,
                libc::O_PATH | libc::O_DIRECTORY | libc::O_NOFOLLOW,
            )?;
        }
        Ok(root.to_owned())
    } else {
        std::fs::canonicalize(root)
    }
}

fn resolve_owned_root(
    root: &Path,
    owner: Option<&std::sync::Arc<crate::ProcessOwner>>,
) -> io::Result<PathBuf> {
    let Some((source, _)) = owner.and_then(|owner| owner.mapped_descriptor()) else {
        return Ok(root.to_owned());
    };
    let proc_fds = PathBuf::from(format!("/proc/{}/fd", std::process::id()));
    let relative_root = root
        .strip_prefix(&proc_fds)
        .map_err(|_| invalid("mapped owner requires a descriptor-backed root"))?;
    let mut components = relative_root.components();
    let fd = match components.next() {
        Some(Component::Normal(fd))
            if !fd.is_empty() && fd.as_bytes().iter().all(u8::is_ascii_digit) =>
        {
            fd
        }
        _ => return Err(invalid("invalid descriptor-backed root")),
    };
    let owner_root = proc_fds.join(source.to_string());
    let expected = File::open(&owner_root)?.metadata()?;
    let actual = File::open(proc_fds.join(fd))?.metadata()?;
    if (expected.dev(), expected.ino()) != (actual.dev(), actual.ino()) {
        return Err(invalid("descriptor-backed root belongs to another owner"));
    }
    let mut result = owner_root;
    for component in components {
        let Component::Normal(name) = component else {
            return Err(invalid("invalid descriptor-backed root"));
        };
        result.push(name);
    }
    Ok(result)
}

fn resolve_child_alias(
    root: &Path,
    path: &Path,
    owner: Option<&std::sync::Arc<crate::ProcessOwner>>,
) -> io::Result<PathBuf> {
    let Some((source, target)) = owner.and_then(|owner| owner.mapped_descriptor()) else {
        return Ok(path.to_owned());
    };
    let child_root = PathBuf::from(format!("/proc/self/fd/{target}"));
    let proc_fds = PathBuf::from(format!("/proc/{}/fd", std::process::id()));
    let relative = if let Ok(relative) = path.strip_prefix(child_root) {
        relative.to_owned()
    } else if let Ok(relative) = path.strip_prefix(&proc_fds) {
        let mut components = relative.components();
        let fd = match components.next() {
            Some(Component::Normal(fd))
                if !fd.is_empty() && fd.as_bytes().iter().all(u8::is_ascii_digit) =>
            {
                fd
            }
            _ => return Err(invalid("invalid descriptor-backed path")),
        };
        let expected = File::open(proc_fds.join(source.to_string()))?.metadata()?;
        let actual = File::open(proc_fds.join(fd))?.metadata()?;
        if (expected.dev(), expected.ino()) != (actual.dev(), actual.ino()) {
            return Err(invalid("path belongs to another storage"));
        }
        components.as_path().to_owned()
    } else {
        return Ok(path.to_owned());
    };
    let relative_root = root
        .strip_prefix(&proc_fds)
        .map_err(|_| invalid("mapped backing requires a descriptor-backed root"))?;
    let fd = match relative_root.components().next() {
        Some(Component::Normal(fd))
            if !fd.is_empty() && fd.as_bytes().iter().all(u8::is_ascii_digit) =>
        {
            fd
        }
        _ => return Err(invalid("invalid descriptor-backed root")),
    };
    let parent_root = proc_fds.join(fd);
    let expected = File::open(proc_fds.join(source.to_string()))?.metadata()?;
    let actual = File::open(&parent_root)?.metadata()?;
    if (expected.dev(), expected.ino()) != (actual.dev(), actual.ino()) {
        return Err(invalid(
            "mapped backing does not belong to the authorized root",
        ));
    }
    Ok(parent_root.join(relative))
}

fn path_components(path: &Path) -> VecDeque<OsString> {
    path.components()
        .filter_map(|component| match component {
            Component::Normal(name) => Some(name.to_owned()),
            Component::ParentDir => Some(OsString::from("..")),
            _ => None,
        })
        .collect()
}

fn open_component(dir: &OwnedFd, name: &OsStr, flags: i32) -> io::Result<OwnedFd> {
    let name = CString::new(name.as_bytes()).map_err(|_| invalid("path contains NUL"))?;
    let fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), flags | libc::O_CLOEXEC) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn link_target(fd: &OwnedFd) -> io::Result<PathBuf> {
    let mut buffer = vec![0u8; 4096];
    let n = unsafe {
        libc::readlinkat(
            fd.as_raw_fd(),
            c"".as_ptr(),
            buffer.as_mut_ptr().cast(),
            buffer.len(),
        )
    };
    if n < 0 {
        return Err(io::Error::last_os_error());
    }
    if n as usize == buffer.len() {
        return Err(invalid("symbolic link target is too long"));
    }
    buffer.truncate(n as usize);
    Ok(PathBuf::from(OsString::from_vec(buffer)))
}

/// Resolve without following a link or `..` outside root, retaining each directory while used.
fn open_beneath(
    root: &Path,
    path: &Path,
    deny_links: bool,
    writable: bool,
) -> io::Result<(PathBuf, File)> {
    let absolute = if path.is_absolute() {
        path.to_owned()
    } else {
        std::env::current_dir()?.join(path)
    };
    let relative = absolute
        .strip_prefix(root)
        .map_err(|_| invalid(format!("{} is outside the authorized root", path.display())))?;
    if deny_links
        && relative
            .components()
            .any(|component| component == Component::ParentDir)
    {
        return Err(invalid(
            "parent traversal is not allowed in runtime storage",
        ));
    }
    let root_name =
        CString::new(root.as_os_str().as_bytes()).map_err(|_| invalid("root contains NUL"))?;
    let root_fd = unsafe {
        libc::open(
            root_name.as_ptr(),
            libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if root_fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let mut dirs = vec![unsafe { OwnedFd::from_raw_fd(root_fd) }];
    let mut names: Vec<OsString> = Vec::new();
    let mut todo = path_components(relative);
    let mut links = 0;
    while let Some(name) = todo.pop_front() {
        if name == ".." {
            if dirs.len() == 1 {
                return Err(invalid("path is outside the authorized root"));
            }
            dirs.pop();
            names.pop();
            continue;
        }
        let parent = dirs.last().expect("root is retained");
        let pinned = open_component(parent, &name, libc::O_PATH | libc::O_NOFOLLOW)?;
        let meta = File::from(pinned.try_clone()?).metadata()?;
        if meta.file_type().is_symlink() {
            if deny_links {
                return Err(invalid("symbolic links are not allowed in runtime storage"));
            }
            links += 1;
            if links > MAX_LINKS {
                return Err(invalid("too many symbolic links"));
            }
            let target = link_target(&pinned)?;
            let target = if target.is_absolute() {
                let target = target
                    .strip_prefix(root)
                    .map_err(|_| invalid("symbolic link is outside the authorized root"))?;
                dirs.truncate(1);
                names.clear();
                target.to_owned()
            } else {
                target
            };
            let mut prefix = path_components(&target);
            prefix.append(&mut todo);
            todo = prefix;
            continue;
        }
        if todo.is_empty() {
            let file = open_component(
                parent,
                &name,
                (if writable {
                    libc::O_RDWR
                } else {
                    libc::O_RDONLY
                }) | libc::O_NOFOLLOW
                    | libc::O_NONBLOCK,
            )?;
            let file = File::from(file);
            let actual = file.metadata()?;
            if deny_links && !actual.is_file() {
                return Err(invalid("runtime disk is not a regular file"));
            }
            if (actual.dev(), actual.ino()) != (meta.dev(), meta.ino()) {
                return Err(invalid("disk changed while being opened"));
            }
            let mut resolved = root.to_owned();
            for name in &names {
                resolved.push(name);
            }
            resolved.push(name);
            return Ok((resolved, file));
        }
        if !meta.is_dir() {
            return Err(invalid("backing path contains a non-directory"));
        }
        dirs.push(pinned);
        names.push(name);
    }
    Err(invalid("disk path does not name a file"))
}

/// Guard QEMU versions whose info command opens an external data file even in no-I/O mode.
fn check_header(file: &File) -> io::Result<()> {
    let mut header = [0u8; 104];
    file.read_exact_at(&mut header[..72], 0)?;
    if &header[..4] != b"QFI\xfb" {
        return Err(invalid("not a qcow2 image"));
    }
    match u32::from_be_bytes(header[4..8].try_into().unwrap()) {
        2 => Ok(()),
        3 => {
            file.read_exact_at(&mut header[72..], 72)?;
            let incompatible = u64::from_be_bytes(header[72..80].try_into().unwrap());
            if incompatible & (1 << 2) != 0 {
                return Err(invalid("image uses an external data file"));
            }
            Ok(())
        }
        _ => Err(invalid("unsupported qcow2 version")),
    }
}

fn capture(
    tool: &Path,
    args: &[&str],
    path: &Path,
    file: &File,
    timeout: Duration,
    owner: Option<&std::sync::Arc<crate::ProcessOwner>>,
) -> Result<(bool, Vec<u8>), ImageError> {
    // A mapped runtime root occupies its number only in the child. Keep the
    // pinned image on a different descriptor before passing both to qemu-img.
    let duplicate = if owner.and_then(|owner| owner.mapped_descriptor().map(|(_, target)| target))
        == Some(file.as_raw_fd())
    {
        Some(
            file.try_clone()
                .map_err(|e| error("duplicate system disk", path, e))?,
        )
    } else {
        None
    };
    let fd = duplicate.as_ref().unwrap_or(file).as_raw_fd();
    let image = serde_json::json!({"driver":"qcow2", "file":{"driver":"file", "filename": format!("/proc/self/fd/{fd}")}, "backing":null});
    let mut command = Command::new(tool);
    command.args(args).arg(format!("json:{image}"));
    // The pinned descriptor belongs only to this child; the parent's CLOEXEC is unchanged.
    unsafe {
        command.pre_exec(move || {
            let flags = libc::fcntl(fd, libc::F_GETFD);
            if flags < 0 || libc::fcntl(fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = crate::spawner::spawn_configured(
        owner,
        command,
        crate::ProcessRedirect::Null,
        crate::ProcessRedirect::Pipe,
        crate::ProcessRedirect::Null,
        &[fd],
        false,
    )
    .map_err(|e| error("run qemu-img", path, e))?;
    let mut stdout = child.take_stdout().expect("stdout is piped");
    let reader = std::thread::spawn(move || {
        use std::io::Read;
        let mut text = Vec::new();
        stdout
            .by_ref()
            .take(1 << 20)
            .read_to_end(&mut text)
            .map(|_| text)
    });
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < timeout => {
                let interval = Duration::from_millis(10);
                std::thread::sleep(if owner.is_some() {
                    interval.min(timeout.saturating_sub(started.elapsed()))
                } else {
                    interval
                })
            }
            Ok(None) => {
                #[cfg(target_os = "linux")]
                if owner.is_some() {
                    let kill = child.kill().err();
                    let cleanup = match child.try_wait() {
                        Ok(Some(_)) => kill,
                        result => {
                            let wait_error = result.err();
                            let reaper = child.defer_reap();
                            let detail = match reaper {
                                Ok(()) => {
                                    "cleanup was not confirmed; a temporary reaper is waiting"
                                        .to_owned()
                                }
                                Err(error) => error.to_string(),
                            };
                            Some(io::Error::other(format!(
                                "{detail}{}{}",
                                kill.map(|error| format!("; kill: {error}"))
                                    .unwrap_or_default(),
                                wait_error
                                    .map(|error| format!("; wait: {error}"))
                                    .unwrap_or_default(),
                            )))
                        }
                    };
                    return Err(ImageError {
                        cleanup,
                        ..error(
                            "run qemu-img",
                            path,
                            io::Error::new(io::ErrorKind::TimedOut, "qemu-img timed out"),
                        )
                    });
                }
                let _ = child.kill();
                let _ = child.wait();
                return Err(error(
                    "run qemu-img",
                    path,
                    io::Error::new(io::ErrorKind::TimedOut, "qemu-img timed out"),
                ));
            }
            Err(e) => return Err(error("wait for qemu-img", path, e)),
        }
    };
    let text = reader
        .join()
        .map_err(|_| error("read qemu-img", path, io::Error::other("reader failed")))?
        .map_err(|e| error("read qemu-img", path, e))?;
    Ok((status.success(), text))
}

#[cfg(test)]
mod tests;

pub(crate) fn verify_chain(
    tool: &Path,
    disk: &Path,
    root: &Path,
    timeout: Duration,
    owner: Option<&std::sync::Arc<crate::ProcessOwner>>,
) -> Result<PathBuf, ImageError> {
    Ok(
        pin_chain(tool, disk, root, timeout, owner, false, true)?.nodes[0]
            .0
            .clone(),
    )
}

pub(crate) struct PinnedChain {
    pub(crate) nodes: Vec<(PathBuf, File)>,
    pub(crate) virtual_size: u64,
}

/// `check` reads the metadata of the disk itself, which is only consistent while no machine
/// writes to it.
pub(crate) fn pin_chain(
    tool: &Path,
    disk: &Path,
    root: &Path,
    timeout: Duration,
    owner: Option<&std::sync::Arc<crate::ProcessOwner>>,
    writable_top: bool,
    check: bool,
) -> Result<PinnedChain, ImageError> {
    let cwd = std::env::current_dir().map_err(|e| error("resolve system disk root", disk, e))?;
    let root_alias = if root.is_absolute() {
        root.to_owned()
    } else {
        cwd.join(root)
    };
    let owned_root = resolve_owned_root(&root_alias, owner)
        .map_err(|e| error("resolve system disk root", disk, e))?;
    let root = resolve_root(&owned_root).map_err(|e| error("resolve system disk root", disk, e))?;
    let disk_path = if disk.is_absolute() {
        disk.to_owned()
    } else {
        cwd.join(disk)
    };
    let disk_path = match disk_path.strip_prefix(&root_alias) {
        Ok(relative) => owned_root.join(relative),
        Err(_) => disk_path,
    };
    let disk_path = resolve_child_alias(&owned_root, &disk_path, owner)
        .map_err(|e| error("resolve system disk", disk, e))?;
    let disk_path = match disk_path.strip_prefix(&owned_root) {
        Ok(relative) => root.join(relative),
        Err(_) => disk_path,
    };
    let deny_links = owner.and_then(|owner| owner.mapped_descriptor()).is_some();
    let started = Instant::now();
    let remaining = || {
        (if deny_links {
            timeout
        } else {
            timeout.saturating_mul(2)
        })
        .checked_sub(started.elapsed())
        .filter(|left| !left.is_zero())
        .ok_or_else(|| {
            error(
                "run qemu-img",
                disk,
                io::Error::new(io::ErrorKind::TimedOut, "qemu-img timed out"),
            )
        })
    };
    let mut next = disk_path;
    let mut seen = HashSet::new();
    let mut nodes: Vec<(PathBuf, File)> = Vec::new();
    let mut virtual_size = 0;
    loop {
        if nodes.len() == MAX_CHAIN_DEPTH {
            return Err(error(
                "verify system disk",
                disk,
                invalid(format!(
                    "backing chain has more than {MAX_CHAIN_DEPTH} images"
                )),
            ));
        }
        let (path, file) = open_beneath(&root, &next, deny_links, writable_top && nodes.is_empty())
            .map_err(|e| error("verify system disk", disk, e))?;
        let meta = file
            .metadata()
            .map_err(|e| error("verify system disk", disk, e))?;
        if !seen.insert((meta.dev(), meta.ino())) {
            return Err(error(
                "verify system disk",
                disk,
                invalid("disk appears twice in the chain"),
            ));
        }
        check_header(&file).map_err(|e| error("verify system disk", disk, e))?;
        let (ok, text) = capture(
            tool,
            &["info", "--output=json", "-U"],
            &path,
            &file,
            remaining()?.min(timeout),
            owner,
        )?;
        if !ok {
            return Err(error(
                "verify system disk",
                disk,
                invalid("qemu-img could not read the disk"),
            ));
        }
        let value: serde_json::Value = serde_json::from_slice(&text).map_err(|e| {
            error(
                "verify system disk",
                disk,
                invalid(format!("unreadable image info: {e}")),
            )
        })?;
        if nodes.is_empty() {
            virtual_size = value["virtual-size"].as_u64().unwrap_or(0);
        }
        if value["format"] != "qcow2" {
            return Err(error(
                "verify system disk",
                disk,
                invalid("image is not qcow2"),
            ));
        }
        if value["format-specific"]["data"]["data-file"].is_string() {
            return Err(error(
                "verify system disk",
                disk,
                invalid("image uses an external data file"),
            ));
        }
        let backing = value["backing-filename"].as_str().map(str::to_owned);
        if backing.is_some()
            && let Some(format) = value["backing-filename-format"].as_str()
            && format != "qcow2"
        {
            return Err(error(
                "verify system disk",
                disk,
                invalid(format!("backing format {format:?} is not qcow2")),
            ));
        }
        nodes.push((path.clone(), file));
        let Some(backing) = backing else {
            break;
        };
        if backing.contains(':') {
            return Err(error(
                "verify system disk",
                disk,
                invalid(format!("non-local backing reference {backing:?}")),
            ));
        }
        let parent = path.parent().ok_or_else(|| {
            error(
                "verify system disk",
                disk,
                invalid("disk has no parent directory"),
            )
        })?;
        next = resolve_child_alias(&owned_root, &parent.join(backing), owner)
            .map_err(|e| error("verify system disk", disk, e))?;
    }
    if !check {
        return Ok(PinnedChain {
            nodes,
            virtual_size,
        });
    }
    let (path, file) = &nodes[0];
    let (ok, _) = capture(
        tool,
        &["check", "-U", "--output=json"],
        path,
        file,
        remaining()?.min(timeout),
        owner,
    )?;
    if !ok {
        return Err(error(
            "verify system disk",
            disk,
            invalid("qemu-img check reported corruption or leaks"),
        ));
    }
    Ok(PinnedChain {
        nodes,
        virtual_size,
    })
}
