//! Runs the real-host conformance scenarios across nodes. See `openspec/changes/add-nestlet-rig`.

pub mod agent;
pub mod cli;
pub mod config;
pub mod coordinator;
pub mod digest;
pub mod doctor;
pub mod fault_host;
mod guest_build;
mod guest_cache;
mod guest_prepare;
pub mod history;
pub mod protocol;
pub mod remote_cache;
pub mod report;
pub mod rundir;
pub mod sandbox;
pub mod scenarios;
pub mod scheduler;
pub mod sync;
pub mod transport;
pub mod ts_runner;
