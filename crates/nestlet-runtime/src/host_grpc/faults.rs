//! Test-only fault injection for the cleanup paths of machines. The decorators exist only in a
//! host built with the `fault-injection` feature; any other host has the inert stand-ins in
//! `inert` and refuses a configuration that asks for faults.
#[cfg(feature = "fault-injection")]
mod active;
#[cfg(not(feature = "fault-injection"))]
mod inert;

#[cfg(feature = "fault-injection")]
pub(super) use active::*;
#[cfg(not(feature = "fault-injection"))]
pub(super) use inert::*;

/// The steps of a machine's destroy that can be made to fail or stall.
#[derive(Clone, Copy)]
pub(super) enum Step {
    Processes,
    InstanceStop,
}
