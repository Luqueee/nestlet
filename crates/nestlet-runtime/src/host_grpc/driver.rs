use std::io;
use std::net::{Ipv4Addr, SocketAddrV4, TcpListener};
use std::path::Path;
use std::time::Duration;

use crate::{
    ExitStatus, GuestOciError, Host, LogMode, NetworkConfig, ProcessOutcome, ProcessRequest,
    StartError, StartOptions, TcpForward, Workspace, WorkspaceProcessRequest,
};

use super::state::{Cleanup, Completion, Control, Driver};
use super::wire::{self, FailureKind};

const START_ACK_TIMEOUT: Duration = Duration::from_secs(30);
const OBSERVATION_INTERVAL: Duration = Duration::from_millis(100);

pub(super) struct RuntimeDriver(pub(super) Host);

impl Driver for RuntimeDriver {
    fn attach(
        &self,
        layout: &Path,
        control: &Control,
        network: bool,
    ) -> Result<
        (
            std::sync::Arc<crate::control::GuestSession>,
            Box<dyn Cleanup>,
        ),
        Completion,
    > {
        if control.cancelled() {
            return Err(complete(None, None, None));
        }
        let image = self.0.prepare(layout).map_err(|error| {
            complete(Some(FailureKind::Preparation), None, Some(Box::new(error)))
        })?;
        if control.cancelled() {
            return Err(complete(None, None, None));
        }
        let workspace = self
            .0
            .start_with(
                &image,
                StartOptions {
                    network: network.then(|| NetworkConfig {
                        forwards: Vec::new(),
                    }),
                    proxy: None,
                },
            )
            .map_err(|error| {
                complete(
                    Some(FailureKind::WorkspaceStart),
                    None,
                    Some(Box::new(error)),
                )
            })?;
        let channel = match workspace.foreground_session() {
            Ok(channel) => channel,
            Err(_) => {
                return Err(complete(
                    Some(FailureKind::WorkspaceStart),
                    None,
                    Some(Box::new(workspace)),
                ));
            }
        };
        Ok((channel, Box::new(workspace)))
    }

    fn run_macos(
        &self,
        bundle: &Path,
        request: &wire::StartMacosRequest,
        control: &Control,
    ) -> Completion {
        if control.cancelled() {
            return complete(None, None, None);
        }
        let workspace = match self.0.start_macos(bundle) {
            Ok(workspace) => workspace,
            Err(error) => {
                return complete(
                    Some(FailureKind::WorkspaceStart),
                    None,
                    Some(Box::new(error)),
                );
            }
        };
        if control.cancelled() {
            return complete(None, None, Some(Box::new(workspace)));
        }
        let mut process = match workspace.spawn(
            ProcessRequest {
                argv: request.argv.clone(),
                cwd: "/".into(),
                env: request
                    .env
                    .iter()
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect(),
                use_proxy: false,
            },
            LogMode::Ignore,
            START_ACK_TIMEOUT,
        ) {
            Ok(process) => process,
            Err(_) => {
                return complete(
                    Some(FailureKind::WorkloadStart),
                    None,
                    Some(Box::new(workspace)),
                );
            }
        };
        if !control.running() {
            return complete(None, None, Some(Box::new(workspace)));
        }
        observe(&mut process, control, workspace)
    }

    fn run(&self, layout: &Path, request: &wire::StartRequest, control: &Control) -> Completion {
        if control.cancelled() {
            return complete(None, None, None);
        }
        let image = match self.0.prepare(layout) {
            Ok(image) => image,
            Err(error) => {
                return complete(Some(FailureKind::Preparation), None, Some(Box::new(error)));
            }
        };
        if control.cancelled() {
            return complete(None, None, None);
        }

        // The socket only selects a port; QEMU startup must confirm it can bind it.
        let port = match TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .and_then(|listener| listener.local_addr().map(|addr| addr.port()))
        {
            Ok(port) => port,
            Err(_) => return complete(Some(FailureKind::WorkspaceStart), None, None),
        };
        if control.cancelled() {
            return complete(None, None, None);
        }
        let options = StartOptions {
            network: Some(NetworkConfig {
                forwards: vec![TcpForward {
                    host: SocketAddrV4::new(Ipv4Addr::LOCALHOST, port),
                    guest: SocketAddrV4::new(
                        Ipv4Addr::new(10, 0, 2, 15),
                        request.guest_tcp_port as u16,
                    ),
                }],
            }),
            proxy: None,
        };
        let workspace = match self.0.start_with(&image, options) {
            Ok(workspace) => workspace,
            Err(error) => {
                return complete(
                    Some(FailureKind::WorkspaceStart),
                    None,
                    Some(Box::new(error)),
                );
            }
        };
        if control.cancelled() {
            return complete(None, None, Some(Box::new(workspace)));
        }
        let mut process = match workspace.spawn_workspace(
            WorkspaceProcessRequest {
                argv: request.argv.clone(),
                cwd: None,
                env: request
                    .env
                    .iter()
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect(),
                user: None,
                use_proxy: false,
            },
            LogMode::Ignore,
            START_ACK_TIMEOUT,
        ) {
            Ok(process) => process,
            Err(_) => {
                return complete(
                    Some(FailureKind::WorkloadStart),
                    None,
                    Some(Box::new(workspace)),
                );
            }
        };
        if !control.publish(port) {
            return complete(None, None, Some(Box::new(workspace)));
        }
        observe(&mut process, control, workspace)
    }
}

fn observe(
    process: &mut crate::process::Process,
    control: &Control,
    workspace: Workspace,
) -> Completion {
    loop {
        if control.cancelled() {
            return complete(None, None, Some(Box::new(workspace)));
        }
        if let Some(outcome) = process.wait_deadline(OBSERVATION_INTERVAL) {
            let (failure, exit) = match outcome {
                ProcessOutcome::Exited(status) => {
                    (FailureKind::WorkloadExit, Some(map_exit(status)))
                }
                ProcessOutcome::OutputFailure(_) | ProcessOutcome::Uncertain(_) => {
                    (FailureKind::ObservationLost, None)
                }
            };
            return complete(Some(failure), exit, Some(Box::new(workspace)));
        }
    }
}

fn map_exit(status: ExitStatus) -> wire::ExitStatus {
    let outcome = match status {
        ExitStatus::Code(code) => wire::exit_status::Outcome::Code(code),
        ExitStatus::Signal(signal) => wire::exit_status::Outcome::Signal(signal),
    };
    wire::ExitStatus {
        outcome: Some(outcome),
    }
}

fn complete(
    failure: Option<FailureKind>,
    exit: Option<wire::ExitStatus>,
    cleanup: Option<Box<dyn Cleanup>>,
) -> Completion {
    Completion {
        failure,
        exit,
        cleanup,
    }
}

impl Cleanup for Workspace {
    fn stop(&mut self) -> io::Result<()> {
        Workspace::stop(self)
    }
}

impl Cleanup for GuestOciError {
    fn stop(&mut self) -> io::Result<()> {
        self.retry_cleanup()
    }
}

impl Cleanup for StartError {
    fn stop(&mut self) -> io::Result<()> {
        if let Some(workspace) = self.pending.as_mut() {
            workspace.stop()?;
            self.pending = None;
        }
        if let Some(preparation) = self.preparation.as_mut() {
            preparation.retry_cleanup()?;
            self.preparation = None;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_confirmed_exit_without_shell_conventions() {
        assert!(matches!(
            map_exit(ExitStatus::Code(137)).outcome,
            Some(wire::exit_status::Outcome::Code(137))
        ));
        assert!(matches!(
            map_exit(ExitStatus::Signal(9)).outcome,
            Some(wire::exit_status::Outcome::Signal(9))
        ));
    }
}
