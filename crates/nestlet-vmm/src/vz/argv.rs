//! The helper's command line, built from a machine description.
//!
//! Flags only. Direct Linux boot: `--kernel`, `--initramfs`, `--cmdline`. macOS boot:
//! `--boot macos`, `--hardware-model`, `--auxiliary-storage`, `--machine-identifier`,
//! `--vsock-port`. Both: `--cpus`, `--memory-mib`, `--disk <path>[,ro]` repeated in
//! attachment order, and either `--control-socket <path>` or `--control-fd <number>`, an
//! inherited connected socket. A Linux machine with a network also has `--network-fd`, an
//! inherited datagram socket that carries its frames, and `--network-mac`.
//! A disk path is the argument minus one trailing `,ro`, which marks a read-only
//! disk.

use std::ffi::OsString;
use std::io;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};

use super::{CONTROL_VSOCK_PORT, Control};
use crate::{Boot, DiskFormat, MachineSpec, USER_NETWORK_MAC};

const READ_ONLY: &[u8] = b",ro";

fn invalid(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

fn flag(args: &mut Vec<OsString>, name: &str, value: impl Into<OsString>) {
    args.push(name.into());
    args.push(value.into());
}

pub(super) fn helper_args(
    spec: &MachineSpec<'_>,
    control: &Control<'_>,
    network: Option<RawFd>,
) -> io::Result<Vec<OsString>> {
    let mut args = Vec::new();
    match &spec.boot {
        Boot::Direct(boot) => {
            flag(&mut args, "--kernel", boot.kernel.as_os_str());
            flag(&mut args, "--initramfs", boot.initramfs.as_os_str());
            flag(&mut args, "--cmdline", boot.cmdline);
        }
        Boot::SystemDisk(_) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "backend VZ does not support system disk boot",
            ));
        }
        Boot::MacOs(boot) => {
            flag(&mut args, "--boot", "macos");
            flag(
                &mut args,
                "--hardware-model",
                boot.hardware_model.as_os_str(),
            );
            flag(
                &mut args,
                "--auxiliary-storage",
                boot.auxiliary_storage.as_os_str(),
            );
            flag(
                &mut args,
                "--machine-identifier",
                boot.machine_identifier.as_os_str(),
            );
            flag(&mut args, "--vsock-port", CONTROL_VSOCK_PORT.to_string());
        }
    }
    flag(&mut args, "--cpus", spec.resources.cpus.to_string());
    flag(
        &mut args,
        "--memory-mib",
        spec.resources.memory_mib.to_string(),
    );
    for disk in spec.disks {
        if disk.format != DiskFormat::Raw {
            return Err(invalid(format!(
                "the VZ backend attaches raw disks only: {}",
                disk.path.display()
            )));
        }
        let mut value = disk.path.as_os_str().as_bytes().to_vec();
        if disk.read_only {
            value.extend_from_slice(READ_ONLY);
        } else if value.ends_with(READ_ONLY) {
            // The helper would read the suffix as a read-only mark.
            return Err(invalid(format!(
                "a writable disk path may not end in ,ro: {}",
                disk.path.display()
            )));
        }
        flag(&mut args, "--disk", OsString::from_vec(value));
    }
    match control {
        Control::Socket(path) => flag(&mut args, "--control-socket", path.as_os_str()),
        Control::Connected(stream) => {
            flag(&mut args, "--control-fd", stream.as_raw_fd().to_string());
        }
    }
    if let Some(fd) = network {
        flag(&mut args, "--network-fd", fd.to_string());
        flag(&mut args, "--network-mac", USER_NETWORK_MAC);
    }
    Ok(args)
}
