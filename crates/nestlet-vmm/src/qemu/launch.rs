use std::ffi::OsString;
use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Command, Stdio};

use super::QemuMachine;
use crate::diagnostics::Diagnostics;
use crate::{Boot, DiskFormat, DiskRole, MachineSpec};

fn path_option(prefix: &str, path: &Path, suffix: &str) -> OsString {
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

/// A monitor lets the host pause a machine to copy its disk: system disks and running images,
/// not the guest that prepares an image.
fn monitored(spec: &MachineSpec<'_>) -> bool {
    let has = |role| spec.disks.iter().any(|disk| disk.role == role);
    matches!(spec.boot, Boot::SystemDisk(_)) || (has(DiskRole::Workspace) && !has(DiskRole::Input))
}

fn command(executable: &Path, spec: &MachineSpec<'_>, socket: &Path) -> io::Result<Command> {
    let mut command = Command::new(executable);
    command
        .args(["-enable-kvm", "-cpu", "host", "-m"])
        .arg(spec.resources.memory_mib.to_string())
        .arg("-smp")
        .arg(spec.resources.cpus.to_string())
        .args(["-nodefaults", "-no-reboot", "-display", "none"]);
    if matches!(spec.boot, Boot::SystemDisk(_)) {
        command.args(["-machine", "q35"]);
    }
    if let Some(network) = spec.network {
        use std::fmt::Write;
        let mut netdev = String::from("user,id=net0");
        let mut device = String::from("virtio-net-pci,netdev=net0");
        if let Some(bridge) = &network.bridge {
            netdev = match &bridge.tap {
                Some(tap) => format!("tap,id=net0,ifname={tap},script=no,downscript=no"),
                None => format!("bridge,id=net0,br={}", bridge.bridge),
            };
            write!(device, ",mac={}", bridge.mac_string()).unwrap();
        }
        for forward in &network.forwards {
            write!(netdev, ",hostfwd=tcp:{}-{}", forward.host, forward.guest).unwrap();
        }
        command.args(["-netdev", &netdev, "-device", &device, "-serial", "stdio"]);
    } else {
        command.args(["-net", "none"]);
    }
    match &spec.boot {
        Boot::Direct(boot) => {
            command
                .arg("-kernel")
                .arg(boot.kernel)
                .arg("-initrd")
                .arg(boot.initramfs)
                .args(["-append", boot.cmdline]);
        }
        Boot::SystemDisk(boot) => {
            command
                .arg("-drive")
                .arg(path_option(
                    "if=pflash,format=raw,unit=0,readonly=on,file=",
                    boot.code,
                    "",
                ))
                .arg("-drive")
                .arg(path_option(
                    "if=pflash,format=raw,unit=1,file=",
                    boot.vars,
                    "",
                ));
        }
        other => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("backend QEMU does not support {}", other.kind()),
            ));
        }
    }
    if spec.restore {
        command.args(["-incoming", "defer"]);
    }
    if monitored(spec) {
        command.arg("-qmp").arg(path_option(
            "unix:",
            &socket.with_extension("qmp"),
            ",server=on,wait=off",
        ));
    }
    let mut volumes = 0;
    for (index, disk) in spec.disks.iter().enumerate() {
        if disk.role == DiskRole::Volume {
            if disk.format != DiskFormat::Raw || disk.read_only {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "volumes are writable raw disks",
                ));
            }
            command
                .arg("-drive")
                .arg(path_option(
                    "if=none,format=raw,file=",
                    disk.path,
                    &format!(",id=nstvol{volumes}"),
                ))
                .args([
                    "-device",
                    &format!("virtio-blk-pci,drive=nstvol{volumes},serial=nstvol{volumes}"),
                ]);
            volumes += 1;
            continue;
        }
        // The root disk of a system machine is named so a live capture can address it.
        let name = if index == 0 && matches!(spec.boot, Boot::SystemDisk(_)) {
            ",id=system"
        } else {
            ""
        };
        let suffix = match (disk.format, disk.read_only) {
            (DiskFormat::Qcow2, false) => ",if=virtio,format=qcow2",
            (DiskFormat::Qcow2, true) => ",if=virtio,format=qcow2,readonly=on",
            (DiskFormat::Raw, false) => ",if=virtio,format=raw",
            (DiskFormat::Raw, true) => ",if=virtio,format=raw,readonly=on",
        };
        command
            .arg("-drive")
            .arg(path_option("file=", disk.path, &format!("{suffix}{name}")));
    }
    command
        .args(["-device", "virtio-serial-pci"])
        .arg("-chardev")
        .arg(path_option("socket,id=control,path=", socket, ""))
        .args([
            "-device",
            "virtserialport,chardev=control,name=nestlet.control",
        ]);
    Ok(command)
}

pub(super) fn launch(
    executable: &Path,
    spec: &MachineSpec<'_>,
    socket: &Path,
) -> io::Result<QemuMachine> {
    let mut command = command(executable, spec, socket)?;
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
    let child = command
        .stdin(Stdio::null())
        .stdout(stdout)
        .stderr(Stdio::from(OwnedFd::from(writer)))
        .spawn()?;
    Ok(QemuMachine {
        child,
        stderr,
        network,
        qmp: monitored(spec).then(|| socket.with_extension("qmp")),
        captures: 0,
    })
}
