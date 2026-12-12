//! Unstable runtime building blocks for use within the Nestlet workspace.

mod cli;
mod control;
mod foreground;
mod guest_oci;
mod host;
mod host_grpc;
mod lifecycle;
mod oci;
mod process;
mod qemu;
mod resources;
mod run;

#[doc(hidden)]
pub use cli::cli;
pub use guest_oci::{
    GuestOciError, GuestOciPreparation, prepare_cached_guest_oci, prepare_guest_oci,
};
pub use host::{Host, HostAssets, PreparedImage, StartOptions};
#[doc(hidden)]
pub use host_grpc::serve_host;
pub use lifecycle::{
    NetworkConfig, ProxyConfig, StartError, TcpForward, Workspace, WorkspaceConfig,
};
pub use oci::{
    InputLimits, MaterializeLimits, OciError, OciLimits, VerifiedOci, materialize_oci_layout,
    verify_oci_layout,
};
pub use process::{
    ExitStatus, LogMode, OutputCallback, Process, ProcessOutcome, ProcessRequest,
    WorkspaceProcessRequest,
};
pub use resources::{PreparationError, Resources};
pub use run::{Output, RunError, RunOptions};

#[cfg(test)]
#[path = "../tests/unit/resources.rs"]
mod tests;

#[cfg(test)]
#[path = "../tests/unit/lifecycle.rs"]
mod lifecycle_tests;

#[cfg(test)]
#[path = "../tests/unit/test_support.rs"]
mod test_support;
