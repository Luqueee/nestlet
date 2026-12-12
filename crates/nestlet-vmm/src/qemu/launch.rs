use std::ffi::OsString;
use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Command, Stdio};

use super::{Diagnostics, QemuMachine};
use crate::{DirectBoot, DiskFormat, MachineSpec};

pub(super) fn path_option(prefix: &str, path: &Path, suffix: &str) -> OsString {
    let mut bytes = prefix.as_bytes().to_vec();
    for &byte in path.as_os_str().as_bytes() {
        bytes.push(byte);
        if byte == b',' {
            bytes.push(byte);
        }
    }
    bytes.extend_from_slice(suffix.as_bytes());
    OsString::from_vec(bytes)
}

/// `-netdev user` argument with the instance's fixed TCP forwards.
pub(super) fn user_netdev(network: &crate::NetworkConfig) -> String {
    use std::fmt::Write;
    let mut netdev = String::from("user,id=net0");
    for forward in &network.forwards {
        write!(netdev, ",hostfwd=tcp:{}-{}", forward.host, forward.guest).unwrap();
    }
    netdev
}

fn command(
    executable: &Path,
    spec: &MachineSpec<'_>,
    boot: &DirectBoot<'_>,
    socket: &Path,
) -> Command {
    let mut command = Command::new(executable);
    command
        .args(["-enable-kvm", "-cpu", "host", "-m"])
        .arg(spec.resources.memory_mib.to_string())
        .arg("-smp")
        .arg(spec.resources.cpus.to_string())
        .args(["-nodefaults", "-no-reboot", "-display", "none"]);
    if let Some(network) = spec.network {
        command.args([
            "-netdev",
            &user_netdev(network),
            "-device",
            "virtio-net-pci,netdev=net0",
            "-serial",
            "stdio",
        ]);
    } else {
        command.args(["-net", "none"]);
    }
    command
        .arg("-kernel")
        .arg(boot.kernel)
        .arg("-initrd")
        .arg(boot.initramfs)
        .args(["-append", boot.cmdline]);
    for disk in spec.disks {
        let suffix = match (disk.format, disk.read_only) {
            (DiskFormat::Qcow2, false) => ",if=virtio,format=qcow2",
            (DiskFormat::Qcow2, true) => ",if=virtio,format=qcow2,readonly=on",
            (DiskFormat::Raw, false) => ",if=virtio,format=raw",
            (DiskFormat::Raw, true) => ",if=virtio,format=raw,readonly=on",
        };
        command
            .arg("-drive")
            .arg(path_option("file=", disk.path, suffix));
    }
    command
        .args(["-device", "virtio-serial-pci"])
        .arg("-chardev")
        .arg(path_option("socket,id=control,path=", socket, ""))
        .args([
            "-device",
            "virtserialport,chardev=control,name=nestlet.control",
        ]);
    command
}

pub(super) fn launch(
    executable: &Path,
    spec: &MachineSpec<'_>,
    boot: &DirectBoot<'_>,
    socket: &Path,
) -> io::Result<QemuMachine> {
    let (reader, writer) = UnixStream::pair()?;
    let stderr = Diagnostics::start(reader)?;
    let (network, stdout) = if spec.network.is_some() {
        let (reader, writer) = UnixStream::pair()?;
        (
            Some(Diagnostics::start_network(reader)?),
            Stdio::from(OwnedFd::from(writer)),
        )
    } else {
        (None, Stdio::null())
    };
    let child = command(executable, spec, boot, socket)
        .stdin(Stdio::null())
        .stdout(stdout)
        .stderr(Stdio::from(OwnedFd::from(writer)))
        .spawn()?;
    Ok(QemuMachine {
        child,
        stderr,
        network,
    })
}
