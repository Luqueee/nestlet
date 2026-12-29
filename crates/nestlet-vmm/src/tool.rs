//! Supervision of the short helper tools that prepare disks.

use crate::ManagedChild;
use crate::sys::{self, OutputReader, RawFd};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};
use std::time::{Duration, Instant};

use crate::ImageError;

const POLL_INTERVAL: Duration = Duration::from_millis(10);
const REAP_TIMEOUT: Duration = Duration::from_secs(1);
const DIAGNOSTIC_LIMIT: usize = 8192;

/// The disk tool being supervised; it only decides the wording of failures.
#[derive(Clone, Copy)]
pub(crate) enum Tool {
    QemuImg,
}

enum Step {
    CreateDiagnostics,
    Wait,
    ReadDiagnostics,
}

impl Tool {
    fn name(self) -> &'static str {
        match self {
            Self::QemuImg => "qemu-img",
        }
    }

    fn stage(self, step: Step) -> &'static str {
        match (self, step) {
            (Self::QemuImg, Step::CreateDiagnostics) => "create qemu-img diagnostics",
            (Self::QemuImg, Step::Wait) => "wait for qemu-img",
            (Self::QemuImg, Step::ReadDiagnostics) => "read qemu-img diagnostics",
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

fn read_diagnostics(stream: &mut OutputReader, output: &mut Vec<u8>) -> io::Result<()> {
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
pub(crate) struct RunOptions<'a> {
    pub timeout: Duration,
    pub inherit: &'a [RawFd],
}

pub(crate) fn run(
    owner: Option<&std::sync::Arc<crate::ProcessOwner>>,
    tool: Tool,
    command: Command,
    program: &Path,
    spawn_stage: &'static str,
    path: PathBuf,
    options: RunOptions<'_>,
) -> Result<(), ImageError> {
    let (stderr, writer) = sys::output_pipe()
        .map_err(|error| failure(tool.stage(Step::CreateDiagnostics), path.clone(), error))?;
    let child = crate::spawner::spawn_configured(
        owner,
        command,
        crate::ProcessRedirect::Null,
        crate::ProcessRedirect::Null,
        crate::ProcessRedirect::Fd(writer),
        options.inherit,
        false,
    )
    .map_err(|error| failure(spawn_stage, program.to_owned(), error))?;
    supervise(tool, child, stderr, path, options.timeout)
}

fn supervise(
    tool: Tool,
    mut child: ManagedChild,
    mut stderr: OutputReader,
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
        // Short slices keep the stderr pipe drained; the exit ends the wait at once.
        match child.wait_timeout(POLL_INTERVAL.min(timeout.saturating_sub(started.elapsed()))) {
            Ok(Some(status)) => {
                if diagnostic_error.is_none() && diagnostic.len() < DIAGNOSTIC_LIMIT {
                    diagnostic_error = read_diagnostics(&mut stderr, &mut diagnostic).err();
                }
                break status;
            }
            Ok(None) if started.elapsed() < timeout => {}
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

fn terminate(
    tool: Tool,
    mut child: ManagedChild,
    overlay: PathBuf,
    source: io::Error,
) -> ImageError {
    let kill_error = child.kill().err();
    match child.wait_timeout(REAP_TIMEOUT) {
        Ok(Some(_)) => ImageError {
            cleanup: kill_error,
            ..failure("create overlay", overlay, source)
        },
        Ok(None) => {
            let error = kill_error.unwrap_or_else(|| {
                io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!("waiting for {} termination", tool.name()),
                )
            });
            ImageError {
                child: Some(child),
                cleanup: Some(error),
                ..failure("create overlay", overlay, source)
            }
        }
        Err(error) => {
            let error = match kill_error {
                Some(kill) => io::Error::other(format!("kill: {kill}; wait: {error}")),
                None => error,
            };
            ImageError {
                child: Some(child),
                cleanup: Some(error),
                ..failure("create overlay", overlay, source)
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_tool_that_fills_the_stderr_pipe_still_finishes() {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "head -c 204800 /dev/zero | tr '\\0' x >&2; exit 3"]);
        let error = run(
            None,
            Tool::QemuImg,
            command,
            Path::new("/bin/sh"),
            "start tool",
            PathBuf::from("overlay"),
            RunOptions {
                timeout: Duration::from_secs(30),
                inherit: &[],
            },
        )
        .unwrap_err();
        assert_eq!(
            error.source.kind(),
            io::ErrorKind::Other,
            "{}",
            error.source
        );
        assert_eq!(
            error.source.to_string(),
            format!("exit status: 3: {}", "x".repeat(DIAGNOSTIC_LIMIT))
        );
    }
}
