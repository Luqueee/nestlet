use std::ffi::OsString;
use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};

use super::diagnostics::Diagnostics;
use crate::{Resources, WorkspaceConfig};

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

pub(crate) fn launch(
    config: &WorkspaceConfig,
    resources: &Resources,
    input_disk: Option<&Path>,
) -> io::Result<(Child, Diagnostics, Option<Diagnostics>)> {
    let (reader, writer) = UnixStream::pair()?;
    let diagnostics = Diagnostics::start(reader)?;
    let network_output = if config.network.is_some() {
        let (reader, writer) = UnixStream::pair()?;
        Some((Diagnostics::start_network(reader)?, writer))
    } else {
        None
    };
    let mut command = Command::new(&config.qemu);
    command.args([
        "-enable-kvm",
        "-cpu",
        "host",
        "-m",
        "256",
        "-smp",
        "1",
        "-nodefaults",
        "-no-reboot",
        "-display",
        "none",
    ]);
    if let Some(network) = &config.network {
        let mut netdev = String::from("user,id=net0");
        for forward in &network.forwards {
            netdev.push_str(&format!(",hostfwd=tcp:{}-{}", forward.host, forward.guest));
        }
        command.args(["-netdev", &netdev, "-device", "virtio-net-pci,netdev=net0"]);
    } else {
        command.args(["-net", "none"]);
    }
    if network_output.is_some() {
        command.args(["-serial", "stdio"]);
    }
    let (network_diagnostics, stdout) = match network_output {
        Some((diagnostics, writer)) => (Some(diagnostics), Stdio::from(OwnedFd::from(writer))),
        None => (None, Stdio::null()),
    };
    command
        .arg("-kernel")
        .arg(&config.kernel)
        .arg("-initrd")
        .arg(&config.initramfs)
        .args(["-append", "console=ttyS0 panic=-1"])
        .arg("-drive")
        .arg(path_option(
            "file=",
            &resources.overlay_path(),
            ",if=virtio,format=qcow2",
        ));
    if let Some(overlay) = resources.workspace_overlay() {
        command
            .arg("-drive")
            .arg(path_option("file=", overlay, ",if=virtio,format=qcow2"));
    }
    if let Some(input) = input_disk {
        command.arg("-drive").arg(path_option(
            "file=",
            input,
            ",if=virtio,format=raw,readonly=on",
        ));
    }
    let child = command
        .args(["-device", "virtio-serial-pci"])
        .arg("-chardev")
        .arg(path_option(
            "socket,id=control,path=",
            &resources.socket_path(),
            "",
        ))
        .args([
            "-device",
            "virtserialport,chardev=control,name=nestlet.control",
        ])
        .stdin(Stdio::null())
        .stdout(stdout)
        .stderr(Stdio::from(OwnedFd::from(writer)))
        .spawn()?;
    Ok((child, diagnostics, network_diagnostics))
}
