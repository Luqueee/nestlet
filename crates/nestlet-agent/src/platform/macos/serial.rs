//! The ISA serial control port as a tokio byte stream.
//!
//! Blocking reads and writes run on two threads instead of the reactor: kqueue support on tty
//! devices is not something we have verified, and the port is slow (about 60 KiB/s) anyway.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};

const DEVICE_ENV: &str = "NESTLET_CONTROL_DEVICE";
const CHUNK: usize = 4096;

/// `/dev/cu.serial*` is the callout side: opening it does not wait for carrier.
fn find_device() -> io::Result<Option<PathBuf>> {
    if let Some(path) = std::env::var_os(DEVICE_ENV) {
        return Ok(Some(path.into()));
    }
    let mut found: Vec<PathBuf> = std::fs::read_dir("/dev")?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("cu.serial"))
        })
        .collect();
    found.sort();
    Ok(found.into_iter().next())
}

/// Raw 8N1 at 115200, no echo, no software or hardware flow control, blocking reads of at least
/// one byte: the settings the lab measurements used.
fn configure(fd: i32) -> io::Result<()> {
    // SAFETY: `fd` is an open descriptor owned by the caller; termios is plain data.
    unsafe {
        let mut tio: libc::termios = std::mem::zeroed();
        if libc::tcgetattr(fd, &mut tio) != 0 {
            return Err(io::Error::last_os_error());
        }
        libc::cfmakeraw(&mut tio);
        tio.c_cflag |= libc::CLOCAL | libc::CREAD;
        tio.c_cflag &= !libc::CRTSCTS;
        tio.c_iflag &= !(libc::IXON | libc::IXOFF);
        tio.c_cc[libc::VMIN] = 1;
        tio.c_cc[libc::VTIME] = 0;
        if libc::cfsetspeed(&mut tio, libc::B115200) != 0
            || libc::tcsetattr(fd, libc::TCSANOW, &tio) != 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

/// Wait for the port to appear, configure it, and return the application side of a duplex pipe
/// whose other side is pumped to and from the device. EOF or an I/O error on the device ends the
/// stream.
pub(crate) async fn open() -> io::Result<DuplexStream> {
    let path = loop {
        if let Some(path) = find_device()? {
            break path;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    open_path(&path)
}

pub(crate) fn open_path(path: &Path) -> io::Result<DuplexStream> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOCTTY)
        .open(path)?;
    configure(file.as_raw_fd())?;
    Ok(pump(file, tokio::runtime::Handle::current()))
}

/// Pump a blocking, bidirectional file to a duplex stream. Split from `open_path` so a pipe or
/// socket can stand in for the tty in tests.
fn pump(device: File, handle: tokio::runtime::Handle) -> DuplexStream {
    let (app, side) = tokio::io::duplex(CHUNK * 2);
    let (mut from_app, mut to_app) = tokio::io::split(side);
    let (mut reader, mut writer) = (device.try_clone().expect("clone device"), device);
    let read_handle = handle.clone();
    std::thread::spawn(move || {
        let mut buffer = [0u8; CHUNK];
        loop {
            match reader.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(count) => {
                    if read_handle
                        .block_on(to_app.write_all(&buffer[..count]))
                        .is_err()
                    {
                        break;
                    }
                }
            }
        }
        let _ = read_handle.block_on(to_app.shutdown());
    });
    std::thread::spawn(move || {
        let mut buffer = [0u8; CHUNK];
        loop {
            match handle.block_on(from_app.read(&mut buffer)) {
                Ok(0) | Err(_) => break,
                Ok(count) => {
                    if writer.write_all(&buffer[..count]).is_err() {
                        break;
                    }
                }
            }
        }
    });
    app
}

#[cfg(test)]
#[path = "../../../tests/unit/macos_serial.rs"]
mod tests;
