//! Unstable runtime building blocks for use within the Nestlet workspace.

mod control;
mod lifecycle;
mod process;
mod qemu;
mod resources;

pub use lifecycle::{
    NetworkConfig, ProxyConfig, StartError, TcpForward, Workspace, WorkspaceConfig,
};
pub use process::{ExitStatus, LogMode, OutputCallback, Process, ProcessOutcome, ProcessRequest};
pub use resources::{PreparationError, Resources};

#[cfg(test)]
#[path = "../tests/unit/resources.rs"]
mod tests;

#[cfg(test)]
#[path = "../tests/unit/lifecycle.rs"]
mod lifecycle_tests;

#[cfg(test)]
#[path = "../tests/unit/test_support.rs"]
mod test_support;
