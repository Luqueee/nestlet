//! Unstable runtime building blocks for use within the Nestlet workspace.

mod build;
mod captures;
mod cli;
mod control;
mod disk_snapshots;
#[cfg(target_os = "linux")]
mod embedded;
mod flock;
mod foreground;
mod guest_oci;
mod host;
mod host_grpc;
mod images;
#[doc(hidden)]
pub mod install;
mod kept;
mod lifecycle;
mod process;
mod readiness;
mod registry;
mod resources;
mod run;
#[cfg(target_os = "linux")]
mod runtime_storage;
pub mod shared_volume;
mod state;
mod system_disks;
#[cfg(target_os = "linux")]
mod verified_engine;
mod volume_path;
mod volumes;

pub use captures::{Checkpoint, FrozenDisk, MemoryImage};
#[doc(hidden)]
pub use cli::cli;
#[cfg(target_os = "linux")]
pub use embedded::{EmbeddedOptions, EmbeddedRuntime, MessageStream};
pub use guest_oci::{
    GuestOciError, GuestOciPreparation, prepare_cached_guest_oci, prepare_guest_oci,
};
pub use host::{BackendConfig, Host, HostAssets, PreparedImage, StartOptions, VzGuest};
#[doc(hidden)]
pub use host_grpc::{host_store, locate_host_config, serve_host};
pub use images::{Actor, ImageCatalog, ImageDetail, ImageInfo, ImageLimits, ImagePin, Pruned};
pub use lifecycle::{
    MacOsWorkspaceConfig, ProxyConfig, StartError, SystemWorkspaceConfig, Workspace,
    WorkspaceConfig,
};
pub use nestlet_vmm::macos_bundle;
pub use nestlet_vmm::qemu::QemuBackend;
pub use nestlet_vmm::vz::VzBackend;
pub use nestlet_vmm::{
    Arch, Backend, Boot, BootKind, BridgeAttachment, Capabilities, DirectBoot, DiskAttach,
    DiskFormat, DiskRole, DiskStore, Firmware, ImageError, MacOsBoot, MacOsInstance, Machine,
    MachineResources, MachineSpec, NetworkConfig, Os, Platform, SystemDiskBoot, TcpForward,
    UserNetwork,
};
pub use process::{
    ExitStatus, LogMode, OutputCallback, Process, ProcessOutcome, ProcessRequest,
    WorkspaceProcessRequest,
};
pub use registry::{PullLimits, Reference, Registries, RegistryPolicy, pull_layout};
pub use resources::{PreparationError, Resources};
pub use run::{Output, RunError, RunOptions};
#[cfg(target_os = "linux")]
pub use runtime_storage::{RuntimeMetadata, RuntimeStorage, StorageFileMode};
pub use state::SCHEMA_VERSION;
pub use system_disks::{DiskLease, DiskManifest, Stage, SystemDiskStore};
#[cfg(target_os = "linux")]
pub use verified_engine::VerifiedEngine;
pub use volumes::{VolumeLease, VolumeManifest, VolumeStore};

#[cfg(test)]
#[path = "../tests/unit/resources.rs"]
mod tests;

#[cfg(test)]
#[path = "../tests/unit/lifecycle.rs"]
mod lifecycle_tests;
#[cfg(test)]
#[path = "../tests/unit/macos_lifecycle.rs"]
mod macos_lifecycle_tests;

#[cfg(test)]
#[path = "../tests/unit/test_support.rs"]
mod test_support;
