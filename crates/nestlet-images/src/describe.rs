//! What a catalog needs from a verified layout: its layers and a lexical safety scan.
//!
//! The scan is a pre-check at import time, not the extraction: it never writes, and the guest's
//! `openat2` based materialization remains the authority that confines every entry.
use std::{borrow::Cow, io::Read, path::Path};

use flate2::read::MultiGzDecoder;

use super::{
    GuestArch, LayoutDir, MaterializeLimits, OciError, OciLimits, blob, digest_hex, file, io_error,
    malformed, metadata_at, open_layout,
};

/// One layer as the manifest lists it.
#[derive(Debug, Clone)]
pub struct LayerInfo {
    pub digest: String,
    pub size: u64,
    pub media_type: String,
}

/// A verified image: the metadata and the layers whose digests and sizes were checked.
#[derive(Debug)]
pub struct Described {
    /// SHA-256 descriptor of the selected manifest.
    pub manifest_digest: String,
    pub config: serde_json::Value,
    /// Size of the configuration blob.
    pub config_size: u64,
    pub layers: Vec<LayerInfo>,
}

/// Verify `path` like [`super::verify_oci_layout`] and report its layers.
pub fn describe_oci_layout(
    path: impl AsRef<Path>,
    arch: GuestArch,
    limits: OciLimits,
) -> Result<Described, OciError> {
    describe_oci_layout_at(&open_layout(path.as_ref())?, arch, limits)
}

/// Verify an already-open OCI layout directory without resolving its path again.
pub fn describe_oci_layout_at(
    root: &LayoutDir,
    arch: GuestArch,
    limits: OciLimits,
) -> Result<Described, OciError> {
    let (blobs, manifest, _, verified, mut total) = metadata_at(root, arch, limits)?;
    for layer in &manifest.layers {
        blob(
            &blobs,
            layer,
            limits.blob_bytes,
            &mut total,
            limits.total_blob_bytes,
            false,
        )?;
    }
    Ok(Described {
        manifest_digest: verified.manifest_digest,
        config: verified.config,
        config_size: manifest.config.size,
        layers: manifest
            .layers
            .iter()
            .map(|layer| LayerInfo {
                digest: layer.digest.clone(),
                size: layer.size,
                media_type: layer.media_type.clone(),
            })
            .collect(),
    })
}

fn unsafe_entry(detail: impl ToString) -> OciError {
    malformed("layer entry", detail)
}

/// The components of a path of the guest, which `std::path` would read by the host's rules: on
/// Windows a backslash separates and `/etc` is not absolute.
fn components(path: &[u8]) -> impl Iterator<Item = &[u8]> {
    path.split(|&byte| byte == b'/')
        .enumerate()
        .filter(|&(index, name)| !name.is_empty() && (index == 0 || name != b"."))
        .map(|(_, name)| name)
}

/// Where `target`, a symlink target relative to the directory of `entry`, ends up, or an
/// error when it climbs out of the root. Absolute targets resolve inside the root.
fn confine_link(entry: &[u8], target: &[u8]) -> Result<(), OciError> {
    if target.starts_with(b"/") {
        return Ok(());
    }
    let mut depth = components(entry).count().saturating_sub(1) as i64;
    for component in components(target) {
        match component {
            b"." => {}
            b".." => {
                depth -= 1;
                if depth < 0 {
                    return Err(unsafe_entry(format!(
                        "symlink {} resolves outside the root",
                        text(entry)
                    )));
                }
            }
            _ => depth += 1,
        }
    }
    Ok(())
}

fn relative(path: &[u8]) -> Result<(), OciError> {
    if path.starts_with(b"/") || components(path).any(|name| name == b"..") {
        return Err(unsafe_entry(format!(
            "{} is absolute or has a parent component",
            text(path)
        )));
    }
    Ok(())
}

fn text(path: &[u8]) -> Cow<'_, str> {
    String::from_utf8_lossy(path)
}

fn scan_tar(
    reader: impl Read,
    entries: &mut u64,
    bytes: &mut u64,
    limits: MaterializeLimits,
) -> Result<(), OciError> {
    let mut archive = tar::Archive::new(reader);
    for entry in archive.entries().map_err(|e| io_error("layer tar", e))? {
        let entry = entry.map_err(|e| io_error("layer tar", e))?;
        *entries += 1;
        *bytes = bytes.saturating_add(entry.header().size().unwrap_or(0));
        if *entries > limits.entries {
            return Err(OciError::Limit {
                context: "layer entries".into(),
                limit: limits.entries,
            });
        }
        if *bytes > limits.expanded_bytes {
            return Err(OciError::Limit {
                context: "expanded layer bytes".into(),
                limit: limits.expanded_bytes,
            });
        }
        let path = entry.path_bytes();
        relative(&path)?;
        use tar::EntryType as T;
        match entry.header().entry_type() {
            T::Regular | T::Directory | T::Continuous => {}
            T::Symlink => {
                let target = entry
                    .link_name_bytes()
                    .ok_or_else(|| unsafe_entry("symlink without target"))?;
                confine_link(&path, &target)?;
            }
            T::Link => {
                let target = entry
                    .link_name_bytes()
                    .ok_or_else(|| unsafe_entry("hardlink without target"))?;
                relative(&target)?;
            }
            // Materialization skips them: the guest mounts its own /dev over the image's.
            T::Char | T::Block | T::Fifo
                if components(&path).find(|name| *name != b".") == Some(b"dev") => {}
            other => {
                return Err(unsafe_entry(format!(
                    "unsupported entry type {other:?} at {}",
                    text(&path)
                )));
            }
        }
    }
    Ok(())
}

/// Reject a layer entry that escapes the root: absolute or `..` paths, links that resolve
/// outside it, hard links to absolute targets, and special files outside `dev`. Reads every layer once.
pub fn scan_oci_layers(
    path: impl AsRef<Path>,
    arch: GuestArch,
    oci: OciLimits,
    limits: MaterializeLimits,
) -> Result<(), OciError> {
    scan_oci_layers_at(&open_layout(path.as_ref())?, arch, oci, limits)
}

/// Scan layers from an already-open OCI layout directory.
pub fn scan_oci_layers_at(
    root: &LayoutDir,
    arch: GuestArch,
    oci: OciLimits,
    limits: MaterializeLimits,
) -> Result<(), OciError> {
    let (blobs, manifest, _, _, _) = metadata_at(root, arch, oci)?;
    let (mut entries, mut bytes) = (0u64, 0u64);
    for layer in &manifest.layers {
        let name = digest_hex(&layer.digest).ok_or_else(|| malformed("layer", "invalid digest"))?;
        let input = file(&blobs, name)?;
        let decoded: Box<dyn Read> = match layer.media_type.as_str() {
            "application/vnd.oci.image.layer.v1.tar" => Box::new(input),
            "application/vnd.oci.image.layer.v1.tar+gzip" => Box::new(MultiGzDecoder::new(input)),
            "application/vnd.oci.image.layer.v1.tar+zstd" => {
                if !(10..=31).contains(&limits.zstd_window_log_max) {
                    return Err(malformed("zstd window limit", "out of range"));
                }
                let mut decoder = zstd::stream::read::Decoder::new(input)
                    .map_err(|e| io_error("zstd decoder", e))?;
                decoder
                    .window_log_max(limits.zstd_window_log_max)
                    .map_err(|e| io_error("zstd window limit", e))?;
                Box::new(decoder)
            }
            other => {
                return Err(OciError::Unsupported {
                    context: "layer media type".into(),
                    detail: other.into(),
                });
            }
        };
        scan_tar(decoded, &mut entries, &mut bytes, limits)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "../tests/unit/describe.rs"]
mod tests;
