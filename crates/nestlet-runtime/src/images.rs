//! A local catalog of verified OCI images.
//!
//! Layout under `<store>/images`: `layouts/<hex>/` (an OCI layout directory), `layouts/<hex>.json`
//! (written last, so a manifest means the image is published), `tags.json` (tag to digest),
//! `pins/<hex>` (lock files held by users of an image), `sessions/` (one private staging
//! directory per running host, see [`StagingArea`]), `tmp/` (what a host that predates
//! sessions left behind) and `.lock`, which serializes changes across threads and processes.
//! An image is named by the digest of its manifest; a tag is a mutable pointer to one.
//! Content is verified before it is published and never changes afterwards. Hosts may share a
//! catalog: nothing a host stages is visible to another, and only the lock-protected steps
//! change shared files.
use crate::host_grpc::reason::{self, ErrorReason};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};

use nestlet_images::{
    GuestArch, LayerInfo, MaterializeLimits, OciError, OciLimits, describe_oci_layout,
    describe_oci_layout_at, scan_oci_layers_at,
};
use rustix::fs::FlockOperation;
use serde::{Deserialize, Serialize};

use crate::Reference;
use crate::flock::{Locked, try_lock};
use crate::system_disks::{StagingArea, random_hex};

#[derive(Clone, Copy, Debug)]
pub struct ImageLimits {
    /// Largest archive `load` accepts.
    pub max_archive_bytes: u64,
    /// Most entries in one archive.
    pub max_archive_entries: u64,
}

impl Default for ImageLimits {
    fn default() -> Self {
        Self {
            max_archive_bytes: 16 << 30,
            max_archive_entries: 100_000,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ImageInfo {
    /// `sha256:<hex>` of the manifest.
    pub digest: String,
    pub tags: Vec<String>,
    pub size_bytes: u64,
    /// Zero when the config records no creation time.
    pub created_unix_ms: i64,
    pub os: String,
    pub architecture: String,
}

#[derive(Clone, Debug)]
pub struct ImageDetail {
    pub info: ImageInfo,
    pub layers: Vec<LayerInfo>,
    pub config_json: String,
}

#[derive(Debug, Default, Eq, PartialEq)]
pub struct Pruned {
    pub removed: Vec<String>,
    pub reclaimed_bytes: u64,
}

/// Keeps an image from being removed or pruned while it is alive.
#[derive(Debug)]
pub struct ImagePin {
    digest: String,
    layout: PathBuf,
    _lock: Locked,
}

impl ImagePin {
    pub fn digest(&self) -> &str {
        &self.digest
    }

    /// The OCI layout directory.
    pub fn layout(&self) -> &Path {
        &self.layout
    }
}

#[derive(Serialize, Deserialize)]
struct Meta {
    digest: String,
    size_bytes: u64,
    created_unix_ms: i64,
    os: String,
    architecture: String,
    layers: Vec<MetaLayer>,
    config_json: String,
    /// It came from a registry, so it can be pulled again.
    #[serde(default)]
    pulled: bool,
}

#[derive(Serialize, Deserialize)]
struct MetaLayer {
    digest: String,
    size: u64,
    media_type: String,
}

#[derive(Default, Serialize, Deserialize)]
struct Tags {
    tags: BTreeMap<String, String>,
    /// The user who made each tag in `tags` on a system host; a tag without an entry is root's.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    owners: BTreeMap<String, u32>,
    /// The tags a pull made. Any other is a name someone chose, which a pull cannot give back.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pulled: BTreeSet<String>,
}

/// Who changes the catalog. A tag may be moved or removed by the user who made it and by root;
/// a tag a registry pull made is root's, and a pull may move any tag (the registry is the
/// authority). Removing an image's content and pruning are root's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Actor {
    /// A user host: one user, nothing to protect from anyone.
    Unrestricted,
    /// A pull from a registry.
    Registry,
    /// A user of a system host.
    User(u32),
}

impl Actor {
    fn is_root(self) -> bool {
        matches!(self, Self::Unrestricted | Self::Registry | Self::User(0))
    }
}

impl Tags {
    /// Whether `actor` may move or remove `tag`.
    fn check(&self, tag: &str, actor: Actor) -> io::Result<()> {
        let owner = self.owners.get(tag).copied();
        if actor.is_root()
            || !self.tags.contains_key(tag)
            || matches!(actor, Actor::User(uid) if owner == Some(uid))
        {
            return Ok(());
        }
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("tag {tag} belongs to another user"),
        ))
    }

    fn remove(&mut self, tag: &str) {
        self.tags.remove(tag);
        self.owners.remove(tag);
        self.pulled.remove(tag);
    }

    /// Remove every tag of an image that is going away.
    fn forget(&mut self, digest: &str) {
        self.tags.retain(|_, target| target != digest);
        self.owners.retain(|tag, _| self.tags.contains_key(tag));
        self.pulled.retain(|tag| self.tags.contains_key(tag));
    }

    /// Point `tag` at `digest`, owned by `actor`.
    fn set(&mut self, tag: &str, digest: String, actor: Actor) {
        self.tags.insert(tag.to_owned(), digest);
        if actor == Actor::Registry {
            self.pulled.insert(tag.to_owned());
        } else {
            self.pulled.remove(tag);
        }
        match actor {
            Actor::User(uid) if uid != 0 => self.owners.insert(tag.to_owned(), uid),
            _ => self.owners.remove(tag),
        };
    }
}

#[derive(Debug)]
pub struct ImageCatalog {
    root: PathBuf,
    host_id: String,
    limits: ImageLimits,
    staging: StagingArea,
}

fn invalid(text: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, text.into())
}

fn not_found(reference: &str) -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, format!("no image {reference}"))
}

fn verification(error: OciError) -> io::Error {
    reason::io_error(
        io::ErrorKind::InvalidInput,
        ErrorReason::ImageVerificationFailed,
        format!("image verification failed: {error}"),
        &[],
    )
}

fn private_dir(path: &Path) -> io::Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
}

fn hex_of(digest: &str) -> Option<&str> {
    let hex = digest.strip_prefix("sha256:")?;
    (hex.len() == 64 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))).then_some(hex)
}

/// A reference without a digest to the name the catalog stores it under: Docker's short form
/// (`alpine:latest`, `acme/app:1.2`), so `alpine`, `docker.io/library/alpine:latest` and a pulled
/// `alpine` are one tag. A digest is not a tag.
pub fn normalize_tag(tag: &str) -> io::Result<String> {
    Reference::parse(tag)
        .ok()
        .and_then(|reference| reference.tag_name())
        .filter(|name| !name.starts_with("sha256:"))
        .ok_or_else(|| invalid(format!("invalid image tag {tag:?}")))
}

/// Seconds since the epoch of an RFC 3339 UTC or offset timestamp, in milliseconds.
fn unix_ms(text: &str) -> Option<i64> {
    let (date, rest) = text.split_once('T')?;
    let mut d = date.split('-');
    let (y, m, day): (i64, i64, i64) = (
        d.next()?.parse().ok()?,
        d.next()?.parse().ok()?,
        d.next()?.parse().ok()?,
    );
    let split = rest.find(['Z', '+', '-'])?;
    let (clock, zone) = rest.split_at(split);
    let mut c = clock.split(':');
    let (h, mi): (i64, i64) = (c.next()?.parse().ok()?, c.next()?.parse().ok()?);
    let seconds: f64 = c.next()?.parse().ok()?;
    let offset = match zone {
        "Z" => 0,
        zone => {
            let sign = if zone.starts_with('-') { -1 } else { 1 };
            let (oh, om) = zone[1..].split_once(':')?;
            sign * (oh.parse::<i64>().ok()? * 3600 + om.parse::<i64>().ok()? * 60)
        }
    };
    // Days from the civil date (Howard Hinnant's algorithm).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + day - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    Some(((days * 86_400 + h * 3600 + mi * 60 - offset) as f64 * 1000.0 + seconds * 1000.0) as i64)
}

fn dir_size(path: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(path) else {
        return 0;
    };
    entries
        .flatten()
        .map(|entry| match entry.metadata() {
            Ok(meta) if meta.is_dir() => dir_size(&entry.path()),
            Ok(meta) => meta.len(),
            Err(_) => 0,
        })
        .sum()
}

impl ImageCatalog {
    /// Open or create the catalog under a system disk store root. Staging of hosts that are
    /// gone is swept; staging of running hosts is left alone.
    pub fn open(store_root: &Path, limits: ImageLimits) -> io::Result<Self> {
        Self::open_at(store_root, limits, true)
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn open_embedded(
        storage: &crate::RuntimeStorage,
        limits: ImageLimits,
    ) -> io::Result<Self> {
        Self::open_at(&storage.logical_root(), limits, false)
    }

    fn open_at(store_root: &Path, limits: ImageLimits, canonicalize: bool) -> io::Result<Self> {
        let root = store_root.join("images");
        for sub in ["layouts", "pins", "tmp"] {
            private_dir(&root.join(sub))?;
        }
        let root = if canonicalize {
            fs::canonicalize(root)?
        } else {
            root
        };
        let staging = StagingArea::open(&root.join("sessions"))?;
        let mut catalog = Self {
            root,
            host_id: String::new(),
            limits,
            staging,
        };
        let _guard = catalog.guard()?;
        // The identity is created once, by whichever host gets here first.
        catalog.host_id = match fs::read_to_string(catalog.root.join("host-id")) {
            Ok(id) if id.len() == 32 => id,
            _ => {
                let id = random_hex(16)?;
                let staged = catalog.staging.unique("host-id");
                fs::write(&staged, &id)?;
                fs::rename(staged, catalog.root.join("host-id"))?;
                id
            }
        };
        // `tmp` only holds what a host from before sessions left behind; such a host must be
        // stopped before another opens its catalog.
        for entry in fs::read_dir(catalog.root.join("tmp"))? {
            let path = entry?.path();
            if path.is_dir() {
                fs::remove_dir_all(path)?;
            } else {
                fs::remove_file(path)?;
            }
        }
        Ok(catalog)
    }

    pub fn host_id(&self) -> &str {
        &self.host_id
    }

    pub fn limits(&self) -> ImageLimits {
        self.limits
    }

    /// A fresh path for staging an archive, in this host's staging directory of the catalog.
    pub fn staging_file(&self) -> io::Result<PathBuf> {
        Ok(self.staging.unique("upload.tar"))
    }

    fn guard(&self) -> io::Result<Locked> {
        let file = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(self.root.join(".lock"))?;
        Ok(Locked::new(file, FlockOperation::LockExclusive)?)
    }

    fn layout(&self, hex: &str) -> PathBuf {
        self.root.join("layouts").join(hex)
    }

    fn meta_path(&self, hex: &str) -> PathBuf {
        self.root.join("layouts").join(format!("{hex}.json"))
    }

    fn tags(&self) -> io::Result<Tags> {
        match fs::read(self.root.join("tags.json")) {
            Ok(bytes) => serde_json::from_slice::<Tags>(&bytes)
                .map(|mut tags| {
                    // Catalogs written before one canonical form kept pulled tags fully qualified.
                    tags.tags = std::mem::take(&mut tags.tags)
                        .into_iter()
                        .map(|(tag, digest)| (normalize_tag(&tag).unwrap_or(tag), digest))
                        .collect();
                    tags
                })
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("tags.json: {e}"))),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Tags::default()),
            Err(error) => Err(error),
        }
    }

    fn save_tags(&self, tags: &Tags) -> io::Result<()> {
        let path = self.root.join("tags.json");
        // Callers hold the lock, so the name is not contended; the area is this host's own.
        let temporary = self.staging.dir().join("tags.json");
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&temporary)?;
        file.write_all(&serde_json::to_vec_pretty(tags).map_err(io::Error::other)?)?;
        file.sync_all()?;
        fs::rename(temporary, path)
    }

    fn meta(&self, hex: &str) -> io::Result<Meta> {
        let bytes = fs::read(self.meta_path(hex))?;
        serde_json::from_slice(&bytes)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("image {hex}: {e}")))
    }

    fn info(&self, meta: &Meta, tags: &Tags) -> ImageInfo {
        ImageInfo {
            digest: meta.digest.clone(),
            tags: tags
                .tags
                .iter()
                .filter(|(_, digest)| **digest == meta.digest)
                .map(|(tag, _)| tag.clone())
                .collect(),
            size_bytes: meta.size_bytes,
            created_unix_ms: meta.created_unix_ms,
            os: meta.os.clone(),
            architecture: meta.architecture.clone(),
        }
    }

    /// The hex of the digest a reference names: a digest as typed or the target of a tag.
    fn resolve(&self, reference: &str, tags: &Tags) -> io::Result<String> {
        // An image ID, or a reference pinned by digest (`name@sha256:...`), whose name the digest outranks.
        let digest = match reference.split_once('@') {
            Some((_, digest)) => Some(digest),
            None => reference.starts_with("sha256:").then_some(reference),
        };
        let hex = if let Some(digest) = digest {
            hex_of(digest)
                .ok_or_else(|| invalid(format!("invalid image digest {reference:?}")))?
                .to_owned()
        } else {
            let tag = normalize_tag(reference)?;
            let digest = tags.tags.get(&tag).ok_or_else(|| not_found(reference))?;
            hex_of(digest)
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "corrupt tag"))?
                .to_owned()
        };
        if self.meta_path(&hex).is_file() {
            Ok(hex)
        } else {
            Err(not_found(reference))
        }
    }

    /// Whether the catalog holds what `reference` names.
    pub fn contains(&self, reference: &str) -> io::Result<bool> {
        match self.resolve(reference, &self.tags()?) {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Unpack an OCI layout archive into `staging`, which must not exist.
    fn unpack(&self, archive: &Path, staging: &Path) -> io::Result<()> {
        let file = File::open(archive)?;
        if file.metadata()?.len() > self.limits.max_archive_bytes {
            return Err(io::Error::new(
                io::ErrorKind::StorageFull,
                "the archive is larger than the host accepts",
            ));
        }
        private_dir(staging)?;
        let mut seen = HashSet::new();
        let (mut entries, mut bytes) = (0u64, 0u64);
        for entry in tar::Archive::new(file).entries()? {
            let mut entry = entry?;
            entries += 1;
            bytes += entry.header().size()?;
            if entries > self.limits.max_archive_entries || bytes > self.limits.max_archive_bytes {
                return Err(io::Error::new(
                    io::ErrorKind::StorageFull,
                    "the archive has too many or too large entries",
                ));
            }
            let mut relative = PathBuf::new();
            for component in entry.path()?.components() {
                match component {
                    Component::Normal(part) => relative.push(part),
                    Component::CurDir => {}
                    _ => return Err(invalid("an archive path is absolute or has `..`")),
                }
            }
            let owned: Vec<String> = relative
                .iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect();
            let parts: Vec<&str> = owned.iter().map(String::as_str).collect();
            let shape = match (entry.header().entry_type(), parts.as_slice()) {
                (tar::EntryType::Directory, []) => continue,
                (tar::EntryType::Directory, ["blobs"] | ["blobs", "sha256"]) => true,
                (tar::EntryType::Regular, ["oci-layout" | "index.json"]) => false,
                (tar::EntryType::Regular, ["blobs", "sha256", name])
                    if hex_of(&format!("sha256:{name}")).is_some() =>
                {
                    false
                }
                _ => {
                    return Err(invalid(format!(
                        "{} is not part of an OCI layout archive",
                        relative.display()
                    )));
                }
            };
            if !seen.insert(relative.clone()) {
                return Err(invalid(format!("{} appears twice", relative.display())));
            }
            let target = staging.join(&relative);
            if shape {
                private_dir(&target)?;
            } else {
                if let Some(parent) = target.parent() {
                    private_dir(parent)?;
                }
                let mut out = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(&target)?;
                io::copy(&mut entry, &mut out)?;
                out.sync_all()?;
            }
        }
        Ok(())
    }

    /// Verify `archive` (an OCI layout tar) and add it to the catalog, tagging it when `tag` is
    /// given. Nothing is added unless every digest, size and layer entry checks out.
    pub fn load(&self, archive: &Path, tag: Option<&str>, actor: Actor) -> io::Result<ImageInfo> {
        let tag = tag.map(normalize_tag).transpose()?;
        let staging = self.staging_file()?.with_extension("layout");
        let result = self.load_staged(archive, &staging, tag.as_deref(), actor);
        let _ = fs::remove_dir_all(&staging);
        result
    }

    fn load_staged(
        &self,
        archive: &Path,
        staging: &Path,
        tag: Option<&str>,
        actor: Actor,
    ) -> io::Result<ImageInfo> {
        self.unpack(archive, staging)?;
        self.publish(staging, tag, actor, false)
            .map(|(info, _)| info)
    }

    /// A fresh path under this host's staging area of the catalog, not yet created, for a layout
    /// a caller assembles itself (a pull) before `import_layout`.
    pub fn staging_layout(&self) -> io::Result<PathBuf> {
        Ok(self.staging_file()?.with_extension("layout"))
    }

    /// Verify an OCI layout directory the caller assembled under `staging_layout` and add it
    /// like `load` does. The staging directory is removed whatever the outcome.
    pub fn import_layout(
        &self,
        staging: &Path,
        tag: Option<&str>,
        actor: Actor,
    ) -> io::Result<ImageInfo> {
        self.import(staging, tag, actor, false)
            .map(|(info, _)| info)
    }

    /// Like `import_layout`, for a pull: the image comes back held, so that nobody evicts it
    /// before a machine starts from it.
    pub(crate) fn import_pulled(
        &self,
        staging: &Path,
        tag: Option<&str>,
    ) -> io::Result<(ImageInfo, ImagePin)> {
        let (info, pin) = self.import(staging, tag, Actor::Registry, true)?;
        Ok((info, pin.expect("asked to hold it")))
    }

    fn import(
        &self,
        staging: &Path,
        tag: Option<&str>,
        actor: Actor,
        hold: bool,
    ) -> io::Result<(ImageInfo, Option<ImagePin>)> {
        let result = tag
            .map(normalize_tag)
            .transpose()
            .and_then(|tag| self.publish(staging, tag.as_deref(), actor, hold));
        let _ = fs::remove_dir_all(staging);
        result
    }

    /// Add a verified layout; with `hold`, pin the image before the catalog is unlocked.
    fn publish(
        &self,
        staging: &Path,
        tag: Option<&str>,
        actor: Actor,
        hold: bool,
    ) -> io::Result<(ImageInfo, Option<ImagePin>)> {
        let arch = GuestArch::native();
        let layout = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(staging)?;
        let described =
            describe_oci_layout_at(&layout, arch, OciLimits::default()).map_err(verification)?;
        scan_oci_layers_at(
            &layout,
            arch,
            OciLimits::default(),
            MaterializeLimits::default(),
        )
        .map_err(verification)?;
        let hex = hex_of(&described.manifest_digest)
            .ok_or_else(|| invalid("the manifest digest is malformed"))?
            .to_owned();
        let _guard = self.guard()?;
        // Before anything is published: a refused tag leaves no image behind.
        if let Some(tag) = tag {
            self.tags()?.check(tag, actor)?;
        }
        if !self.meta_path(&hex).is_file() {
            let published = self.layout(&hex);
            // A layout without metadata is left over from a crash after the rename.
            let _ = fs::remove_dir_all(&published);
            fs::rename(staging, &published)?;
            let field = |name: &str| {
                described.config[name]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned()
            };
            let meta = Meta {
                digest: described.manifest_digest.clone(),
                size_bytes: described.config_size
                    + described.layers.iter().map(|l| l.size).sum::<u64>(),
                created_unix_ms: described.config["created"]
                    .as_str()
                    .and_then(unix_ms)
                    .unwrap_or(0),
                os: field("os"),
                architecture: field("architecture"),
                layers: described
                    .layers
                    .iter()
                    .map(|l| MetaLayer {
                        digest: l.digest.clone(),
                        size: l.size,
                        media_type: l.media_type.clone(),
                    })
                    .collect(),
                config_json: described.config.to_string(),
                pulled: actor == Actor::Registry,
            };
            let written = self.write_meta(&hex, &meta);
            if let Err(error) = written {
                let _ = fs::remove_dir_all(&published);
                return Err(error);
            }
        } else if actor != Actor::Registry {
            // Someone brought it themselves: from now on it is not only a copy of a registry's.
            let mut meta = self.meta(&hex)?;
            if meta.pulled {
                meta.pulled = false;
                self.write_meta(&hex, &meta)?;
            }
        }
        let mut tags = self.tags()?;
        if let Some(tag) = tag {
            tags.set(tag, described.manifest_digest, actor);
            self.save_tags(&tags)?;
        }
        let pin = hold.then(|| self.hold(&hex)).transpose()?;
        Ok((self.info(&self.meta(&hex)?, &tags), pin))
    }

    /// Complete before it has its name: another host reads metadata without the lock, and its
    /// presence means the image is published.
    fn write_meta(&self, hex: &str, meta: &Meta) -> io::Result<()> {
        let staged = self.staging.unique("meta.json");
        let written = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&staged)
            .and_then(|mut file| {
                file.write_all(&serde_json::to_vec_pretty(meta).map_err(io::Error::other)?)?;
                file.sync_all()
            })
            .and_then(|()| fs::rename(&staged, self.meta_path(hex)));
        if written.is_err() {
            let _ = fs::remove_file(&staged);
        }
        written
    }

    /// Publishes `layer` (an uncompressed tar of changes) on top of the image `source` as a
    /// new image, tagged with `tag`. Nothing is added unless the result verifies like any
    /// other image; the source and its tags are untouched. `created` is an RFC 3339 time.
    pub fn commit_layer(
        &self,
        source: &str,
        layer: &Path,
        tag: &str,
        created: &str,
        actor: Actor,
    ) -> io::Result<ImageInfo> {
        let tag = normalize_tag(tag)?;
        let pin = self.pin(source)?;
        let from = pin.layout();
        let described = describe_oci_layout(from, GuestArch::native(), OciLimits::default())
            .map_err(verification)?;
        let blob = |root: &Path, digest: &str| -> io::Result<PathBuf> {
            let hex =
                hex_of(digest).ok_or_else(|| invalid("a digest in the image is malformed"))?;
            Ok(root.join("blobs/sha256").join(hex))
        };
        let read_json = |digest: &str| -> io::Result<serde_json::Value> {
            serde_json::from_slice(&fs::read(blob(from, digest)?)?)
                .map_err(|error| invalid(format!("image metadata: {error}")))
        };
        let mut manifest = read_json(&described.manifest_digest)?;
        let config_digest = manifest["config"]["digest"]
            .as_str()
            .ok_or_else(|| invalid("the image manifest has no config"))?
            .to_owned();
        let mut config = read_json(&config_digest)?;

        let staging = self.staging_layout()?;
        let built = (|| -> io::Result<()> {
            fs::create_dir_all(staging.join("blobs/sha256"))?;
            let put = |digest: &str, from_file: &Path| -> io::Result<()> {
                let to = blob(&staging, digest)?;
                if to.exists() {
                    return Ok(());
                }
                fs::hard_link(from_file, &to).or_else(|_| fs::copy(from_file, &to).map(|_| ()))
            };
            for l in &described.layers {
                put(&l.digest, &blob(from, &l.digest)?)?;
            }
            // The layer is hashed once: its digest is the blob name and the new diff ID.
            let (layer_digest, layer_size) = {
                use sha2::{Digest, Sha256};
                let mut file = File::open(layer)?;
                let mut hash = Sha256::new();
                let size = io::copy(&mut file, &mut hash)?;
                (format!("sha256:{:x}", hash.finalize()), size)
            };
            put(&layer_digest, layer)?;
            let rootfs = config["rootfs"]["diff_ids"]
                .as_array_mut()
                .ok_or_else(|| invalid("the image config has no diff IDs"))?;
            rootfs.push(layer_digest.clone().into());
            if let Some(history) = config["history"].as_array_mut() {
                history.push(serde_json::json!({
                    "created": created,
                    "created_by": "nestlet commit",
                }));
            }
            config["created"] = created.into();
            let write_blob = |value: &serde_json::Value| -> io::Result<(String, u64)> {
                use sha2::{Digest, Sha256};
                let bytes = serde_json::to_vec(value).map_err(io::Error::other)?;
                let digest = format!("sha256:{:x}", Sha256::digest(&bytes));
                fs::write(blob(&staging, &digest)?, &bytes)?;
                Ok((digest, bytes.len() as u64))
            };
            let (new_config, config_size) = write_blob(&config)?;
            manifest["config"]["digest"] = new_config.into();
            manifest["config"]["size"] = config_size.into();
            manifest["layers"]
                .as_array_mut()
                .ok_or_else(|| invalid("the image manifest has no layers"))?
                .push(serde_json::json!({
                    "mediaType": "application/vnd.oci.image.layer.v1.tar",
                    "digest": layer_digest,
                    "size": layer_size,
                }));
            let (new_manifest, manifest_size) = write_blob(&manifest)?;
            fs::write(
                staging.join("oci-layout"),
                br#"{"imageLayoutVersion":"1.0.0"}"#,
            )?;
            fs::write(
                staging.join("index.json"),
                serde_json::to_vec(&serde_json::json!({
                    "schemaVersion": 2,
                    "manifests": [{
                        "mediaType": "application/vnd.oci.image.manifest.v1+json",
                        "digest": new_manifest,
                        "size": manifest_size,
                    }],
                }))
                .map_err(io::Error::other)?,
            )
        })();
        match built {
            Ok(()) => self.import_layout(&staging, Some(&tag), actor),
            Err(error) => {
                let _ = fs::remove_dir_all(&staging);
                Err(error)
            }
        }
    }

    pub fn list(&self) -> io::Result<Vec<ImageInfo>> {
        let tags = self.tags()?;
        let mut images = Vec::new();
        for entry in fs::read_dir(self.root.join("layouts"))? {
            let name = entry?.file_name().to_string_lossy().into_owned();
            if let Some(hex) = name.strip_suffix(".json") {
                match self.meta(hex) {
                    Ok(meta) => images.push(self.info(&meta, &tags)),
                    // Removed since the directory was read.
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error),
                }
            }
        }
        images.sort_by(|a, b| a.digest.cmp(&b.digest));
        Ok(images)
    }

    pub fn inspect(&self, reference: &str) -> io::Result<ImageDetail> {
        let tags = self.tags()?;
        let meta = self.meta(&self.resolve(reference, &tags)?)?;
        Ok(ImageDetail {
            info: self.info(&meta, &tags),
            layers: meta
                .layers
                .iter()
                .map(|l| LayerInfo {
                    digest: l.digest.clone(),
                    size: l.size,
                    media_type: l.media_type.clone(),
                })
                .collect(),
            config_json: meta.config_json,
        })
    }

    /// Whether `actor` may point `tag` at something now; a build or commit asks before it works.
    pub fn may_tag(&self, tag: &str, actor: Actor) -> io::Result<()> {
        self.tags()?.check(tag, actor)
    }

    pub fn tag(&self, reference: &str, tag: &str, actor: Actor) -> io::Result<ImageInfo> {
        let tag = normalize_tag(tag)?;
        let _guard = self.guard()?;
        let mut tags = self.tags()?;
        let hex = self.resolve(reference, &tags)?;
        let meta = self.meta(&hex)?;
        tags.check(&tag, actor)?;
        tags.set(&tag, meta.digest.clone(), actor);
        self.save_tags(&tags)?;
        Ok(self.info(&meta, &tags))
    }

    /// Take a shared hold on an image for a machine; removal and pruning respect it.
    pub fn pin(&self, reference: &str) -> io::Result<ImagePin> {
        // Under the catalog lock, so a removal cannot delete the image between finding it and
        // holding it.
        let _guard = self.guard()?;
        let tags = self.tags()?;
        self.hold(&self.resolve(reference, &tags)?)
    }

    /// Pin an image while the catalog is locked.
    fn hold(&self, hex: &str) -> io::Result<ImagePin> {
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(self.root.join("pins").join(hex))?;
        // The time of last use, for `evict`.
        lock.set_modified(std::time::SystemTime::now())?;
        let lock = Locked::new(lock, FlockOperation::LockShared)?;
        Ok(ImagePin {
            digest: format!("sha256:{hex}"),
            layout: self.layout(hex),
            _lock: lock,
        })
    }

    /// Whether anything holds the image. Takes the lock only to find out.
    fn pinned(&self, hex: &str) -> io::Result<bool> {
        let path = self.root.join("pins").join(hex);
        let Ok(file) = File::open(&path) else {
            return Ok(false);
        };
        Ok(try_lock(file)?.is_none())
    }

    /// Delete a directory at once for everybody else: a process killed halfway leaves the rest
    /// in its staging area, which the next one sweeps, and never a partial entry in its place.
    fn discard(&self, dir: &Path) -> io::Result<()> {
        let gone = self.staging.unique("discarded");
        fs::rename(dir, &gone)?;
        fs::remove_dir_all(gone)
    }

    fn delete(&self, hex: &str) -> io::Result<u64> {
        let layout = self.layout(hex);
        let freed = dir_size(&layout);
        fs::remove_file(self.meta_path(hex))?;
        self.discard(&layout)?;
        let _ = fs::remove_file(self.root.join("pins").join(hex));
        Ok(freed)
    }

    /// A tag reference removes the tag only. A digest reference deletes the image and its tags
    /// unless it is pinned. Returns the image as it was and whether its content is gone.
    pub fn remove(&self, reference: &str, actor: Actor) -> io::Result<(ImageInfo, bool)> {
        let _guard = self.guard()?;
        let mut tags = self.tags()?;
        let hex = self.resolve(reference, &tags)?;
        let info = self.info(&self.meta(&hex)?, &tags);
        if reference.starts_with("sha256:") {
            if !actor.is_root() {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "removing an image's content needs root; remove a tag you own instead",
                ));
            }
            if self.pinned(&hex)? {
                return Err(reason::io_error(
                    io::ErrorKind::ResourceBusy,
                    ErrorReason::ImageInUse,
                    format!("image in use: {reference}"),
                    &[("image", reference)],
                ));
            }
            tags.forget(&info.digest);
            self.save_tags(&tags)?;
            self.delete(&hex)?;
            Ok((info, true))
        } else {
            let tag = normalize_tag(reference)?;
            tags.check(&tag, actor)?;
            tags.remove(&tag);
            self.save_tags(&tags)?;
            Ok((info, false))
        }
    }

    /// Delete untagged images nothing holds.
    pub fn prune(&self, actor: Actor) -> io::Result<Pruned> {
        if !actor.is_root() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "pruning images needs root",
            ));
        }
        let _guard = self.guard()?;
        let mut pruned = Pruned::default();
        for info in self.list()? {
            let hex = hex_of(&info.digest).expect("published digests are valid");
            if info.tags.is_empty() && !self.pinned(hex)? {
                pruned.reclaimed_bytes += self.delete(hex)?;
                pruned.removed.push(info.digest);
            }
        }
        Ok(pruned)
    }

    /// Delete pulled images, least recently used first, until the catalog and the disks prepared
    /// from it below `prepared` fit in `limit` bytes. Images in use, those of `held` digests, and
    /// those that a pull cannot bring back as they were, stay even above the limit.
    #[cfg(target_os = "linux")]
    pub(crate) fn evict(
        &self,
        prepared: &Path,
        limit: u64,
        held: &HashSet<String>,
    ) -> io::Result<Vec<String>> {
        let _guard = self.guard()?;
        let mut disks: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
        let mut total = 0;
        for entry in fs::read_dir(prepared)? {
            let path = entry?.path();
            // Written with each disk; one that vanishes meanwhile frees its own space.
            if let Ok(digest) = fs::read_to_string(path.join("image")) {
                total += dir_size(&path);
                disks.entry(digest).or_default().push(path);
            }
        }
        let mut tags = self.tags()?;
        let mut candidates = Vec::new();
        for info in self.list()? {
            let hex = hex_of(&info.digest).expect("published digests are valid");
            total += dir_size(&self.layout(hex));
            let replaceable =
                self.meta(hex)?.pulled && info.tags.iter().all(|tag| tags.pulled.contains(tag));
            if replaceable {
                // Never used since it was pulled: its age is that of the pull.
                let used = fs::metadata(self.root.join("pins").join(hex))
                    .or_else(|_| fs::metadata(self.meta_path(hex)))?
                    .modified()?;
                candidates.push((used, info.digest));
            }
        }
        // The disks of images someone removed serve nobody.
        for (_, orphans) in disks.extract_if(.., |digest, _| {
            hex_of(digest).is_none_or(|hex| !self.meta_path(hex).is_file())
        }) {
            for disk in orphans {
                total = total.saturating_sub(dir_size(&disk));
                self.discard(&disk)?;
            }
        }
        candidates.sort();
        let mut evicted = Vec::new();
        for (_, digest) in candidates {
            if total <= limit {
                break;
            }
            let hex = hex_of(&digest).expect("published digests are valid");
            if held.contains(&digest) || self.pinned(hex)? {
                continue;
            }
            tags.forget(&digest);
            self.save_tags(&tags)?;
            for disk in disks.remove(&digest).unwrap_or_default() {
                total = total.saturating_sub(dir_size(&disk));
                self.discard(&disk)?;
            }
            total = total.saturating_sub(self.delete(hex)?);
            evicted.push(digest);
        }
        Ok(evicted)
    }

    /// Write the image as an OCI layout tar that `load` accepts, byte for byte reproducible.
    pub fn save(&self, reference: &str, out: impl Write) -> io::Result<()> {
        let tags = self.tags()?;
        let hex = self.resolve(reference, &tags)?;
        // Hold the image so a concurrent removal cannot take it mid-stream.
        let _pin = self.pin(&format!("sha256:{hex}"))?;
        let layout = self.layout(&hex);
        let mut builder = tar::Builder::new(out);
        let mut names = vec![PathBuf::from("oci-layout"), PathBuf::from("index.json")];
        let mut blobs: Vec<_> = fs::read_dir(layout.join("blobs/sha256"))?
            .map(|e| e.map(|e| e.file_name()))
            .collect::<io::Result<_>>()?;
        blobs.sort();
        for dir in ["blobs", "blobs/sha256"] {
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(tar::EntryType::Directory);
            header.set_mode(0o755);
            header.set_size(0);
            header.set_mtime(0);
            builder.append_data(&mut header, format!("{dir}/"), io::empty())?;
        }
        names.extend(blobs.into_iter().map(|n| Path::new("blobs/sha256").join(n)));
        for name in names {
            let mut file = File::open(layout.join(&name))?;
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(tar::EntryType::Regular);
            header.set_mode(0o644);
            header.set_size(file.metadata()?.len());
            header.set_mtime(0);
            builder.append_data(&mut header, &name, &mut file)?;
        }
        builder.into_inner()?.flush()
    }
}

#[cfg(test)]
#[path = "../tests/unit/images.rs"]
pub(crate) mod tests;
