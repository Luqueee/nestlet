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

pub(crate) type ImageError = (
    &'static str,
    PathBuf,
    io::Error,
    Option<Child>,
    Option<io::Error>,
);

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
    overlay: PathBuf,
    timeout: Duration,
) -> Result<(), ImageError> {
    let (stderr, stderr_writer) = UnixStream::pair().map_err(|error| {
        (
            "create qemu-img diagnostics",
            overlay.clone(),
            error,
            None,
            None,
        )
    })?;
    stderr.set_nonblocking(true).map_err(|error| {
        (
            "configure qemu-img diagnostics",
            overlay.clone(),
            error,
            None,
            None,
        )
    })?;
    let child = Command::new(qemu_img)
        .arg("create")
        .arg("-f")
        .arg("qcow2")
        .arg("-F")
        .arg("qcow2")
        .arg("-b")
        .arg(base)
        .arg(&overlay)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(OwnedFd::from(stderr_writer)))
        .spawn()
        .map_err(|error| ("run qemu-img", qemu_img.to_owned(), error, None, None))?;
    supervise(child, stderr, overlay, timeout)
}

pub(crate) fn convert_overlay(
    qemu_img: &Path,
    overlay: &Path,
    output: PathBuf,
    timeout: Duration,
) -> Result<(), ImageError> {
    let (stderr, writer) = UnixStream::pair().map_err(|error| {
        (
            "create qemu-img diagnostics",
            output.clone(),
            error,
            None,
            None,
        )
    })?;
    stderr.set_nonblocking(true).map_err(|error| {
        (
            "configure qemu-img diagnostics",
            output.clone(),
            error,
            None,
            None,
        )
    })?;
    let child = Command::new(qemu_img)
        .args(["convert", "-f", "qcow2", "-O", "qcow2"])
        .arg(overlay)
        .arg(&output)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(OwnedFd::from(writer)))
        .spawn()
        .map_err(|error| {
            (
                "run qemu-img convert",
                qemu_img.to_owned(),
                error,
                None,
                None,
            )
        })?;
    supervise(child, stderr, output, timeout).map_err(|(_, path, error, child, cleanup)| {
        ("convert workspace disk", path, error, child, cleanup)
    })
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
            Err(error) => return Err(("wait for qemu-img", overlay, error, Some(child), None)),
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
            return Err(("read qemu-img diagnostics", overlay, error, None, None));
        }
    } else {
        let detail = match diagnostic_error {
            Some(error) => format!("; read diagnostics: {error}"),
            None => String::new(),
        };
        return Err((
            "create overlay",
            overlay,
            io::Error::other(format!(
                "{status}: {}{detail}",
                String::from_utf8_lossy(diagnostic).trim()
            )),
            None,
            None,
        ));
    }
    Ok(())
}

fn terminate(mut child: Child, overlay: PathBuf, source: io::Error) -> ImageError {
    let kill_error = child.kill().err();
    let reap_started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return ("create overlay", overlay, source, None, kill_error),
            Ok(None) if reap_started.elapsed() < REAP_TIMEOUT => thread::sleep(POLL_INTERVAL),
            Ok(None) => {
                let error = kill_error.unwrap_or_else(|| {
                    io::Error::new(io::ErrorKind::TimedOut, "waiting for qemu-img termination")
                });
                return ("create overlay", overlay, source, Some(child), Some(error));
            }
            Err(error) => {
                let error = match kill_error {
                    Some(kill) => io::Error::other(format!("kill: {kill}; wait: {error}")),
                    None => error,
                };
                return ("create overlay", overlay, source, Some(child), Some(error));
            }
        }
    }
}
