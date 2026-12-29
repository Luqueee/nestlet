use super::{
    GuestArch, MaterializeLimits, OciError, OciLimits, VerifiedOci, digest_hex, file, io_error,
    malformed, metadata,
};
use flate2::read::MultiGzDecoder;
use rustix::fs::{CWD, RenameFlags, renameat_with};
use sha2::{Digest, Sha256};
use std::{
    cell::RefCell,
    fs::{self, OpenOptions},
    io::{self, Read},
    os::unix::fs::PermissionsExt,
    path::{Component, Path, PathBuf},
    rc::Rc,
};

/// Fixed per-entry share of `MaterializeLimits::path_bytes`.
const ENTRY_OVERHEAD: u64 = 128;
fn stream_error(
    context: &str,
    error: io::Error,
    input: &RefCell<MeterState>,
    decoded: &RefCell<MeterState>,
) -> OciError {
    for state in [input, decoded] {
        if let Some((label, limit)) = state.borrow().exceeded {
            return OciError::Limit {
                context: format!("remaining {label} budget"),
                limit,
            };
        }
    }
    io_error(context, error)
}

#[derive(Default)]
struct MeterState {
    count: u64,
    hash: Sha256,
    exceeded: Option<(&'static str, u64)>,
}
struct Meter<R> {
    inner: R,
    state: Rc<RefCell<MeterState>>,
    limit: u64,
    label: &'static str,
}
impl<R: Read> Read for Meter<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let remain = self.limit - self.state.borrow().count;
        let ask = (remain.saturating_add(1)).min(buf.len() as u64) as usize;
        let n = self.inner.read(&mut buf[..ask])?;
        if n as u64 > remain {
            self.state.borrow_mut().exceeded = Some((self.label, self.limit));
            return Err(io::Error::other("stream budget exceeded"));
        }
        let mut s = self.state.borrow_mut();
        s.count += n as u64;
        s.hash.update(&buf[..n]);
        Ok(n)
    }
}
fn meter<R: Read>(
    inner: R,
    limit: u64,
    label: &'static str,
) -> (Meter<R>, Rc<RefCell<MeterState>>) {
    let state = Rc::new(RefCell::new(MeterState::default()));
    (
        Meter {
            inner,
            state: state.clone(),
            limit,
            label,
        },
        state,
    )
}
mod sink;
use sink::{Action, Attributes, Capability, Sink};

/// What a local PAX header says about the entry after it.
#[derive(Default)]
struct Pax {
    path: Option<Vec<u8>>,
    link: Option<Vec<u8>>,
    capability: Option<Capability>,
}

fn pax_records(data: &[u8]) -> Result<Pax, OciError> {
    if data.is_empty() {
        return Err(malformed("PAX", "empty record"));
    }
    let mut pax = Pax::default();
    let mut remaining = data;
    while !remaining.is_empty() {
        let space = remaining
            .iter()
            .position(|&b| b == b' ')
            .ok_or_else(|| malformed("PAX", "missing record length"))?;
        let digits = &remaining[..space];
        if digits.is_empty() || digits[0] == b'0' || !digits.iter().all(u8::is_ascii_digit) {
            return Err(malformed("PAX", "invalid record length"));
        }
        let length = std::str::from_utf8(digits)
            .unwrap()
            .parse::<usize>()
            .map_err(|_| malformed("PAX", "record length out of range"))?;
        if length > remaining.len() || length <= space + 2 || remaining[length - 1] != b'\n' {
            return Err(malformed("PAX", "invalid record length or terminator"));
        }
        let record = &remaining[space + 1..length - 1];
        let equals = record
            .iter()
            .position(|&b| b == b'=')
            .ok_or_else(|| malformed("PAX", "missing equals"))?;
        let value = &record[equals + 1..];
        let duplicate = match &record[..equals] {
            key @ (b"path" | b"linkpath") => {
                if value.is_empty() || value.contains(&0) || std::str::from_utf8(value).is_err() {
                    return Err(malformed("PAX", "invalid path value"));
                }
                let slot = if key == b"path" {
                    &mut pax.path
                } else {
                    &mut pax.link
                };
                slot.replace(value.to_vec()).is_some()
            }
            b"SCHILY.xattr.security.capability" => {
                let capability = Capability::parse(value)
                    .ok_or_else(|| malformed("PAX", "invalid file capability"))?;
                pax.capability.replace(capability).is_some()
            }
            // Times are not preserved, whatever header carries them.
            b"mtime" | b"atime" | b"ctime" => false,
            key => {
                return Err(OciError::Unsupported {
                    context: "PAX attribute".into(),
                    detail: String::from_utf8_lossy(key).into_owned(),
                });
            }
        };
        if duplicate {
            return Err(malformed("PAX", "duplicate attribute"));
        }
        remaining = &remaining[length..];
    }
    Ok(pax)
}

fn path(bytes: &[u8]) -> Result<PathBuf, OciError> {
    use std::os::unix::ffi::OsStrExt;
    let p = Path::new(std::ffi::OsStr::from_bytes(bytes));
    let mut result = PathBuf::new();
    for component in p.components() {
        match component {
            Component::Normal(c) => result.push(c),
            Component::CurDir => (),
            _ => return Err(malformed("tar path", "absolute or parent component")),
        }
    }
    Ok(result)
}
/// Materialize an OCI layout for the Linux guest of `arch` into a new destination directory.
///
/// This unstable Linux API accepts plain, gzip or zstd layers containing regular files,
/// directories, confined links and OCI whiteouts. Zstd supports concatenated
/// and skippable frames, subject to the configured decoding window limit;
/// invalid trailing bytes and truncated frames are rejected. GNU long-name and
/// long-link records and local PAX `path`/`linkpath` are supported, bounded by
/// `MaterializeLimits::tar_metadata_bytes`. File times, PAX ones included, are
/// ignored. File capabilities (`SCHILY.xattr.security.capability`, `vfs_cap_data`
/// revision 2 or 3) are set on regular files after ownership and mode, or the call
/// fails; a hard link to such a file may repeat the same value. A revision 3
/// namespace root id is kept as it is, so the kernel grants the capability only in
/// that user namespace. Other PAX attributes (including size, ownership and other
/// xattrs), global PAX, mixed GNU/PAX metadata, sparse records, special files
/// outside `dev` (there they are skipped: the guest mounts its own), setuid
/// directories and sticky non-directories are rejected.
/// Directory sticky and setgid bits are preserved and checked after ownership
/// and mode changes. Set-id bits on regular files and hardlinks are stripped
/// before comparing hardlink modes; symlink modes must remain 0777. The destination
/// parent must be private and exclusively controlled by the caller throughout
/// preparation; callers must not modify staging directories. Numeric ownership
/// and normalized modes are applied or the call fails, requiring suitable privileges
/// (often a private user namespace). Existing destinations are never replaced.
/// Implicit parents have mode 0755 and the caller's ownership; explicit directory
/// records override them. Link targets must remain within the root. Absolute
/// symlink targets are stored relative to their resolved parent inside the root;
/// archive paths and hard link targets must remain relative. Symlink
/// modes must be 0777. Hard links must target an already existing regular file
/// with matching mode and ownership. Link traversal is limited to 40 symlinks.
/// An entry with a non-directory parent is rejected. Linux `openat2` with
/// `RESOLVE_BENEATH` and `RESOLVE_NO_SYMLINKS` is required.
/// Tar streams require two zero end blocks followed only by zero padding.
/// A private staging directory is removed on failure; cleanup errors are reported.
/// No registry access or image command execution is performed. This is not a
/// sandbox, immutable cache, guest disk, or security approval.
pub fn materialize_oci_layout(
    layout: impl AsRef<Path>,
    destination: impl AsRef<Path>,
    arch: GuestArch,
    oci: OciLimits,
    limits: MaterializeLimits,
) -> Result<VerifiedOci, OciError> {
    let dest = destination.as_ref();
    let parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    if dest.file_name().is_none() {
        return Err(malformed("destination", "missing name"));
    }
    let stage = tempfile::Builder::new()
        .prefix(".nestlet-oci-")
        .tempdir_in(parent)
        .map_err(|e| io_error("create private staging", e))?;
    let root = stage.path().join("root");
    let spool = stage.path().join("spool");
    let result = (|| {
        fs::create_dir(&root).map_err(|e| io_error("create root", e))?;
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700))
            .map_err(|e| io_error("root staging mode", e))?;
        fs::create_dir(&spool).map_err(|e| io_error("create spool", e))?;
        let (blobs, manifest, config, verified, mut total) = metadata(layout.as_ref(), arch, oci)?;
        let mut compressed = 0u64;
        let mut expanded = 0u64;
        let mut entries = 0u64;
        let mut retained = 0u64;
        let mut charge = |bytes: usize| -> Result<(), OciError> {
            retained = retained.saturating_add(bytes as u64 + ENTRY_OVERHEAD);
            if retained > limits.path_bytes {
                return Err(OciError::Limit {
                    context: "entry path memory".into(),
                    limit: limits.path_bytes,
                });
            }
            Ok(())
        };
        let mut sink = Sink::new(&root, &spool)?;
        for (layer, diff) in manifest.layers.iter().zip(config.diff_ids.iter()) {
            let name =
                digest_hex(&layer.digest).ok_or_else(|| malformed("layer", "invalid digest"))?;
            let input = file(&blobs, name)?;
            let cap = oci
                .blob_bytes
                .min(oci.total_blob_bytes.saturating_sub(total))
                .min(limits.compressed_bytes.saturating_sub(compressed));
            let (input, input_state) = meter(input, cap, "compressed bytes");
            let decoded: Box<dyn Read> = match layer.media_type.as_str() {
                "application/vnd.oci.image.layer.v1.tar" => Box::new(input),
                "application/vnd.oci.image.layer.v1.tar+gzip" => {
                    Box::new(MultiGzDecoder::new(input))
                }
                "application/vnd.oci.image.layer.v1.tar+zstd" => {
                    if !(10..=31).contains(&limits.zstd_window_log_max) {
                        return Err(malformed(
                            "zstd window limit",
                            "window log must be between 10 and 31",
                        ));
                    }
                    let mut decoder = zstd::stream::read::Decoder::new(input)
                        .map_err(|e| io_error("zstd decoder", e))?;
                    decoder
                        .window_log_max(limits.zstd_window_log_max)
                        .map_err(|e| io_error("zstd window limit", e))?;
                    Box::new(decoder)
                }
                _ => {
                    return Err(OciError::Unsupported {
                        context: "layer compression".into(),
                        detail: layer.media_type.clone(),
                    });
                }
            };
            let (decoded, decoded_state) = meter(
                decoded,
                limits.expanded_bytes.saturating_sub(expanded),
                "expanded bytes",
            );
            let mut archive = tar::Archive::new(decoded);
            let mut actions = Vec::new();
            let mut long_name: Option<Vec<u8>> = None;
            let mut long_link: Option<Vec<u8>> = None;
            let mut capability: Option<Capability> = None;
            let mut pax_pending = false;
            let mut records = archive
                .entries()
                .map_err(|e| stream_error("tar entries", e, &input_state, &decoded_state))?
                .raw(true);
            loop {
                let before = decoded_state.borrow().count;
                let Some(entry) = records.next() else {
                    if pax_pending || long_name.is_some() || long_link.is_some() {
                        return Err(malformed("tar extension", "missing following entry"));
                    }
                    if decoded_state.borrow().count - before < 512 {
                        return Err(malformed("tar", "missing end marker"));
                    }
                    break;
                };
                entries = entries
                    .checked_add(1)
                    .ok_or_else(|| malformed("tar", "entry counter overflow"))?;
                if entries > limits.entries {
                    return Err(OciError::Limit {
                        context: "tar entries".into(),
                        limit: limits.entries,
                    });
                }
                let mut entry = entry
                    .map_err(|e| stream_error("tar entry", e, &input_state, &decoded_state))?;
                let kind = entry.header().entry_type();
                if kind.is_pax_local_extensions() {
                    if pax_pending || long_name.is_some() || long_link.is_some() {
                        return Err(malformed("tar extension", "duplicate or mixed metadata"));
                    }
                    let size = entry.size();
                    if size > limits.tar_metadata_bytes {
                        return Err(OciError::Limit {
                            context: "tar metadata".into(),
                            limit: limits.tar_metadata_bytes,
                        });
                    }
                    let len =
                        usize::try_from(size).map_err(|_| malformed("PAX", "size out of range"))?;
                    let mut data = vec![0; len];
                    entry
                        .read_exact(&mut data)
                        .map_err(|e| stream_error("PAX data", e, &input_state, &decoded_state))?;
                    Pax {
                        path: long_name,
                        link: long_link,
                        capability,
                    } = pax_records(&data)?;
                    pax_pending = true;
                    continue;
                }
                if kind.is_gnu_longname() || kind.is_gnu_longlink() {
                    if pax_pending {
                        return Err(malformed("tar extension", "mixed GNU and PAX metadata"));
                    }
                    let slot = if kind.is_gnu_longname() {
                        &mut long_name
                    } else {
                        &mut long_link
                    };
                    if slot.is_some() {
                        return Err(malformed("tar extension", "duplicate GNU record"));
                    }
                    let size = entry.size();
                    if size > limits.tar_metadata_bytes {
                        return Err(OciError::Limit {
                            context: "tar metadata".into(),
                            limit: limits.tar_metadata_bytes,
                        });
                    }
                    let len = usize::try_from(size)
                        .map_err(|_| malformed("tar extension", "size out of range"))?;
                    let mut data = vec![0; len];
                    entry.read_exact(&mut data).map_err(|e| {
                        stream_error("tar extension data", e, &input_state, &decoded_state)
                    })?;
                    if data.pop() != Some(0) || data.is_empty() || data.contains(&0) {
                        return Err(malformed("tar extension", "invalid GNU string"));
                    }
                    *slot = Some(data);
                    continue;
                }
                let device =
                    kind.is_character_special() || kind.is_block_special() || kind.is_fifo();
                if !kind.is_file()
                    && !kind.is_dir()
                    && !kind.is_symlink()
                    && !kind.is_hard_link()
                    && !device
                {
                    return Err(OciError::Unsupported {
                        context: "tar entry".into(),
                        detail: format!("type {:?}", kind),
                    });
                }
                pax_pending = false;
                if long_link.is_some() && !kind.is_symlink() && !kind.is_hard_link() {
                    return Err(malformed("tar extension", "long link on non-link entry"));
                }
                let capability = capability.take();
                if capability.is_some() && !kind.is_file() && !kind.is_hard_link() {
                    return Err(malformed(
                        "PAX",
                        "file capability on an entry that is no file",
                    ));
                }
                let p = match long_name.take() {
                    Some(name) => path(&name)?,
                    None => path(&entry.path_bytes())?,
                };
                if p.as_os_str().is_empty() && !kind.is_dir() {
                    return Err(malformed("tar path", "empty file path"));
                }
                charge(p.as_os_str().len())?;
                if device {
                    // The guest mounts its own /dev over the image's.
                    if p.starts_with("dev") {
                        continue;
                    }
                    return Err(OciError::Unsupported {
                        context: "tar entry".into(),
                        detail: format!("type {:?} outside /dev", kind),
                    });
                }
                let size = entry.size();
                if size > limits.file_bytes {
                    return Err(OciError::Limit {
                        context: "tar file".into(),
                        limit: limits.file_bytes,
                    });
                }
                if !kind.is_file() && size != 0 {
                    return Err(malformed("tar entry", "nonzero size for directory or link"));
                }
                let mode = entry.header().mode().map_err(|e| io_error("tar mode", e))?;
                let allowed = if kind.is_dir() {
                    0o3777
                } else if kind.is_file() || kind.is_hard_link() {
                    0o6777
                } else {
                    0o777
                };
                if mode & !allowed != 0 {
                    return Err(OciError::Unsupported {
                        context: "tar mode".into(),
                        detail: format!("{mode:o}"),
                    });
                }
                let mode = if kind.is_file() || kind.is_hard_link() {
                    mode & !0o6000
                } else {
                    mode
                };
                let uid = u32::try_from(entry.header().uid().map_err(|e| io_error("tar uid", e))?)
                    .map_err(|_| malformed("tar uid", "out of range"))?;
                let gid = u32::try_from(entry.header().gid().map_err(|e| io_error("tar gid", e))?)
                    .map_err(|_| malformed("tar gid", "out of range"))?;
                if uid == u32::MAX || gid == u32::MAX {
                    return Err(malformed("tar ownership", "invalid uid or gid"));
                }
                let a = Attributes {
                    mode,
                    uid,
                    gid,
                    capability,
                };
                if p.as_os_str().is_empty() {
                    actions.push(Action::Dir(p, a));
                    continue;
                }
                let name = p.file_name().unwrap().as_encoded_bytes();
                if let Some(target) = name.strip_prefix(b".wh.") {
                    if !kind.is_file() || size != 0 || capability.is_some() {
                        return Err(malformed("whiteout", "must be an empty regular file"));
                    }
                    if target == b".wh..opq" {
                        actions.push(Action::Opaque(p.parent().unwrap().to_path_buf()));
                    } else {
                        if target.is_empty() || target == b"." || target == b".." {
                            return Err(malformed("whiteout", "invalid target"));
                        }
                        use std::os::unix::ffi::OsStrExt;
                        actions.push(Action::Delete(
                            p.parent()
                                .unwrap()
                                .join(std::ffi::OsStr::from_bytes(target)),
                        ));
                    }
                } else if kind.is_dir() {
                    actions.push(Action::Dir(p, a));
                } else if kind.is_symlink() || kind.is_hard_link() {
                    use std::os::unix::ffi::OsStrExt;
                    let target = match long_link.take() {
                        Some(target) => std::borrow::Cow::Owned(target),
                        None => entry
                            .link_name_bytes()
                            .ok_or_else(|| malformed("link", "missing target"))?,
                    };
                    if target.is_empty() {
                        return Err(malformed("link", "empty target"));
                    }
                    charge(target.len())?;
                    let target = PathBuf::from(std::ffi::OsStr::from_bytes(&target));
                    if kind.is_symlink() {
                        if mode != 0o777 {
                            return Err(malformed("symlink", "mode cannot be preserved"));
                        }
                        actions.push(Action::Symlink(p, target, a));
                    } else {
                        if target.is_absolute() {
                            return Err(malformed("link", "absolute target"));
                        }
                        actions.push(Action::Hardlink(p, target, a));
                    }
                } else {
                    let tmp = spool.join(entries.to_string());
                    let mut out = OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(&tmp)
                        .map_err(|e| io_error("spool file", e))?;
                    out.set_permissions(fs::Permissions::from_mode(0o600))
                        .map_err(|e| io_error("spool mode", e))?;
                    let written = io::copy(&mut entry, &mut out).map_err(|e| {
                        stream_error("tar file data", e, &input_state, &decoded_state)
                    })?;
                    if written != size {
                        return Err(malformed("tar file", "truncated content"));
                    }
                    actions.push(Action::File(p, tmp, a));
                }
            }
            let mut decoded = archive.into_inner();
            let mut trailing = 0u64;
            let mut buffer = [0u8; 8192];
            loop {
                let n = decoded
                    .read(&mut buffer)
                    .map_err(|e| stream_error("layer stream", e, &input_state, &decoded_state))?;
                if n == 0 {
                    break;
                }
                if buffer[..n].iter().any(|b| *b != 0) {
                    return Err(malformed("tar", "nonzero data after end marker"));
                }
                trailing += n as u64;
            }
            if trailing < 512 || !trailing.is_multiple_of(512) {
                return Err(malformed("tar", "incomplete end marker"));
            }
            let cs = input_state.borrow();
            let ds = decoded_state.borrow();
            if cs.count != layer.size {
                return Err(OciError::Size {
                    digest: layer.digest.clone(),
                    expected: layer.size,
                    actual: cs.count,
                });
            }
            if format!("{:x}", cs.hash.clone().finalize()) != name {
                return Err(OciError::Digest {
                    digest: layer.digest.clone(),
                });
            }
            if format!("sha256:{:x}", ds.hash.clone().finalize()) != *diff {
                return Err(OciError::Digest {
                    digest: diff.clone(),
                });
            }
            compressed += cs.count;
            total += cs.count;
            expanded += ds.count;
            drop(cs);
            drop(ds);
            sink.apply(actions)?;
        }
        sink.finish()?;
        renameat_with(CWD, &root, CWD, dest, RenameFlags::NOREPLACE)
            .map_err(|e| io_error("publish destination", e))?;
        Ok(verified)
    })();
    settle(result, remove_stage(stage), dest)
}

/// Remove the staging directory, first making directories owner-accessible if a
/// failed run left restrictive modes that block removal.
fn remove_stage(stage: tempfile::TempDir) -> io::Result<()> {
    let path = stage.path().to_path_buf();
    stage.close().or_else(|_| {
        make_removable(&path)?;
        fs::remove_dir_all(&path)
    })
}

fn make_removable(dir: &Path) -> io::Result<()> {
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            make_removable(&entry.path())?;
        }
    }
    Ok(())
}

/// Combine the materialization result with the staging cleanup result.
fn settle(
    result: Result<VerifiedOci, OciError>,
    cleanup: io::Result<()>,
    destination: &Path,
) -> Result<VerifiedOci, OciError> {
    match (result, cleanup) {
        (Ok(v), Ok(())) => Ok(v),
        (Err(e), Ok(())) => Err(e),
        (Ok(_), Err(source)) => Err(OciError::PublishedCleanup {
            destination: destination.to_path_buf(),
            source,
        }),
        (Err(e), Err(cleanup)) => Err(io_error(
            "materialization and cleanup",
            io::Error::other(format!("{e}; cleanup: {cleanup}")),
        )),
    }
}

#[cfg(test)]
#[path = "../tests/unit/oci_materialize.rs"]
mod tests;
