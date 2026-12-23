//! Host directories a machine mounts over virtio-fs, and what a fork or snapshot makes of them.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use tonic::Status;

use super::{Inner, status_of, wire};
use crate::host_grpc::reason;
use crate::{VolumeLease, VolumeStore};

/// A host directory the guest mounts over virtio-fs, served by one daemon for as long as the
/// machine's VM runs.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[derive(Clone, Debug)]
pub(in crate::host_grpc) struct DirectoryMount {
    /// The user whose access bounds what the guest can reach.
    pub(super) owner: u32,
    pub(super) source: PathBuf,
    pub(super) guest_path: String,
    pub(super) read_only: bool,
    pub(super) guest_uid: u32,
    pub(super) guest_gid: u32,
}

/// A host directory a machine is using, kept until the machine's VM has exited.
#[derive(Clone)]
pub(super) enum MountSource {
    /// A registered volume; its registration cannot be removed meanwhile.
    Volume(Arc<VolumeLease>),
    /// Host-managed data of a snapshot, fork or restore.
    Copy(Arc<CopyDir>),
}

impl MountSource {
    fn path(&self) -> &Path {
        match self {
            Self::Volume(lease) => lease.path(),
            Self::Copy(copy) => &copy.path,
        }
    }
}

/// A host-managed independent copy of a directory, removed (and only it) with its last holder.
pub(super) struct CopyDir {
    store: Arc<VolumeStore>,
    owner: u32,
    path: PathBuf,
}

impl Drop for CopyDir {
    fn drop(&mut self) {
        if let Err(error) = self.store.remove_copy(self.owner, &self.path) {
            eprintln!(
                "nestletd: cannot remove the copy {}: {error}",
                self.path.display()
            );
        }
    }
}

/// The mounts a machine reports and the host directories behind them, in the same order.
#[derive(Default)]
pub(super) struct Mounted {
    pub(super) mounts: Vec<wire::Mount>,
    pub(super) sources: Vec<MountSource>,
}

/// The directories the guest mounts: `mounts` as normalized by [`normalize_mounts`], backed by
/// `sources`.
pub(super) fn directories_of(
    owner: u32,
    mounts: &[wire::Mount],
    sources: &[MountSource],
) -> Vec<DirectoryMount> {
    mounts
        .iter()
        .zip(sources)
        .map(|(mount, source)| DirectoryMount {
            owner,
            source: source.path().to_owned(),
            guest_path: mount.path.clone(),
            // Absent never reaches here; if it did, the safe choice is read-only.
            read_only: mount.read_only.unwrap_or(true),
            guest_uid: mount.guest_uid.unwrap_or(0),
            guest_gid: mount.guest_gid.unwrap_or(0),
        })
        .collect()
}

/// Require an explicit access mode on every mount and fill in the guest owner the host reports.
pub(super) fn normalize_mounts(mounts: &[wire::Mount]) -> Result<Vec<wire::Mount>, Status> {
    mounts
        .iter()
        .map(|mount| {
            if mount.read_only.is_none() {
                return Err(reason::invalid_argument(format!(
                    "read_only is required for the mount at {}",
                    mount.path
                )));
            }
            Ok(wire::Mount {
                guest_uid: Some(mount.guest_uid.unwrap_or(0)),
                guest_gid: Some(mount.guest_gid.unwrap_or(0)),
                ..mount.clone()
            })
        })
        .collect()
}

impl Inner {
    /// What a checkpoint of a machine with `mounts` (backed by `sources`) refers to, as asked
    /// by `mode`: the same live directories, or independent copies of their contents now.
    /// A machine without mounts needs no mode.
    pub(super) fn derive_mounts(
        &self,
        owner: u32,
        mounts: &[wire::Mount],
        sources: &[MountSource],
        mode: i32,
    ) -> Result<Mounted, Status> {
        if mounts.is_empty() {
            return Ok(Mounted::default());
        }
        let sources = match wire::VolumeCheckpointMode::try_from(mode) {
            Ok(wire::VolumeCheckpointMode::Shared) => sources.to_vec(),
            Ok(wire::VolumeCheckpointMode::Copy) => self.copy_sources(owner, sources)?,
            _ => {
                return Err(reason::invalid_argument(
                    "volume_mode is required: the machine has directory mounts, which a checkpoint shares live or copies",
                ));
            }
        };
        Ok(Mounted {
            mounts: mounts.to_vec(),
            sources,
        })
    }

    /// Independent copies of `sources`, made as `owner`: a physical traversal that is neither
    /// atomic nor synchronized with the guest. A failure leaves no copy behind.
    fn copy_sources(
        &self,
        owner: u32,
        sources: &[MountSource],
    ) -> Result<Vec<MountSource>, Status> {
        let mut copies = Vec::with_capacity(sources.len());
        for source in sources {
            let path = self.volumes.allocate_copy(owner).map_err(status_of)?;
            // Dropping it on a failed copy removes it.
            let copy = CopyDir {
                store: self.volumes.clone(),
                owner,
                path,
            };
            self.runtime
                .copy_directory(owner, source.path(), &copy.path)
                .map_err(status_of)?;
            copies.push(MountSource::Copy(Arc::new(copy)));
        }
        Ok(copies)
    }
}
