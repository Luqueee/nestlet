use std::io::{self, Read};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const POLL_INTERVAL: Duration = Duration::from_millis(10);
const REAP_TIMEOUT: Duration = Duration::from_secs(1);
const DIAGNOSTIC_LIMIT: usize = 8192;

use crate::{DiskFormat, ImageError};

fn failure(stage: &'static str, path: PathBuf, source: io::Error) -> ImageError {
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

pub(crate) fn create_overlay(
    qemu_img: &Path,
    base: &Path,
    base_format: DiskFormat,
    overlay: PathBuf,
    timeout: Duration,
) -> Result<(), ImageError> {
    let (stderr, stderr_writer) = diagnostics(&overlay)?;
    let child = Command::new(qemu_img)
        .arg("create")
        .arg("-f")
        .arg("qcow2")
        .arg("-F")
        .arg(match base_format {
            DiskFormat::Qcow2 => "qcow2",
            DiskFormat::Raw => "raw",
        })
        .arg("-b")
        .arg(base)
        .arg(&overlay)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(OwnedFd::from(stderr_writer)))
        .spawn()
        .map_err(|error| failure("run qemu-img", qemu_img.to_owned(), error))?;
    supervise(child, stderr, overlay, timeout)
}

pub(crate) fn convert_overlay(
    qemu_img: &Path,
    overlay: &Path,
    output: PathBuf,
    timeout: Duration,
) -> Result<(), ImageError> {
    let (stderr, writer) = diagnostics(&output)?;
    let child = Command::new(qemu_img)
        .args(["convert", "-f", "qcow2", "-O", "qcow2"])
        .arg(overlay)
        .arg(&output)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(OwnedFd::from(writer)))
        .spawn()
        .map_err(|error| failure("run qemu-img convert", qemu_img.to_owned(), error))?;
    supervise(child, stderr, output, timeout).map_err(|error| ImageError {
        stage: "convert workspace disk",
        ..error
    })
}

fn diagnostics(path: &Path) -> Result<(UnixStream, UnixStream), ImageError> {
    let (reader, writer) = UnixStream::pair()
        .map_err(|error| failure("create qemu-img diagnostics", path.to_owned(), error))?;
    reader
        .set_nonblocking(true)
        .map_err(|error| failure("configure qemu-img diagnostics", path.to_owned(), error))?;
    Ok((reader, writer))
}

fn supervise(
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
                    ..failure("wait for qemu-img", overlay, error)
                });
            }
            Ok(None) => {
                let source = match &diagnostic_error {
                    Some(error) => io::Error::new(
                        io::ErrorKind::TimedOut,
                        format!("qemu-img exceeded its deadline; read diagnostics: {error}"),
                    ),
                    None => {
                        io::Error::new(io::ErrorKind::TimedOut, "qemu-img exceeded its deadline")
                    }
                };
                return Err(terminate(child, overlay, source));
            }
        }
    };
    check_result(status, overlay, &diagnostic, diagnostic_error)
}

fn check_result(
    status: ExitStatus,
    overlay: PathBuf,
    diagnostic: &[u8],
    diagnostic_error: Option<io::Error>,
) -> Result<(), ImageError> {
    if status.success() {
        if let Some(error) = diagnostic_error {
            return Err(failure("read qemu-img diagnostics", overlay, error));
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

fn terminate(mut child: Child, overlay: PathBuf, source: io::Error) -> ImageError {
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
                    io::Error::new(io::ErrorKind::TimedOut, "waiting for qemu-img termination")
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
