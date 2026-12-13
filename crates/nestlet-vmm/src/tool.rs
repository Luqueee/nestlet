//! Supervision of the short helper tools that prepare disks.

use std::io::{self, Read};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::ImageError;

const POLL_INTERVAL: Duration = Duration::from_millis(10);
const REAP_TIMEOUT: Duration = Duration::from_secs(1);
const DIAGNOSTIC_LIMIT: usize = 8192;

/// The disk tool being supervised; it only decides the wording of failures.
#[derive(Clone, Copy)]
pub(crate) enum Tool {
    QemuImg,
    Cp,
}

enum Step {
    CreateDiagnostics,
    ConfigureDiagnostics,
    Wait,
    ReadDiagnostics,
}

impl Tool {
    fn name(self) -> &'static str {
        match self {
            Self::QemuImg => "qemu-img",
            Self::Cp => "cp",
        }
    }

    fn stage(self, step: Step) -> &'static str {
        match (self, step) {
            (Self::QemuImg, Step::CreateDiagnostics) => "create qemu-img diagnostics",
            (Self::QemuImg, Step::ConfigureDiagnostics) => "configure qemu-img diagnostics",
            (Self::QemuImg, Step::Wait) => "wait for qemu-img",
            (Self::QemuImg, Step::ReadDiagnostics) => "read qemu-img diagnostics",
            (Self::Cp, Step::CreateDiagnostics) => "create cp diagnostics",
            (Self::Cp, Step::ConfigureDiagnostics) => "configure cp diagnostics",
            (Self::Cp, Step::Wait) => "wait for cp",
            (Self::Cp, Step::ReadDiagnostics) => "read cp diagnostics",
        }
    }
}

pub(crate) fn failure(stage: &'static str, path: PathBuf, source: io::Error) -> ImageError {
    ImageError {
        stage,
        path,
        source,
        child: None,
        cleanup: None,
    }
}

fn read_diagnostics(stream: &mut UnixStream, output: &mut Vec<u8>) -> io::Result<()> {
    let mut buffer = [0; DIAGNOSTIC_LIMIT];
    match stream.read(&mut buffer) {
        Ok(count) => {
            let keep = count.min(DIAGNOSTIC_LIMIT - output.len());
            output.extend_from_slice(&buffer[..keep]);
            Ok(())
        }
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(()),
        Err(error) => Err(error),
    }
}

/// Run `command` with captured stderr and no stdin or stdout, bounded by `timeout`.
///
/// A failed spawn is reported at `spawn_stage` for `program`; every other
/// failure names `path`, the file being produced. If termination cannot be
/// confirmed the error carries the child.
pub(crate) fn run(
    tool: Tool,
    mut command: Command,
    program: &Path,
    spawn_stage: &'static str,
    path: PathBuf,
    timeout: Duration,
) -> Result<(), ImageError> {
    let (stderr, writer) = diagnostics(tool, &path)?;
    let child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(OwnedFd::from(writer)))
        .spawn()
        .map_err(|error| failure(spawn_stage, program.to_owned(), error))?;
    supervise(tool, child, stderr, path, timeout)
}

fn diagnostics(tool: Tool, path: &Path) -> Result<(UnixStream, UnixStream), ImageError> {
    let (reader, writer) = UnixStream::pair()
        .map_err(|error| failure(tool.stage(Step::CreateDiagnostics), path.to_owned(), error))?;
    reader.set_nonblocking(true).map_err(|error| {
        failure(
            tool.stage(Step::ConfigureDiagnostics),
            path.to_owned(),
            error,
        )
    })?;
    Ok((reader, writer))
}

fn supervise(
    tool: Tool,
    mut child: Child,
    mut stderr: UnixStream,
    overlay: PathBuf,
    timeout: Duration,
) -> Result<(), ImageError> {
    let started = Instant::now();
    let mut diagnostic = Vec::new();
    let mut diagnostic_error = None;
    let status = loop {
        if diagnostic_error.is_none() {
            diagnostic_error = read_diagnostics(&mut stderr, &mut diagnostic).err();
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                if diagnostic_error.is_none() && diagnostic.len() < DIAGNOSTIC_LIMIT {
                    diagnostic_error = read_diagnostics(&mut stderr, &mut diagnostic).err();
                }
                break status;
            }
            Ok(None) if started.elapsed() < timeout => {
                thread::sleep(POLL_INTERVAL.min(timeout.saturating_sub(started.elapsed())))
            }
            Err(error) => {
                return Err(ImageError {
                    child: Some(child),
                    ..failure(tool.stage(Step::Wait), overlay, error)
                });
            }
            Ok(None) => {
                let source = match &diagnostic_error {
                    Some(error) => io::Error::new(
                        io::ErrorKind::TimedOut,
                        format!(
                            "{} exceeded its deadline; read diagnostics: {error}",
                            tool.name()
                        ),
                    ),
                    None => io::Error::new(
                        io::ErrorKind::TimedOut,
                        format!("{} exceeded its deadline", tool.name()),
                    ),
                };
                return Err(terminate(tool, child, overlay, source));
            }
        }
    };
    check_result(tool, status, overlay, &diagnostic, diagnostic_error)
}

fn check_result(
    tool: Tool,
    status: ExitStatus,
    overlay: PathBuf,
    diagnostic: &[u8],
    diagnostic_error: Option<io::Error>,
) -> Result<(), ImageError> {
    if status.success() {
        if let Some(error) = diagnostic_error {
            return Err(failure(tool.stage(Step::ReadDiagnostics), overlay, error));
        }
    } else {
        let detail = match diagnostic_error {
            Some(error) => format!("; read diagnostics: {error}"),
            None => String::new(),
        };
        return Err(failure(
            "create overlay",
            overlay,
            io::Error::other(format!(
                "{status}: {}{detail}",
                String::from_utf8_lossy(diagnostic).trim()
            )),
        ));
    }
    Ok(())
}

fn terminate(tool: Tool, mut child: Child, overlay: PathBuf, source: io::Error) -> ImageError {
    let kill_error = child.kill().err();
    let reap_started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => {
                return ImageError {
                    cleanup: kill_error,
                    ..failure("create overlay", overlay, source)
                };
            }
            Ok(None) if reap_started.elapsed() < REAP_TIMEOUT => thread::sleep(POLL_INTERVAL),
            Ok(None) => {
                let error = kill_error.unwrap_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::TimedOut,
                        format!("waiting for {} termination", tool.name()),
                    )
                });
                return ImageError {
                    child: Some(child),
                    cleanup: Some(error),
                    ..failure("create overlay", overlay, source)
                };
            }
            Err(error) => {
                let error = match kill_error {
                    Some(kill) => io::Error::other(format!("kill: {kill}; wait: {error}")),
                    None => error,
                };
                return ImageError {
                    child: Some(child),
                    cleanup: Some(error),
                    ..failure("create overlay", overlay, source)
                };
            }
        }
    }
}
