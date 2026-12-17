use std::{io, sync::Arc, time::Duration};

use nestlet_vmm::Backend;

use super::Step;
use crate::host_grpc::machines::ProcessHost;

/// Any value is refused, so its shape does not matter.
pub(in crate::host_grpc) type Config = serde_json::Value;

/// Refuses a configuration that asks for faults: this host has none compiled in.
pub(in crate::host_grpc) fn check(config: Option<&Config>) -> io::Result<()> {
    match config {
        Some(_) => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "fault injection is not compiled into this host",
        )),
        None => Ok(()),
    }
}

pub(in crate::host_grpc) fn install(_: Option<Config>) {}

pub(in crate::host_grpc) fn backend(backend: Arc<dyn Backend>) -> Arc<dyn Backend> {
    backend
}

pub(in crate::host_grpc) fn shutdown_timeout(default: Duration) -> Duration {
    default
}

pub(in crate::host_grpc) struct Machine;

pub(in crate::host_grpc) struct Scope;

impl Machine {
    pub(in crate::host_grpc) fn new(_: &str) -> Arc<Self> {
        Arc::new(Self)
    }

    pub(in crate::host_grpc) fn scope(self: &Arc<Self>) -> Scope {
        Scope
    }

    pub(in crate::host_grpc) fn processes(
        &self,
        host: Arc<dyn ProcessHost>,
    ) -> Arc<dyn ProcessHost> {
        host
    }

    pub(in crate::host_grpc) fn cleanup(&self, _: Step) -> io::Result<()> {
        Ok(())
    }
}
