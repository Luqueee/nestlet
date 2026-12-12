//! Host side of the macOS serial control channel.
//!
//! QEMU connects the guest's ISA serial port to a Unix socket as a raw, lossy byte pipe.
//! `bridge` opens a link session over it and hands back an ordinary reliable stream, so the
//! readiness and gRPC code above it needs no knowledge of the serial port.

use std::io;
use std::os::unix::net::UnixStream;

use nestlet_protocol::link;

/// Returns the application end of a new link session over `device`. The session is opened on a
/// helper thread; if it cannot be (guest silent for `config.connect_timeout`) the returned stream
/// reaches EOF.
pub fn bridge(device: UnixStream, config: link::Config) -> io::Result<UnixStream> {
    let (near, far) = UnixStream::pair()?;
    device.set_nonblocking(true)?;
    far.set_nonblocking(true)?;
    std::thread::Builder::new()
        .name("nestlet-serial-link".into())
        .spawn(move || {
            let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return;
            };
            runtime.block_on(async move {
                let (Ok(device), Ok(mut far)) = (
                    tokio::net::UnixStream::from_std(device),
                    tokio::net::UnixStream::from_std(far),
                ) else {
                    return;
                };
                if let Ok(mut app) = link::connect(device, config).await {
                    let _ = tokio::io::copy_bidirectional(&mut app, &mut far).await;
                }
            });
        })?;
    Ok(near)
}

#[cfg(test)]
#[path = "../tests/unit/serial_link.rs"]
mod tests;
