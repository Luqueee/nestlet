//! The helper's command line, built from a machine description.
//!
//! Flags only: `--kernel`, `--initramfs`, `--cmdline`, `--cpus`, `--memory-mib`,
//! `--disk <path>[,ro]` repeated in attachment order, and `--control-socket`.
//! A disk path is the argument minus one trailing `,ro`, which marks a read-only
//! disk.

use std::ffi::OsString;
use std::io;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::Path;

use crate::{DiskFormat, MachineSpec};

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
    control_socket: &Path,
) -> io::Result<Vec<OsString>> {
    let boot = spec.boot.direct("vz")?;
    let mut args = Vec::new();
    flag(&mut args, "--kernel", boot.kernel.as_os_str());
    flag(&mut args, "--initramfs", boot.initramfs.as_os_str());
    flag(&mut args, "--cmdline", boot.cmdline);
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
    flag(&mut args, "--control-socket", control_socket.as_os_str());
    Ok(args)
}
