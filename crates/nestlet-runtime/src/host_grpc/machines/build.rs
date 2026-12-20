//! `BuildImage`: BuildKit in a throwaway VM that is separate from every machine.

use std::collections::BTreeMap;
use std::fs::File;
use std::sync::TryLockError;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tonic::{Code, Status};

use super::{
    Caller, DEFAULT_START, Inner, Instance, MAX_OUTPUT, MachineResources, VolumeMount, bounded,
    reason, status_of, wire,
};
use crate::build::context::{ContextError, Entry, Kind};
use crate::build::{BuildSettings, dockerfile, stage, stage::BuildDir};
use reason::ErrorReason;

const DEFAULT_BUILD: Duration = Duration::from_secs(600);
const MAX_BUILD: Duration = Duration::from_secs(1800);
/// What `nestlet-build` keeps of a failed build's log, and so of an error message.
/// Kept small: gRPC status messages travel in headers, which clients bound.
const MAX_DIAGNOSTICS: usize = 6 * 1024;

/// The build VM; never outlives the build.
struct Booted(Box<dyn Instance>);

impl Drop for Booted {
    fn drop(&mut self) {
        let _ = self.0.stop();
    }
}

/// The Dockerfile text of a build: the text as given, or the rendering of its plan.
pub(super) fn dockerfile_of(header: &wire::BuildHeader) -> Result<String, Status> {
    match &header.source {
        Some(wire::build_header::Source::Dockerfile(text)) => Ok(text.clone()),
        Some(wire::build_header::Source::Plan(plan)) => {
            super::plan::dockerfile(plan).map_err(reason::invalid_argument)
        }
        None => Err(reason::invalid_argument(
            "a build needs a Dockerfile or a plan",
        )),
    }
}

/// A context entry as the wire carries it.
pub(super) fn entry_of(entry: &wire::BuildEntry) -> Result<Entry, ContextError> {
    let kind = match wire::BuildEntryKind::try_from(entry.kind) {
        Ok(wire::BuildEntryKind::File) => Kind::File,
        Ok(wire::BuildEntryKind::Directory) => Kind::Directory,
        Ok(wire::BuildEntryKind::Symlink) => Kind::Symlink,
        _ => {
            return Err(ContextError::Malformed(
                "an entry must be a file, a directory or a link".into(),
            ));
        }
    };
    Ok(Entry {
        path: entry.path.clone(),
        kind,
        mode: entry.mode,
        size: entry.size,
        link: entry.link_target.clone(),
    })
}

/// The refusal of a context: the rule that broke and, as detail, only the path it broke on.
pub(super) fn context_status(error: ContextError) -> Status {
    match error {
        ContextError::Invalid { path, message } => reason::status(
            Code::InvalidArgument,
            ErrorReason::BuildContextInvalid,
            message,
            &[("path", &path)],
        ),
        ContextError::TooLarge => {
            reason::resource_exhausted("the build context is larger than the host accepts")
        }
        ContextError::Malformed(message) => reason::invalid_argument(message),
        ContextError::Io(error) => status_of(error),
    }
}

fn cancelled() -> Status {
    reason::cancelled("the build was cancelled")
}

impl Inner {
    /// One build or commit at a time: they share the build VM's resources and, for builds,
    /// one cache. Gives up when the caller goes away.
    pub(super) fn take_turn(
        &self,
        cancel: &AtomicBool,
    ) -> Result<std::sync::MutexGuard<'_, ()>, Status> {
        loop {
            match self.build_turn.try_lock() {
                Ok(turn) => return Ok(turn),
                Err(TryLockError::Poisoned(poisoned)) => return Ok(poisoned.into_inner()),
                Err(TryLockError::WouldBlock) => {
                    if cancel.load(Ordering::SeqCst) {
                        return Err(cancelled());
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        }
    }

    /// Boots the build disk with `mounts`, runs `command` as root in it and flushes the disks
    /// (`unmount` names what to unmount) before the VM goes away. A command that fails is
    /// ABORTED with the end of its stderr. The VM never outlives the call.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn run_in_builder(
        &self,
        settings: &BuildSettings,
        network: Option<crate::NetworkConfig>,
        mounts: &[VolumeMount],
        command: &str,
        unmount: &str,
        what: &str,
        failure: ErrorReason,
        timeout: Duration,
        cancel: &AtomicBool,
    ) -> Result<super::Execution, Status> {
        let disk = self.store.lease(&settings.disk_id).map_err(|error| {
            reason::status(
                Code::FailedPrecondition,
                ErrorReason::UnsupportedCapability,
                format!("unsupported capability: the build disk is unavailable: {error}"),
                &[("capability", what)],
            )
        })?;
        let resources = MachineResources {
            cpus: settings.cpus,
            memory_mib: settings.memory_mib,
        };
        let vm = match self
            .runtime
            .boot(disk.path(), resources, network, mounts, DEFAULT_START)
        {
            Ok(instance) => Booted(instance),
            Err(failure) => {
                drop(failure.retained.map(Booted));
                return Err(reason::unavailable(failure.message));
            }
        };
        if cancel.load(Ordering::SeqCst) {
            return Err(cancelled());
        }
        let execution =
            vm.0.exec(vec![command.into()], timeout, MAX_OUTPUT, cancel)
                .map_err(status_of)?;
        // The disks are about to be read, or reused, with nothing else to flush them.
        let _ = vm.0.exec(
            vec!["/bin/sh".into(), "-c".into(), format!("sync; {unmount}")],
            Duration::from_secs(60),
            MAX_OUTPUT,
            &AtomicBool::new(false),
        );
        if execution.status != crate::ExitStatus::Code(0) {
            let mut text = String::from_utf8_lossy(&execution.stderr.bytes).into_owned();
            if text.len() > MAX_DIAGNOSTICS {
                // The end of the log names the failure; keep the summary line before it.
                let first = text.lines().next().unwrap_or_default().to_owned();
                let tail = text.ceil_char_boundary(text.len() - MAX_DIAGNOSTICS);
                text = format!("{first}\n...\n{}", &text[tail..]);
            }
            return Err(reason::status(
                Code::Aborted,
                failure,
                format!(
                    "the {what} failed ({:?})\n{}",
                    execution.status,
                    text.trim_end()
                ),
                &[],
            ));
        }
        Ok(execution)
    }
}

impl Inner {
    pub(super) fn build_settings(&self) -> Result<&BuildSettings, Status> {
        self.build.as_ref().ok_or_else(|| {
            reason::status(
                Code::FailedPrecondition,
                ErrorReason::UnsupportedCapability,
                "unsupported capability: build is not configured on this host",
                &[("capability", "build")],
            )
        })
    }

    /// The build cache and its lock, shared by every host of the store.
    fn build_cache_root(&self) -> std::path::PathBuf {
        self.store.root().join("build")
    }

    /// Where this host's builds keep their files; no other host's.
    pub(super) fn build_work_root(&self) -> std::path::PathBuf {
        self.scratch.join("build")
    }

    /// The private directory a build's context is received into.
    pub(super) fn begin_build(&self) -> Result<BuildDir, Status> {
        self.build_settings()?;
        BuildDir::create(&self.build_work_root()).map_err(status_of)
    }

    /// Frees the build cache unless a build on this or another host uses it; the bytes it
    /// held on disk.
    pub(super) fn prune_build_cache(&self) -> u64 {
        if self.build.is_none() {
            return 0;
        }
        match self.build_turn.try_lock() {
            Ok(_turn) => match stage::try_lock_cache(&self.build_cache_root()) {
                Ok(Some(_cache)) => stage::remove_cache(&self.build_cache_root()).unwrap_or(0),
                _ => 0,
            },
            Err(_) => 0,
        }
    }

    /// The cache for one build, once no build of another host uses it. Gives up when the
    /// caller goes away.
    fn take_cache(&self, cancel: &AtomicBool) -> Result<stage::CacheLock, Status> {
        loop {
            if let Some(lock) =
                stage::try_lock_cache(&self.build_cache_root()).map_err(status_of)?
            {
                return Ok(lock);
            }
            if cancel.load(Ordering::SeqCst) {
                return Err(cancelled());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// Runs the build whose context is already in `dir`; nothing is tagged unless it succeeds.
    pub(super) fn build(
        &self,
        caller: Caller,
        header: wire::BuildHeader,
        dir: &BuildDir,
        cancel: &AtomicBool,
    ) -> Result<wire::BuildImageResponse, Status> {
        let settings = self.build_settings()?;
        let tag = crate::images::normalize_tag(&header.tag).map_err(status_of)?;
        // Refused before the work, not after it.
        self.images
            .may_tag(&tag, self.actor(caller))
            .map_err(status_of)?;
        let timeout = bounded(header.timeout_ms, DEFAULT_BUILD, MAX_BUILD, "timeout_ms")?;
        let network = match header.network.as_str() {
            "" => "none",
            name if settings.networks.iter().any(|allowed| allowed == name) => name,
            _ => {
                return Err(reason::invalid_argument(
                    "that build network is not approved on this host",
                ));
            }
        };
        let attached = match network {
            "none" => None,
            name => Some(self.attach(name)?),
        };
        let text = dockerfile_of(&header)?;
        let plan = dockerfile::parse(&text)
            .map_err(|error| reason::invalid_argument(error.to_string()))?;
        // Bases come from the local catalog only; a pin keeps each from being removed.
        let mut pins = Vec::new();
        let mut aliases = BTreeMap::new();
        for (index, base) in plan.bases.iter().enumerate() {
            let pin = self.images.pin(base).map_err(|error| match error.kind() {
                std::io::ErrorKind::NotFound => {
                    reason::not_found(format!("base image {base} is not in the catalog"))
                }
                _ => status_of(error),
            })?;
            aliases.insert(base.clone(), format!("base{index}"));
            pins.push((format!("base{index}"), pin));
        }
        let input = dir.input();
        std::fs::write(
            input.join("Dockerfile"),
            dockerfile::rewrite_bases(&text, &aliases),
        )
        .map_err(status_of)?;
        let mut bases = String::new();
        for (alias, pin) in &pins {
            let mut out = File::create(input.join("layouts").join(format!("{alias}.tar")))
                .map_err(status_of)?;
            self.images
                .save(pin.digest(), &mut out)
                .map_err(status_of)?;
            bases += &format!("{alias} {} ", pin.digest());
        }
        std::fs::write(
            input.join("build.env"),
            format!(
                "NO_CACHE={}\nBASES=\"{}\"\n",
                u8::from(header.no_cache),
                bases.trim_end()
            ),
        )
        .map_err(status_of)?;
        stage::image_of(&input, &dir.input_image()).map_err(status_of)?;
        stage::blank_image(&dir.output_image(), settings.output_bytes).map_err(status_of)?;
        if cancel.load(Ordering::SeqCst) {
            return Err(cancelled());
        }
        // One build at a time: they share one cache, and each gets the whole VM.
        let _turn = self.take_turn(cancel)?;
        let _cache_lock = self.take_cache(cancel)?;
        let cache = stage::cache_image(&self.build_cache_root(), settings.cache_bytes)
            .map_err(status_of)?;
        let mounts = [
            VolumeMount {
                image: dir.input_image(),
                guest_path: "/in".into(),
            },
            VolumeMount {
                image: dir.output_image(),
                guest_path: "/out".into(),
            },
            VolumeMount {
                image: cache,
                guest_path: "/var/lib/buildkit".into(),
            },
        ];
        let execution = self.run_in_builder(
            settings,
            attached,
            &mounts,
            "/usr/local/bin/nestlet-build",
            "umount /out /var/lib/buildkit",
            "build",
            ErrorReason::BuildFailed,
            timeout,
            cancel,
        )?;
        let (cached, total) =
            stage::summary(&String::from_utf8_lossy(&execution.stdout.bytes)).unwrap_or((0, 0));
        stage::extract(&dir.output_image(), "image.tar", &dir.result()).map_err(status_of)?;
        let info = self
            .images
            .load(&dir.result(), Some(&tag), self.actor(caller))
            .map_err(status_of)?;
        Ok(wire::BuildImageResponse {
            image: Some(self.image_message(&info)),
            network: network.to_owned(),
            cached_steps: cached,
            total_steps: total,
        })
    }
}
