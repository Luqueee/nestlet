use std::{
    fmt,
    fs::{self, File},
    io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

use crate::{
    Arch, ExitStatus, LogMode, Platform, ProcessOutcome, ProcessRequest, StartError, Workspace,
    WorkspaceConfig,
};
use nestlet_images::{
    GuestArch, InputLimits, MaterializeLimits, OciLimits, VerifiedOci, stage, verify_oci_layout,
};
use rustix::fs::{Mode, OFlags, open};

mod cache;

/// Inputs to the offline guest preparation operation.
pub struct GuestOciPreparation<'a> {
    /// Local OCI layout packed into the private guest input disk; never modified. Its blobs
    /// must not change during the call.
    pub layout: &'a Path,
    /// Trusted qcow2 image containing an empty ext4 filesystem.
    pub output_base: &'a Path,
    /// New qcow2 file for [`prepare_guest_oci`], or an existing private cache
    /// directory for [`prepare_cached_guest_oci`]. Both must be on the same
    /// filesystem as the runtime's temporary directory.
    pub destination: &'a Path,
    /// Trusted local `mkfs.ext4` executable used to construct the input disk.
    pub mkfs_ext4: &'a Path,
    /// Host-side byte and blob-count limits for copying the layout.
    pub input_limits: InputLimits,
    /// Guest OCI metadata and blob verification budgets; use `OciLimits::default()` for defaults.
    pub oci_limits: OciLimits,
    /// Guest extraction budgets; use `MaterializeLimits::default()` for defaults.
    pub materialize_limits: MaterializeLimits,
    /// Deadline for the guest helper, independent of startup and shutdown deadlines.
    pub execution_timeout: Duration,
}

/// Preparation failed, possibly after publication or with resources retained.
///
/// Call [`Self::retry_cleanup`] when resources remain. Dropping the error with
/// an input directory retained leaves that directory on disk rather than
/// removing a disk that a child might still use. The destination can exist
/// after an export or cleanup error and is never removed by cleanup.
#[derive(Debug)]
pub struct GuestOciError {
    /// The original failure; the destination may exist after an export error.
    pub cause: String,
    /// Additional cleanup or child-termination failure, when observed.
    pub cleanup: Option<String>,
    /// Failed VM startup and its independently retryable preparation state.
    pub start: Option<Box<StartError>>,
    /// Preparation VM retained because its termination or cleanup was unconfirmed.
    pub workspace: Option<Box<Workspace>>,
    child: Option<Box<nestlet_vmm::ManagedChild>>,
    input: Option<Box<InputDirectory>>,
}

impl fmt::Display for GuestOciError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.cause)?;
        if let Some(cleanup) = &self.cleanup {
            write!(f, "; cleanup: {cleanup}")?;
        }
        if let Some(input) = &self.input {
            write!(f, "; input resources: {}", input.path().display())?;
        }
        Ok(())
    }
}
impl std::error::Error for GuestOciError {}

#[derive(Debug)]
struct InputDirectory {
    dir: Option<tempfile::TempDir>,
    handle: File,
}

impl InputDirectory {
    fn new(parent: &Path) -> io::Result<Self> {
        let dir = tempfile::Builder::new()
            .prefix(".nestlet-oci-input-")
            .tempdir_in(parent)?;
        let handle = File::open(dir.path())?;
        Ok(Self {
            dir: Some(dir),
            handle,
        })
    }

    fn path(&self) -> &Path {
        self.dir
            .as_ref()
            .expect("input directory already removed")
            .path()
    }

    fn close(&mut self) -> io::Result<()> {
        let original = self.handle.metadata()?;
        let current = fs::symlink_metadata(self.path())?;
        if !current.is_dir() || original.dev() != current.dev() || original.ino() != current.ino() {
            return Err(io::Error::other(
                "input directory identity changed; refusing cleanup",
            ));
        }
        fs::remove_dir_all(self.path())?;
        let _ = self
            .dir
            .take()
            .expect("input directory already removed")
            .keep();
        Ok(())
    }

    fn retain(&mut self) {
        if let Some(dir) = self.dir.take() {
            let _ = dir.keep();
        }
    }
}

impl GuestOciError {
    /// Retry cleanup after an unconfirmed VM or filesystem-builder termination.
    ///
    /// The input directory is checked against its original identity before
    /// removal; exclusive access remains necessary because the check and removal
    /// are not atomic. A failed removal retains the directory for another retry.
    /// This does not remove a destination already published.
    pub fn retry_cleanup(&mut self) -> io::Result<()> {
        if let Some(child) = self.child.as_mut() {
            if child.try_wait()?.is_none() {
                return Err(io::Error::other(
                    "filesystem builder termination is unconfirmed",
                ));
            }
            self.child = None;
        }
        if let Some(start) = self.start.as_mut() {
            if let Some(workspace) = start.pending.as_mut() {
                workspace.stop()?;
                start.pending = None;
            }
            if let Some(preparation) = start.preparation.as_mut() {
                preparation.retry_cleanup()?;
            }
        }
        if let Some(workspace) = self.workspace.as_mut() {
            workspace.stop()?;
            self.workspace = None;
        }
        if let Some(input) = self.input.as_mut() {
            input.close()?;
            self.input = None;
        }
        self.cleanup = None;
        Ok(())
    }
}
impl Drop for GuestOciError {
    fn drop(&mut self) {
        if let Some(input) = self.input.as_mut() {
            input.retain();
        }
    }
}

/// A rejection before anything was created.
pub(crate) fn rejected(cause: impl ToString) -> GuestOciError {
    error(cause, None)
}

fn error(cause: impl ToString, input: Option<InputDirectory>) -> GuestOciError {
    GuestOciError {
        cause: cause.to_string(),
        cleanup: None,
        start: None,
        workspace: None,
        child: None,
        input: input.map(Box::new),
    }
}

fn discard_input(cause: impl ToString, mut input: InputDirectory) -> GuestOciError {
    match input.close() {
        Ok(()) => error(cause, None),
        Err(cleanup) => {
            let mut failure = error(cause, Some(input));
            failure.cleanup = Some(cleanup.to_string());
            failure
        }
    }
}

/// Copy a local OCI layout to a private ext4 input disk, materialize it inside
/// the controlled guest, and publish its separately backed output disk.
///
/// The trusted guest must contain `/nestlet-oci-prepare`, built from this
/// revision, and support ext4 and virtio disks. It never executes image commands.
/// The output base must remain unchanged until the VM stops. The destination
/// must not exist and its parent must be exclusively controlled by the caller.
///
/// The request's OCI and extraction limits are transmitted to and checked in
/// the guest; the host copy has separate byte and blob limits. Filesystem-builder,
/// guest startup and execution use separate deadlines. Copying is byte-bounded,
/// not time-bounded. A failure may retain resources or follow publication;
/// inspect the error and retry cleanup when needed.
pub fn prepare_guest_oci(
    config: WorkspaceConfig,
    request: GuestOciPreparation<'_>,
) -> Result<(), GuestOciError> {
    prepare(config, request, false).map(|_| ())
}

/// [`prepare_cached_guest_oci`] that also returns the image verified from the
/// staged input, so callers need not verify the layout a second time.
pub(crate) fn prepare_cached_verified(
    config: WorkspaceConfig,
    request: GuestOciPreparation<'_>,
) -> Result<(PathBuf, VerifiedOci), GuestOciError> {
    prepare(config, request, true)
        .map(|(path, image)| (path, image.expect("cached preparation verifies the image")))
}

/// Return a verified, shared qcow2 base for [`Workspace::start_with_workspace_disk`].
///
/// Set [`GuestOciPreparation::destination`] to an existing, trusted private
/// directory, separate from the layout. Use a standalone, immutable blank
/// ext4 qcow2 as `output_base`. The caller must prevent external writes,
/// moves and removal of cache entries, including while any instance uses one.
/// Checksums detect corruption, not malicious writers. No automatic eviction.
///
/// Each call snapshots the input under its copy budgets and verifies the
/// selected manifest, configuration and layers. A hit checks the disk without
/// running mkfs or booting a preparation VM. Different extraction budgets
/// require a separate entry. A miss follows [`prepare_guest_oci`] and publishes
/// atomically. Concurrent preparations may duplicate work but never replace a
/// winner. An invalid existing entry returns an error without repairing it.
/// See [`GuestOciError::retry_cleanup`] for incomplete cleanup.
pub fn prepare_cached_guest_oci(
    config: WorkspaceConfig,
    request: GuestOciPreparation<'_>,
) -> Result<PathBuf, GuestOciError> {
    prepare(config, request, true).map(|(path, _)| path)
}

/// Size of the raw input disk. It is a whole number of MiB: a backend may refuse a
/// raw image that is not a multiple of the sector size (Virtualization.framework does).
fn input_disk_size(bytes: u64, blobs: usize) -> Option<u64> {
    (blobs as u64)
        .checked_mul(16384)
        .and_then(|n| bytes.checked_mul(2).and_then(|bytes| n.checked_add(bytes)))
        .and_then(|n| n.checked_add(64 * 1024 * 1024))
        .and_then(|n| n.checked_next_multiple_of(1024 * 1024))
}

fn input_size(layout: &Path, limits: InputLimits) -> Option<u64> {
    let mut total = 0u64;
    let files = ["oci-layout", "index.json"]
        .into_iter()
        .map(|name| Ok(layout.join(name)))
        .chain(
            fs::read_dir(layout.join("blobs/sha256"))
                .ok()?
                .map(|entry| entry.map(|e| e.path())),
        );
    for path in files {
        let metadata = fs::symlink_metadata(path.ok()?).ok()?;
        if !metadata.is_file() {
            return None;
        }
        total = total.checked_add(metadata.len())?;
        if total > limits.bytes {
            return None;
        }
    }
    Some(total)
}

/// `copies` is how many times the input is still to be written.
fn check_input_space(available: u64, bytes: u64, copies: u64) -> io::Result<()> {
    let required = bytes
        .checked_mul(copies)
        .and_then(|n| n.checked_add(64 * 1024 * 1024))
        .ok_or_else(|| io::Error::other("input staging size overflow"))?;
    if available < required {
        return Err(io::Error::other(format!(
            "insufficient space for OCI input staging: need {required} bytes, {available} bytes available; free space or lower input limits"
        )));
    }
    Ok(())
}

/// Stage a layout by linking its blobs instead of copying them. The index is copied, since
/// it selects the image; the guest checks every blob against its digest, so one that changes
/// later is refused. `Ok(None)` when it cannot be linked as it is, such as from another file
/// system or beyond the limits: [`stage`] then copies it or reports what is wrong.
fn stage_links(layout: &Path, destination: &Path, limits: InputLimits) -> io::Result<Option<u64>> {
    let Some(bytes) = input_size(layout, limits) else {
        return Ok(None);
    };
    fs::create_dir(destination)?;
    let blobs = destination.join("blobs/sha256");
    fs::create_dir_all(&blobs)?;
    let linked = (|| -> io::Result<bool> {
        for name in ["oci-layout", "index.json"] {
            let source = open(
                layout.join(name),
                OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )?;
            let mut copy = File::create_new(destination.join(name))?;
            io::copy(&mut File::from(source), &mut copy)?;
        }
        for (count, entry) in fs::read_dir(layout.join("blobs/sha256"))?.enumerate() {
            let entry = entry?;
            let name = entry.file_name();
            let digest = name.len() == 64
                && name
                    .as_encoded_bytes()
                    .iter()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b));
            if !digest || count >= limits.blobs {
                return Ok(false);
            }
            let link = blobs.join(name);
            fs::hard_link(entry.path(), &link)?;
            // The link itself is checked, whatever its source is by now.
            if !fs::symlink_metadata(&link)?.is_file() {
                return Ok(false);
            }
        }
        Ok(true)
    })();
    if matches!(linked, Ok(true)) {
        return Ok(Some(bytes));
    }
    fs::remove_dir_all(destination)?;
    Ok(None)
}

fn prepare(
    config: WorkspaceConfig,
    request: GuestOciPreparation<'_>,
    cached: bool,
) -> Result<(PathBuf, Option<VerifiedOci>), GuestOciError> {
    #[cfg(target_os = "linux")]
    let session = match embedded_storage(&config) {
        Some(storage) => Some(
            storage
                .logical_path(storage.session())
                .map_err(|e| error(e, None))?,
        ),
        None => None,
    };
    #[cfg(not(target_os = "linux"))]
    let session: Option<PathBuf> = None;
    let parent = if let Some(session) = &session {
        // Other runtimes share the destination; what this one leaves there nobody would remove.
        session
    } else if cached {
        request.destination
    } else {
        request
            .destination
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
    };
    let input = InputDirectory::new(parent).map_err(|e| error(e, None))?;
    let check_space = |input: &InputDirectory, bytes, copies| {
        rustix::fs::fstatvfs(&input.handle)
            .map_err(io::Error::from)
            .and_then(|stat| {
                let available = stat.f_bavail.saturating_mul(stat.f_frsize);
                check_input_space(available, bytes, copies)
            })
            .map_err(|e| format!("check OCI input staging space: {e}"))
    };
    let staging = input.path().join("layout");
    let bytes = match stage_links(request.layout, &staging, request.input_limits) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => {
            if let Some(bytes) = input_size(request.layout, request.input_limits)
                && let Err(e) = check_space(&input, bytes, 2)
            {
                return Err(discard_input(e, input));
            }
            match stage(request.layout, &staging, request.input_limits) {
                Ok(bytes) => bytes,
                Err(e) => return Err(discard_input(e, input)),
            }
        }
        Err(e) => return Err(discard_input(format!("stage OCI input: {e}"), input)),
    };
    let (cache, image) = if cached {
        let (entry, image) = match cache_entry(&config, &request, &staging, parent) {
            Ok(found) => found,
            Err(e) => return Err(discard_input(e, input)),
        };
        match entry.lookup() {
            Ok(Some(disk)) => return finish_input(input, disk).map(|path| (path, Some(image))),
            Ok(None) => (Some(entry), Some(image)),
            Err(e) => return Err(discard_input(format!("validate cached disk: {e}"), input)),
        }
    } else {
        (None, None)
    };
    let size = match input_disk_size(bytes, request.input_limits.blobs) {
        Some(size) => size,
        None => return Err(discard_input("input disk size overflow", input)),
    };
    if let Err(e) = check_space(&input, bytes, 1) {
        return Err(discard_input(e, input));
    }
    let disk = input.path().join("input.raw");
    if let Err(e) = File::create(&disk).and_then(|f| f.set_len(size)) {
        return Err(discard_input(e, input));
    }
    let timeout = config.startup_timeout;
    let mut command = Command::new(request.mkfs_ext4);
    #[cfg(target_os = "linux")]
    let paths = if let Some((owner, storage)) = config.backend.process_owner().and_then(|owner| {
        owner
            .root::<crate::RuntimeStorage>()
            .map(|storage| (owner, storage))
    }) {
        let target = match owner.mapped_target() {
            Some(target) => target,
            None => {
                return Err(discard_input(
                    "embedded process owner has no storage descriptor",
                    input,
                ));
            }
        };
        let root = PathBuf::from(format!("/proc/self/fd/{target}"));
        let relative_staging = match storage.relative_path(&staging) {
            Ok(path) => path,
            Err(error) => return Err(discard_input(error, input)),
        };
        let relative_disk = match storage.relative_path(&disk) {
            Ok(path) => path,
            Err(error) => return Err(discard_input(error, input)),
        };
        (root.join(relative_staging), root.join(relative_disk))
    } else {
        (staging.clone(), disk.clone())
    };
    #[cfg(not(target_os = "linux"))]
    let paths = (staging.clone(), disk.clone());
    command.args(["-q", "-F", "-d"]).arg(&paths.0).arg(&paths.1);
    let mut child = match nestlet_vmm::spawn_configured(
        config.backend.process_owner(),
        command,
        nestlet_vmm::ProcessRedirect::Null,
        nestlet_vmm::ProcessRedirect::Null,
        nestlet_vmm::ProcessRedirect::Null,
        &[],
        false,
    ) {
        Ok(child) => child,
        Err(e) => return Err(discard_input(format!("start mkfs.ext4: {e}"), input)),
    };
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(status)) => {
                return Err(discard_input(format!("mkfs.ext4 exited: {status}"), input));
            }
            Ok(None) if started.elapsed() < timeout => thread::sleep(Duration::from_millis(10)),
            result => {
                let cause = match result {
                    Err(e) => format!("wait for mkfs.ext4: {e}"),
                    _ => "mkfs.ext4 timed out".into(),
                };
                let kill = child.kill().err();
                let deadline = Instant::now();
                while deadline.elapsed() < Duration::from_secs(1) {
                    if matches!(child.try_wait(), Ok(Some(_))) {
                        return Err(discard_input(cause, input));
                    }
                    thread::sleep(Duration::from_millis(10));
                }
                let mut failure = error(cause, Some(input));
                failure.cleanup = Some(format!(
                    "mkfs.ext4 termination unconfirmed{}",
                    kill.map_or_else(String::new, |e| format!(": {e}"))
                ));
                failure.child = Some(Box::new(child));
                return Err(failure);
            }
        }
    }
    // The input disk holds everything from here on.
    if let Err(e) = fs::remove_dir_all(&staging) {
        return Err(discard_input(format!("remove staged layout: {e}"), input));
    }
    let mut workspace = match Workspace::start_inner(config, Some(request.output_base), Some(&disk))
    {
        Ok(workspace) => workspace,
        Err(start) => {
            let cause = format!("start preparation VM: {start}");
            let mut failure = if start.pending.is_some() {
                error(cause, Some(input))
            } else {
                discard_input(cause, input)
            };
            failure.start = Some(Box::new(start));
            return Err(failure);
        }
    };
    let result = (|| -> Result<PathBuf, String> {
        workspace
            .enable_control(timeout)
            .map_err(|e| format!("enable guest control: {e}"))?;
        let diagnostics = Arc::new(Mutex::new(Vec::new()));
        let sink = diagnostics.clone();
        let process = workspace
            .spawn(
                ProcessRequest {
                    argv: vec![
                        "/nestlet-oci-prepare".into(),
                        serde_json::to_string(&(request.oci_limits, request.materialize_limits))
                            .map_err(|e| format!("encode guest limits: {e}"))?,
                    ],
                    cwd: "/".into(),
                    env: vec![],
                    use_proxy: false,
                },
                LogMode::Callbacks {
                    stdout: Box::new(|_| Ok(())),
                    stderr: Box::new(move |bytes| {
                        let mut output = sink
                            .lock()
                            .map_err(|_| io::Error::other("diagnostic lock poisoned"))?;
                        if output.len() + bytes.len() > 8192 {
                            return Err(io::Error::other("guest diagnostic limit exceeded"));
                        }
                        output.extend_from_slice(bytes);
                        Ok(())
                    }),
                },
                timeout,
            )
            .map_err(|e| format!("start guest materializer: {e}"))?;
        let (sender, receiver) = mpsc::sync_channel(1);
        thread::spawn(move || {
            let _ = sender.send(process.wait());
        });
        let outcome = receiver
            .recv_timeout(request.execution_timeout)
            .map_err(|e| format!("guest materializer outcome: {e}"))?;
        if outcome != ProcessOutcome::Exited(ExitStatus::Code(0)) {
            let text = diagnostics
                .lock()
                .map(|d| String::from_utf8_lossy(&d).into_owned())
                .unwrap_or_default();
            return Err(format!("guest materializer {outcome:?}: {text}"));
        }
        // The guest is done with its input: free it before the result is published.
        workspace
            .stop_child()
            .and_then(|()| fs::remove_file(&disk))
            .map_err(|e| format!("release input disk: {e}"))?;
        if let Some(entry) = cache {
            let staged = entry
                .stage()
                .map_err(|e| format!("stage cache entry: {e}"))?;
            let result = workspace
                .finish_workspace_disk(&entry.staged_disk(staged.path()))
                .map_err(|e| format!("export cached disk: {e}"))
                .and_then(|()| {
                    entry
                        .publish(staged.path())
                        .map_err(|e| format!("publish cached disk: {e}"))
                });
            match staged.close() {
                Ok(()) => result,
                Err(e) if e.kind() == io::ErrorKind::NotFound && result.is_ok() => result,
                Err(e) => Err(format!(
                    "{}; remove cache staging: {e}",
                    result
                        .err()
                        .unwrap_or_else(|| "cache already published".into())
                )),
            }
        } else {
            workspace
                .finish_workspace_disk(request.destination)
                .map_err(|e| format!("export workspace disk: {e}"))?;
            Ok(request.destination.to_owned())
        }
    })();
    match result {
        Ok(path) => finish_input(input, path).map(|path| (path, image)),
        Err(cause) => {
            let mut failure = error(cause, Some(input));
            match workspace.stop() {
                Ok(()) => {
                    if let Some(input) = failure.input.as_mut() {
                        match input.close() {
                            Ok(()) => failure.input = None,
                            Err(e) => failure.cleanup = Some(e.to_string()),
                        }
                    }
                }
                Err(e) => {
                    failure.cleanup = Some(e.to_string());
                    failure.workspace = Some(Box::new(workspace));
                }
            }
            Err(failure)
        }
    }
}

/// The storage of the embedded runtime this preparation belongs to, if any.
#[cfg(target_os = "linux")]
fn embedded_storage(config: &WorkspaceConfig) -> Option<Arc<crate::RuntimeStorage>> {
    config.backend.process_owner()?.root()
}

/// The OCI architecture of a guest platform.
fn guest_arch(platform: Platform) -> Result<GuestArch, String> {
    match platform.arch {
        Arch::X86_64 => Ok(GuestArch::Amd64),
        Arch::Aarch64 => Ok(GuestArch::Arm64),
        _ => Err(format!("no OCI architecture for guest platform {platform}")),
    }
}

fn validate_cache_location(
    config: &WorkspaceConfig,
    layout: &Path,
    destination: &Path,
) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    if let Some(storage) = embedded_storage(config) {
        let layout = storage
            .relative_path(layout)
            .map_err(|e| format!("resolve layout: {e}"))?;
        let root = storage
            .relative_path(destination)
            .map_err(|e| format!("resolve cache: {e}"))?;
        storage
            .open_dir(layout)
            .map_err(|e| format!("resolve layout: {e}"))?;
        storage
            .open_dir(root)
            .map_err(|e| format!("resolve cache: {e}"))?;
        if root.starts_with(layout) {
            return Err("cache directory must be outside the OCI layout".into());
        }
        return Ok(());
    }
    let layout = layout
        .canonicalize()
        .map_err(|e| format!("resolve layout: {e}"))?;
    let root = destination
        .canonicalize()
        .map_err(|e| format!("resolve cache: {e}"))?;
    if root.starts_with(&layout) {
        return Err("cache directory must be outside the OCI layout".into());
    }
    Ok(())
}

fn cache_entry(
    config: &WorkspaceConfig,
    request: &GuestOciPreparation<'_>,
    staging: &Path,
    parent: &Path,
) -> Result<(cache::CacheEntry, VerifiedOci), String> {
    validate_cache_location(config, request.layout, request.destination)?;
    let arch = guest_arch(config.platform)?;
    let image = verify_oci_layout(staging, arch, request.oci_limits)
        .map_err(|e| format!("verify cache input: {e}"))?;
    #[cfg(target_os = "linux")]
    if let Some((owner, storage)) = config.backend.process_owner().and_then(|owner| {
        owner
            .root::<crate::RuntimeStorage>()
            .map(|storage| (owner, storage))
    }) {
        return cache::CacheEntry::new_volatile(
            cache::CacheInputs {
                root: request.destination,
                staging: parent,
                manifest_digest: &image.manifest_digest,
                output_base: request.output_base,
                limits: request.materialize_limits,
                guest_inputs: &[&config.kernel, &config.initramfs, &config.base_image],
                arch,
                format: config.backend.disks().overlay_format(),
            },
            &storage,
            owner,
        )
        .map(|entry| (entry, image))
        .map_err(|e| format!("compute cache key: {e}"));
    }
    cache::CacheEntry::new(
        request.destination,
        &image.manifest_digest,
        request.output_base,
        request.materialize_limits,
        // `mkfs.ext4` is left out: it only stages the input files, and a hit must
        // not need preparation tools.
        &[&config.kernel, &config.initramfs, &config.base_image],
        arch,
        config.backend.disks().overlay_format(),
    )
    .map(|entry| (entry, image))
    .map_err(|e| format!("compute cache key: {e}"))
}

fn finish_input(mut input: InputDirectory, path: PathBuf) -> Result<PathBuf, GuestOciError> {
    match input.close() {
        Ok(()) => Ok(path),
        Err(cleanup) => {
            let mut failure = error(
                "remove input resources; output may already exist",
                Some(input),
            );
            failure.cleanup = Some(cleanup.to_string());
            Err(failure)
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/guest_oci.rs"]
mod tests;
