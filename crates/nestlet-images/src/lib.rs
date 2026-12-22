//! Local OCI layout verification and materialization.

mod input;
pub use input::{InputLimits, stage};

use std::{
    fmt,
    fs::File,
    io::{self, Read},
    path::Path,
};

use rustix::fs::{Mode, OFlags, open, openat};
use serde::Deserialize;
use sha2::{Digest, Sha256};

const INDEX: &str = "application/vnd.oci.image.index.v1+json";
const MANIFEST: &str = "application/vnd.oci.image.manifest.v1+json";
const CONFIG: &str = "application/vnd.oci.image.config.v1+json";
const LAYERS: &[&str] = &[
    "application/vnd.oci.image.layer.v1.tar",
    "application/vnd.oci.image.layer.v1.tar+gzip",
    "application/vnd.oci.image.layer.v1.tar+zstd",
];

/// CPU architecture of the Linux guest an image is selected for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GuestArch {
    Amd64,
    Arm64,
}

impl GuestArch {
    /// Architecture of the code running now. Both supported guests (QEMU on
    /// x86-64, Virtualization.framework on aarch64) share the host's architecture,
    /// and the guest preparation helper runs inside the guest.
    pub const fn native() -> Self {
        if cfg!(target_arch = "aarch64") {
            Self::Arm64
        } else {
            Self::Amd64
        }
    }

    /// The OCI `architecture` value.
    pub const fn oci_name(self) -> &'static str {
        match self {
            Self::Amd64 => "amd64",
            Self::Arm64 => "arm64",
        }
    }
}

impl fmt::Display for GuestArch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "linux/{}", self.oci_name())
    }
}

/// Per-call verification budgets, independent of any future extraction limits.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OciLimits {
    /// Maximum bytes in `index.json`.
    pub index_bytes: u64,
    /// Maximum bytes in the selected manifest.
    pub manifest_bytes: u64,
    /// Maximum bytes in the selected configuration.
    pub config_bytes: u64,
    /// Maximum number of layers in the selected manifest.
    pub layers: usize,
    /// Maximum bytes in each descriptor-addressed blob.
    pub blob_bytes: u64,
    /// Maximum actual bytes read across all descriptor-addressed blobs.
    pub total_blob_bytes: u64,
}

impl Default for OciLimits {
    fn default() -> Self {
        Self {
            index_bytes: 1024 * 1024,
            manifest_bytes: 4 * 1024 * 1024,
            config_bytes: 16 * 1024 * 1024,
            layers: 128,
            blob_bytes: 4 * 1024 * 1024 * 1024,
            total_blob_bytes: 16 * 1024 * 1024 * 1024,
        }
    }
}

/// Metadata observed during verification, not a snapshot or a materialized image.
#[derive(Debug)]
pub struct VerifiedOci {
    /// SHA-256 descriptor of the selected manifest.
    pub manifest_digest: String,
    /// Verified configuration JSON, including image execution defaults (never executed here).
    pub config: serde_json::Value,
    /// Number of verified layer blobs, in manifest order.
    pub layer_count: usize,
}

/// A verification failure with its input context.
#[derive(Debug)]
pub enum OciError {
    /// A required file could not be opened or read.
    Io { context: String, source: io::Error },
    /// JSON, a descriptor, or required OCI metadata was malformed.
    Malformed { context: String, reason: String },
    /// The media type or descriptor feature is unsupported.
    Unsupported { context: String, detail: String },
    /// No compatible platform, or configuration disagrees with the descriptor.
    Platform { detail: String },
    /// More than one compatible manifest was present.
    Ambiguous { platform: GuestArch },
    /// The actual blob digest differs from its descriptor.
    Digest { digest: String },
    /// The actual blob size differs from its descriptor.
    Size {
        digest: String,
        expected: u64,
        actual: u64,
    },
    /// A verification or materialization budget was exceeded.
    Limit { context: String, limit: u64 },
    /// The result was published at `destination` and is complete, but removing
    /// the private staging directory failed. Do not retry materialization: the
    /// destination exists. Remove the leftover staging directory (a sibling named
    /// `.nestlet-oci-*`) manually.
    PublishedCleanup {
        destination: std::path::PathBuf,
        source: io::Error,
    },
}

impl fmt::Display for OciError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { context, source } => write!(f, "{context}: {source}"),
            Self::Malformed { context, reason } => write!(f, "malformed {context}: {reason}"),
            Self::Unsupported { context, detail } => write!(f, "unsupported {context}: {detail}"),
            Self::Platform { detail } => write!(f, "OCI platform: {detail}"),
            Self::Ambiguous { platform } => write!(f, "multiple {platform} manifests"),
            Self::Digest { digest } => write!(f, "digest mismatch for {digest}"),
            Self::Size {
                digest,
                expected,
                actual,
            } => write!(
                f,
                "size mismatch for {digest}: expected {expected}, read {actual}"
            ),
            Self::Limit { context, limit } => {
                write!(f, "{context} exceeds limit {limit}")
            }
            Self::PublishedCleanup {
                destination,
                source,
            } => write!(
                f,
                "published {} but staging cleanup failed: {source}",
                destination.display()
            ),
        }
    }
}
impl std::error::Error for OciError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } | Self::PublishedCleanup { source, .. } => Some(source),
            _ => None,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Descriptor {
    media_type: String,
    digest: String,
    size: u64,
    platform: Option<Platform>,
    #[serde(default)]
    urls: Vec<String>,
}
#[derive(Deserialize)]
struct Platform {
    os: String,
    architecture: String,
    variant: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Index {
    schema_version: u32,
    media_type: Option<String>,
    manifests: Vec<Descriptor>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    schema_version: u32,
    media_type: Option<String>,
    config: Descriptor,
    layers: Vec<Descriptor>,
}
#[derive(Deserialize)]
struct Layout {
    #[serde(rename = "imageLayoutVersion")]
    version: String,
}
#[derive(Deserialize)]
struct ImageConfig {
    os: String,
    architecture: String,
    variant: Option<String>,
    rootfs: Rootfs,
}
#[derive(Deserialize)]
struct Rootfs {
    #[serde(rename = "type")]
    kind: String,
    diff_ids: Vec<String>,
}

fn malformed(context: &str, reason: impl ToString) -> OciError {
    OciError::Malformed {
        context: context.into(),
        reason: reason.to_string(),
    }
}
fn parse<T: for<'a> Deserialize<'a>>(bytes: &[u8], context: &str) -> Result<T, OciError> {
    serde_json::from_slice(bytes).map_err(|e| malformed(context, e))
}
fn io_error(context: &str, source: impl Into<io::Error>) -> OciError {
    OciError::Io {
        context: context.into(),
        source: source.into(),
    }
}
fn dir(parent: &impl std::os::fd::AsFd, name: &str) -> Result<File, OciError> {
    openat(
        parent,
        name,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map(File::from)
    .map_err(|e| io_error(name, e))
}
fn file(parent: &impl std::os::fd::AsFd, name: &str) -> Result<File, OciError> {
    let file = File::from(
        openat(
            parent,
            name,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|e| io_error(name, e))?,
    );
    if !file.metadata().map_err(|e| io_error(name, e))?.is_file() {
        return Err(malformed(name, "not a regular file"));
    }
    Ok(file)
}
fn bounded(mut file: File, max: u64, context: &str) -> Result<Vec<u8>, OciError> {
    let mut result = Vec::new();
    let mut buffer = [0; 8192];
    loop {
        let n = file.read(&mut buffer).map_err(|e| io_error(context, e))?;
        if n == 0 {
            return Ok(result);
        }
        if (result.len() as u64)
            .checked_add(n as u64)
            .is_none_or(|len| len > max)
        {
            return Err(OciError::Limit {
                context: context.into(),
                limit: max,
            });
        }
        result.extend_from_slice(&buffer[..n]);
    }
}
fn digest_hex(digest: &str) -> Option<&str> {
    let hex = digest.strip_prefix("sha256:")?;
    (hex.len() == 64
        && hex
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
    .then_some(hex)
}
fn descriptor(d: &Descriptor, context: &str, allowed: &[&str]) -> Result<(), OciError> {
    if !allowed.contains(&d.media_type.as_str()) {
        return Err(OciError::Unsupported {
            context: context.into(),
            detail: d.media_type.clone(),
        });
    }
    if digest_hex(&d.digest).is_none() {
        return Err(malformed(context, "expected lowercase sha256 digest"));
    }
    // `data`, an embedded copy of the content, is not even read: the blob itself is, and verified.
    if !d.urls.is_empty() {
        return Err(OciError::Unsupported {
            context: context.into(),
            detail: "external URLs".into(),
        });
    }
    Ok(())
}
fn blob(
    dir: &File,
    d: &Descriptor,
    max: u64,
    total: &mut u64,
    total_max: u64,
    collect: bool,
) -> Result<Vec<u8>, OciError> {
    let name = digest_hex(&d.digest).ok_or_else(|| malformed("descriptor", "invalid digest"))?;
    let mut file = file(dir, name)?;
    let mut hash = Sha256::new();
    let mut size = 0u64;
    let mut bytes = Vec::new();
    let mut buffer = [0; 65536];
    loop {
        let n = file.read(&mut buffer).map_err(|e| io_error(&d.digest, e))?;
        if n == 0 {
            break;
        }
        size = size.checked_add(n as u64).ok_or_else(|| OciError::Limit {
            context: d.digest.clone(),
            limit: max,
        })?;
        *total = total.checked_add(n as u64).ok_or_else(|| OciError::Limit {
            context: "total blobs".into(),
            limit: total_max,
        })?;
        if size > max {
            return Err(OciError::Limit {
                context: d.digest.clone(),
                limit: max,
            });
        }
        if *total > total_max {
            return Err(OciError::Limit {
                context: "total blobs".into(),
                limit: total_max,
            });
        }
        hash.update(&buffer[..n]);
        if collect {
            bytes.extend_from_slice(&buffer[..n]);
        }
    }
    if size != d.size {
        return Err(OciError::Size {
            digest: d.digest.clone(),
            expected: d.size,
            actual: size,
        });
    }
    if format!("{:x}", hash.finalize()) != name {
        return Err(OciError::Digest {
            digest: d.digest.clone(),
        });
    }
    Ok(bytes)
}
fn schema(
    version: u32,
    media: Option<&str>,
    expected: &str,
    context: &str,
) -> Result<(), OciError> {
    if version != 2 {
        return Err(malformed(context, "schemaVersion must be 2"));
    }
    if media.is_some_and(|m| m != expected) {
        return Err(OciError::Unsupported {
            context: context.into(),
            detail: media.unwrap().into(),
        });
    }
    Ok(())
}
fn supported(p: &Platform, arch: GuestArch) -> bool {
    p.os == "linux"
        && p.architecture == arch.oci_name()
        && p.variant.as_deref().is_none_or(|v| v.is_empty())
}

fn open_layout(path: &Path) -> Result<File, OciError> {
    Ok(File::from(
        open(
            path,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|e| io_error("OCI layout", e))?,
    ))
}

fn metadata(
    path: &Path,
    arch: GuestArch,
    limits: OciLimits,
) -> Result<(File, Manifest, Rootfs, VerifiedOci, u64), OciError> {
    metadata_at(&open_layout(path)?, arch, limits)
}

fn metadata_at(
    root: &File,
    arch: GuestArch,
    limits: OciLimits,
) -> Result<(File, Manifest, Rootfs, VerifiedOci, u64), OciError> {
    let layout: Layout = parse(
        &bounded(file(root, "oci-layout")?, 4096, "oci-layout")?,
        "oci-layout",
    )?;
    if layout.version != "1.0.0" {
        return Err(OciError::Unsupported {
            context: "layout version".into(),
            detail: layout.version,
        });
    }
    let index: Index = parse(
        &bounded(file(root, "index.json")?, limits.index_bytes, "index.json")?,
        "index.json",
    )?;
    schema(
        index.schema_version,
        index.media_type.as_deref(),
        INDEX,
        "index",
    )?;
    let blobs = dir(&dir(root, "blobs")?, "sha256")?;
    let mut total = 0;
    let mut selected = None;
    let mut seen: Vec<&Descriptor> = Vec::new();
    for d in &index.manifests {
        if d.platform.as_ref().is_some_and(|p| !supported(p, arch)) {
            continue;
        }
        // Several index entries (for example tags) may name one manifest.
        if seen
            .iter()
            .any(|s| s.digest == d.digest && s.size == d.size)
        {
            continue;
        }
        seen.push(d);
        descriptor(d, "manifest descriptor", &[MANIFEST])?;
        let manifest_bytes = blob(
            &blobs,
            d,
            limits.manifest_bytes.min(limits.blob_bytes),
            &mut total,
            limits.total_blob_bytes,
            true,
        )?;
        let manifest: Manifest = parse(&manifest_bytes, "manifest")?;
        schema(
            manifest.schema_version,
            manifest.media_type.as_deref(),
            MANIFEST,
            "manifest",
        )?;
        descriptor(&manifest.config, "config descriptor", &[CONFIG])?;
        let config_bytes = blob(
            &blobs,
            &manifest.config,
            limits.config_bytes.min(limits.blob_bytes),
            &mut total,
            limits.total_blob_bytes,
            true,
        )?;
        let config: ImageConfig = parse(&config_bytes, "config")?;
        let compatible = config.os == "linux"
            && config.architecture == arch.oci_name()
            && config.variant.as_deref().is_none_or(|v| v.is_empty());
        if !compatible {
            if d.platform.is_some() {
                return Err(OciError::Platform {
                    detail: format!("configuration does not match {arch} descriptor"),
                });
            }
            continue;
        }
        if selected.is_some() {
            return Err(OciError::Ambiguous { platform: arch });
        }
        selected = Some((d, manifest, config, config_bytes));
    }
    let (selected, manifest, config, config_bytes) =
        selected.ok_or_else(|| OciError::Platform {
            detail: format!("no unambiguous {arch} manifest"),
        })?;
    if manifest.layers.len() > limits.layers {
        return Err(OciError::Limit {
            context: "layer count".into(),
            limit: limits.layers as u64,
        });
    }
    for d in &manifest.layers {
        descriptor(d, "layer descriptor", LAYERS)?;
    }
    if config.rootfs.kind != "layers"
        || config.rootfs.diff_ids.len() != manifest.layers.len()
        || config
            .rootfs
            .diff_ids
            .iter()
            .any(|d| digest_hex(d).is_none())
    {
        return Err(malformed("config rootfs", "invalid type or layer diff_ids"));
    }
    let verified = VerifiedOci {
        manifest_digest: selected.digest.clone(),
        config: parse(&config_bytes, "config")?,
        layer_count: manifest.layers.len(),
    };
    Ok((blobs, manifest, config.rootfs, verified, total))
}

/// Image configuration selected without verifying layer contents.
///
/// It cannot be used where a fully verified image is required:
/// ```compile_fail
/// fn require_verified(_: nestlet_images::VerifiedOci) {}
/// fn use_metadata(metadata: nestlet_images::ImageMetadata) {
///     require_verified(metadata);
/// }
/// ```
#[derive(Debug)]
pub struct ImageMetadata {
    pub config: serde_json::Value,
}

/// Read bounded image metadata for command defaults without verifying layers.
pub fn image_metadata(path: &Path, arch: GuestArch) -> Result<ImageMetadata, OciError> {
    metadata(path, arch, OciLimits::default()).map(|(_, _, _, image, _)| ImageMetadata {
        config: image.config,
    })
}

/// Verify a local OCI image layout for the controlled Linux guest of `arch`.
///
/// Reads metadata into bounded memory and hashes layers incrementally; it never
/// writes, contacts a registry, extracts layers, or runs image commands. Files
/// and directories in the layout may not be symlinks. The returned metadata
/// describes bytes observed during this call only: concurrent mutation and later
/// reopening can change input. It is not a snapshot, authorization to extract,
/// archive safety validation, or a security approval.
pub fn verify_oci_layout(
    path: impl AsRef<Path>,
    arch: GuestArch,
    limits: OciLimits,
) -> Result<VerifiedOci, OciError> {
    let (blobs, manifest, _, verified, mut total) = metadata(path.as_ref(), arch, limits)?;
    for d in &manifest.layers {
        blob(
            &blobs,
            d,
            limits.blob_bytes,
            &mut total,
            limits.total_blob_bytes,
            false,
        )?;
    }
    Ok(verified)
}

mod limits;
pub use limits::MaterializeLimits;
mod describe;
pub use describe::{
    Described, LayerInfo, describe_oci_layout, describe_oci_layout_at, scan_oci_layers,
    scan_oci_layers_at,
};
// Extraction needs Linux `openat2`; it runs only inside the Linux guest.
#[cfg(target_os = "linux")]
mod materialize;
#[cfg(target_os = "linux")]
pub use materialize::materialize_oci_layout;
