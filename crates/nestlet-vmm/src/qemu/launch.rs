use std::ffi::OsString;
use std::io;
#[cfg(target_os = "linux")]
use std::os::{fd::AsRawFd, unix::net::UnixStream, unix::process::CommandExt};
use std::path::Path;
use std::process::Command;

#[cfg(target_os = "linux")]
use super::passt::{self, Passt};
use super::{Monitor, QemuMachine};
use crate::diagnostics::Diagnostics;
use crate::nestlet_net::{Link, NestletNet};
use crate::sys::{RawFd, output_pipe};
use crate::{Boot, DiskFormat, DiskRole, MachineSpec};

/// The hypervisor QEMU uses. It fails without it: a machine is never emulated.
const HYPERVISOR: &[&str] = if cfg!(windows) {
    &["-accel", "whpx"]
} else {
    &["-enable-kvm"]
};

fn path_option(prefix: &str, path: &Path, suffix: &str) -> OsString {
    let mut bytes = prefix.as_bytes().to_vec();
    for &byte in path.as_os_str().as_encoded_bytes() {
        bytes.push(byte);
        if byte == b',' {
            bytes.push(byte);
        }
    }
    bytes.extend_from_slice(suffix.as_bytes());
    // SAFETY: the bytes of an `OsStr`, with whole ASCII characters added.
    unsafe { OsString::from_encoded_bytes_unchecked(bytes) }
}

/// The `-netdev` option that joins the process serving user-mode networking on `socket`.
fn netdev(socket: &Path) -> OsString {
    path_option(
        "stream,id=net0,server=off,addr.type=unix,addr.path=",
        socket,
        "",
    )
}

/// nestlet-net for the NIC of `network`, on a socket next to `control`.
fn start_nestlet_net(
    executable: &Path,
    network: &crate::NetworkConfig,
    control: &Path,
    owner: Option<&std::sync::Arc<crate::ProcessOwner>>,
) -> io::Result<NestletNet> {
    NestletNet::start(
        executable,
        Link::QemuSocket(control.with_file_name("net.sock")),
        network,
        owner,
    )
}

/// A monitor lets the host pause a machine to copy its disk: system disks and running images,
/// not the guest that prepares an image.
fn monitored(spec: &MachineSpec<'_>) -> bool {
    let has = |role| spec.disks.iter().any(|disk| disk.role == role);
    matches!(spec.boot, Boot::SystemDisk(_)) || (has(DiskRole::Workspace) && !has(DiskRole::Input))
}

/// Standard output is the serial port of a guest with a network, which tells when it failed.
fn serial(spec: &MachineSpec<'_>) -> io::Result<(Option<Diagnostics>, crate::ProcessRedirect)> {
    if spec.network.is_none() {
        return Ok((None, crate::ProcessRedirect::Null));
    }
    let (reader, writer) = output_pipe()?;
    Ok((
        Some(Diagnostics::start_network(reader)?),
        crate::ProcessRedirect::Fd(writer),
    ))
}

/// `tap_fd` is the open device of a bridge attachment and `user_netdev` the option that joins
/// QEMU to the process that serves user-mode networking.
fn command(
    executable: &Path,
    spec: &MachineSpec<'_>,
    socket: &Path,
    tap_fd: Option<RawFd>,
    user_netdev: Option<OsString>,
    assets: (
        Option<&Path>,
        Option<&super::confined_launch::ConfinedLaunch>,
    ),
    descriptors: (Option<RawFd>, &[Option<RawFd>], Option<RawFd>),
) -> io::Result<Command> {
    let (data_dir, confined) = assets;
    let (qmp_fd, filesystem_fds, control_fd) = descriptors;
    let mut command = Command::new(executable);
    if let Some(confined) = confined {
        command.arg("-L").arg(&confined.roms);
    } else if let Some(data_dir) = data_dir {
        command.arg("-L").arg(data_dir);
    }
    command
        .args(HYPERVISOR)
        .args(["-cpu", "host", "-m"])
        .arg(spec.resources.memory_mib.to_string())
        .arg("-smp")
        .arg(spec.resources.cpus.to_string())
        .args(["-nodefaults", "-no-reboot", "-display", "none"]);
    // The daemons map guest memory, so it must be shared: a memfd-backed RAM block that every
    // launch of the machine, restored ones included, declares alike.
    let shared = !spec.filesystems.is_empty();
    if shared {
        command.arg("-object").arg(format!(
            "memory-backend-memfd,id=mem,size={}M,share=on",
            spec.resources.memory_mib
        ));
    }
    let machine = match (matches!(spec.boot, Boot::SystemDisk(_)), shared) {
        (true, true) => Some("q35,memory-backend=mem"),
        (true, false) => Some("q35"),
        (false, true) => Some("memory-backend=mem"),
        (false, false) => None,
    };
    if let Some(machine) = machine {
        command.args(["-machine", machine]);
    }
    if let Some(network) = spec.network {
        use std::fmt::Write;
        let mut device = String::from("virtio-net-pci,netdev=net0");
        let netdev = if let Some(bridge) = &network.bridge {
            let tap =
                tap_fd.ok_or_else(|| io::Error::other("a bridge attachment needs its TAP"))?;
            write!(device, ",mac={}", bridge.mac_string()).unwrap();
            OsString::from(format!("tap,id=net0,fd={tap}"))
        } else {
            write!(device, ",mac={}", crate::USER_NETWORK_MAC).unwrap();
            user_netdev
                .ok_or_else(|| io::Error::other("user-mode networking needs its passt socket"))?
        };
        command
            .arg("-netdev")
            .arg(netdev)
            .args(["-device", &device, "-serial", "stdio"]);
    } else {
        command.args(["-net", "none"]);
    }
    match &spec.boot {
        Boot::Direct(boot) => {
            // A confined QEMU has the firmware in its sealed ROM map, as its default BIOS.
            if let (Some(firmware), None) = (boot.firmware, confined) {
                command.arg("-bios").arg(firmware);
            }
            command
                .arg("-kernel")
                .arg(
                    confined
                        .and_then(|assets| assets.kernel.as_deref())
                        .map_or(boot.kernel, Path::new),
                )
                .arg("-initrd")
                .arg(
                    confined
                        .and_then(|assets| assets.initrd.as_deref())
                        .map_or(boot.initramfs, Path::new),
                )
                .args(["-append", boot.cmdline]);
        }
        Boot::SystemDisk(boot) => {
            command
                .arg("-drive")
                .arg(path_option(
                    "if=pflash,format=raw,unit=0,readonly=on,file=",
                    confined
                        .and_then(|assets| assets.code.as_deref())
                        .map_or(boot.code, Path::new),
                    "",
                ))
                .arg("-drive")
                .arg(path_option(
                    "if=pflash,format=raw,unit=1,file=",
                    confined
                        .and_then(|assets| assets.vars.as_deref())
                        .map_or(boot.vars, Path::new),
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
        if let Some(fd) = qmp_fd {
            command
                .arg("-chardev")
                .arg(format!("socket,id=nestlet-qmp,fd={fd}"))
                .args(["-mon", "chardev=nestlet-qmp,mode=control"]);
        } else {
            command.arg("-qmp").arg(path_option(
                "unix:",
                &socket.with_extension("qmp"),
                ",server=on,wait=off",
            ));
        }
    }
    if let Some(confined) = confined {
        for (graph, device) in &confined.disks {
            command
                .arg("-blockdev")
                .arg(graph)
                .arg("-device")
                .arg(device);
        }
    } else {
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
                        &format!(
                            "virtio-blk-pci,drive=nstvol{volumes},werror=report,serial=nstvol{volumes}"
                        ),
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
            // `werror=report`: see `ConfinedLaunch`.
            let suffix = match (disk.format, disk.read_only) {
                (DiskFormat::Qcow2, false) => ",if=virtio,format=qcow2,werror=report",
                (DiskFormat::Qcow2, true) => ",if=virtio,format=qcow2,readonly=on",
                (DiskFormat::Raw, false) => ",if=virtio,format=raw,werror=report",
                (DiskFormat::Raw, true) => ",if=virtio,format=raw,readonly=on",
            };
            command
                .arg("-drive")
                .arg(path_option("file=", disk.path, &format!("{suffix}{name}")));
        }
    }
    // One vhost-user filesystem per daemon; the daemon, not QEMU, decides how it caches.
    for (index, filesystem) in spec.filesystems.iter().enumerate() {
        filesystem.validate()?;
        command.arg("-chardev");
        match &filesystem.socket {
            crate::FilesystemSocket::Path(path) => {
                command.arg(path_option(
                    &format!("socket,id=nstfs{index},path="),
                    path,
                    "",
                ));
            }
            crate::FilesystemSocket::Connected(_) => {
                let fd = filesystem_fds
                    .get(index)
                    .copied()
                    .flatten()
                    .ok_or_else(|| {
                        io::Error::other("connected filesystem endpoint was already consumed")
                    })?;
                command.arg(format!("socket,id=nstfs{index},fd={fd}"));
            }
        }
        command.arg("-device").arg(format!(
            "vhost-user-fs-pci,chardev=nstfs{index},tag={}",
            filesystem.tag
        ));
    }
    command
        .args(["-device", "virtio-serial-pci"])
        .arg("-chardev");
    if let Some(fd) = control_fd {
        command.arg(format!("socket,id=control,fd={fd}"));
    } else {
        command.arg(path_option("socket,id=control,path=", socket, ""));
    }
    command.args([
        "-device",
        "virtserialport,chardev=control,name=nestlet.control",
    ]);
    Ok(command)
}

/// Start QEMU where it inherits no descriptors: each socket is a file next to `socket`.
#[cfg(not(target_os = "linux"))]
pub(super) fn launch(
    executable: &Path,
    nestlet_net: Option<&Path>,
    data_dir: Option<&Path>,
    spec: &MachineSpec<'_>,
    socket: &Path,
) -> io::Result<QemuMachine> {
    // Dropped with the machine, or here if the launch fails.
    let nestlet_net = spec
        .network
        .map(|network| {
            let executable = nestlet_net
                .ok_or_else(|| io::Error::other("user-mode networking needs nestlet-net"))?;
            start_nestlet_net(executable, network, socket, None)
        })
        .transpose()?;
    let command = command(
        executable,
        spec,
        socket,
        None,
        nestlet_net
            .as_ref()
            .and_then(|helper| helper.socket.as_deref())
            .map(netdev),
        (data_dir, None),
        (None, &[], None),
    )?;
    let (reader, writer) = output_pipe()?;
    let stderr = Diagnostics::start(reader)?;
    let (network, stdout) = serial(spec)?;
    #[cfg(not(windows))]
    let stdin = crate::ProcessRedirect::Null;
    // A pipe nobody writes to: `-serial stdio` reads NUL without end there, on a whole processor.
    #[cfg(windows)]
    let stdin = crate::ProcessRedirect::Fd(io::pipe()?.0.into());
    let child = crate::spawner::spawn_configured(
        None,
        command,
        stdin,
        stdout,
        crate::ProcessRedirect::Fd(writer),
        &[],
        false,
    )?;
    Ok(QemuMachine {
        child,
        nestlet_net,
        stderr,
        network,
        qmp: monitored(spec).then(|| Monitor::Path(socket.with_extension("qmp"))),
        captures: 0,
        system_node: None,
    })
}

/// `passt`, or `nestlet-net` when it is named, serves the NIC of a user-mode network; the machine
/// owns the process it starts.
#[cfg(target_os = "linux")]
pub(super) fn launch(
    executable: &Path,
    (passt, nestlet_net): (Option<&Path>, Option<&Path>),
    passt_dir: Option<&Path>,
    monitor_options: (
        Option<&Path>,
        bool,
        bool,
        Option<&std::fs::File>,
        &Path,
        std::time::Duration,
    ),
    owner: Option<&std::sync::Arc<crate::ProcessOwner>>,
    spec: &MachineSpec<'_>,
    control: (&Path, Option<UnixStream>),
) -> io::Result<QemuMachine> {
    let (socket, control_stream) = control;
    let (data_dir, qmp_stream, passt_stream, sealed_executable, image_tool, timeout) =
        monitor_options;
    let confined = if let Some(owner) = owner.filter(|owner| owner.mapped_descriptor().is_some()) {
        if control_stream.is_none() || !qmp_stream || (spec.network.is_some() && !passt_stream) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "confined launch needs connected control, QMP and network streams",
            ));
        }
        if spec
            .filesystems
            .iter()
            .any(|filesystem| !matches!(&filesystem.socket, crate::FilesystemSocket::Connected(_)))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "confined launch needs connected filesystem streams",
            ));
        }
        let rom_dir = data_dir.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "confined launch needs verified ROMs",
            )
        })?;
        Some(super::confined_launch::ConfinedLaunch::prepare(
            owner, image_tool, rom_dir, spec, timeout,
        )?)
    } else {
        None
    };
    if owner.is_some() {
        use std::os::unix::ffi::OsStrExt;
        if control_stream.is_none() && socket.as_os_str().as_bytes().len() >= 108
            || !qmp_stream
                && monitored(spec)
                && socket.with_extension("qmp").as_os_str().as_bytes().len() >= 108
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("QEMU Unix socket path is too long: {}", socket.display()),
            ));
        }
    }
    // Dropped on every exit, so the device exists only while the child holds it.
    let tap = match spec.network.and_then(|network| network.bridge.as_ref()) {
        Some(bridge) => Some((bridge.tap_source)(&bridge.bridge)?),
        None => None,
    };
    let target = owner.and_then(|owner| owner.mapped_descriptor().map(|(_, target)| target));
    let tap_duplicate = match tap.as_ref() {
        Some(tap) if Some(tap.fd().as_raw_fd()) == target => Some(tap.fd().try_clone()?),
        _ => None,
    };
    let tap_fd = tap_duplicate
        .as_ref()
        .map(AsRawFd::as_raw_fd)
        .or_else(|| tap.as_ref().map(|tap| tap.fd().as_raw_fd()));
    // A socket whose path does not fit an address is connected here and inherited instead.
    let qmp_stream = qmp_stream || !crate::fits_socket_address(&socket.with_extension("qmp"));
    let passt_stream = passt_stream
        || socket
            .parent()
            .is_some_and(|dir| !crate::fits_socket_address(&passt::files(dir, passt_dir).0));
    // Dropped with the machine, or here if the launch fails: neither program outlives its QEMU.
    let nestlet_net = match (spec.network, nestlet_net) {
        (Some(network), Some(executable)) if network.bridge.is_none() => {
            Some(start_nestlet_net(executable, network, socket, owner)?)
        }
        _ => None,
    };
    let mut passt = match (spec.network, passt, socket.parent()) {
        (Some(network), passt, dir) if network.bridge.is_none() && nestlet_net.is_none() => {
            let passt =
                passt.ok_or_else(|| io::Error::other("user-mode networking needs passt"))?;
            let dir = dir.ok_or_else(|| io::Error::other("the control socket has no directory"))?;
            Some(Passt::start(
                passt,
                dir,
                passt_dir,
                &network.forwards,
                network.host_loopback,
                owner,
                passt_stream,
            )?)
        }
        _ => None,
    };
    let passt_socket = passt
        .as_ref()
        .and_then(|_| socket.parent())
        .map(|dir| passt::files(dir, passt_dir).0);
    if let Some(process) = passt.as_mut()
        && let Some(stream) = process.qemu_peer.as_mut()
        && Some(stream.as_raw_fd()) == target
    {
        *stream = stream.try_clone()?;
    }
    let passt_fd = passt
        .as_ref()
        .and_then(|process| process.qemu_peer.as_ref())
        .map(AsRawFd::as_raw_fd);
    let user_netdev = match (passt_fd, passt_socket.as_deref()) {
        (Some(fd), _) => Some(passt::netdev_fd(fd)),
        (None, Some(socket)) => Some(netdev(socket)),
        (None, None) => nestlet_net
            .as_ref()
            .and_then(|helper| helper.socket.as_deref())
            .map(netdev),
    };
    let (qmp_host, mut qmp_child) = if qmp_stream && monitored(spec) {
        let (host, child) = UnixStream::pair()?;
        (Some(host), Some(child))
    } else {
        (None, None)
    };
    if let Some(stream) = qmp_child.as_mut()
        && Some(stream.as_raw_fd()) == target
    {
        *stream = stream.try_clone()?;
    }
    let mut control_stream = control_stream;
    if let Some(stream) = control_stream.as_mut()
        && Some(stream.as_raw_fd()) == target
    {
        *stream = stream.try_clone()?;
    }
    let qmp_fd = qmp_child.as_ref().map(AsRawFd::as_raw_fd);
    let control_fd = control_stream.as_ref().map(AsRawFd::as_raw_fd);
    for filesystem in spec.filesystems {
        filesystem.validate()?;
    }
    let mut filesystem_streams = Vec::with_capacity(spec.filesystems.len());
    for filesystem in spec.filesystems {
        let stream = match &filesystem.socket {
            crate::FilesystemSocket::Path(_) => None,
            crate::FilesystemSocket::Connected(stream) => Some(
                stream
                    .lock()
                    .map_err(|_| io::Error::other("filesystem endpoint lock was poisoned"))?
                    .take()
                    .ok_or_else(|| {
                        io::Error::other("connected filesystem endpoint was already consumed")
                    })?,
            ),
        };
        let stream = match stream {
            Some(stream) if Some(stream.as_raw_fd()) == target => Some(stream.try_clone()?),
            other => other,
        };
        filesystem_streams.push(stream);
    }
    let filesystem_fds: Vec<_> = filesystem_streams
        .iter()
        .map(|stream| stream.as_ref().map(AsRawFd::as_raw_fd))
        .collect();
    let mut command = command(
        executable,
        spec,
        socket,
        tap_fd,
        user_netdev,
        (data_dir, confined.as_ref()),
        (qmp_fd, &filesystem_fds, control_fd),
    )?;
    let mut base_fds = [-1; 4];
    let mut base_count = 0;
    for fd in tap_fd
        .into_iter()
        .chain(qmp_fd)
        .chain(passt_fd)
        .chain(control_fd)
    {
        base_fds[base_count] = fd;
        base_count += 1;
    }
    let extra_fds: Vec<_> = filesystem_fds
        .iter()
        .copied()
        .flatten()
        .chain(confined.iter().flat_map(|assets| assets.descriptors()))
        .collect();
    let mut all_fds = Vec::new();
    if !extra_fds.is_empty() {
        all_fds.reserve(base_count + extra_fds.len());
        all_fds.extend_from_slice(&base_fds[..base_count]);
        all_fds.extend_from_slice(&extra_fds);
    }
    let inherited = if extra_fds.is_empty() {
        &base_fds[..base_count]
    } else {
        &all_fds
    };
    // SAFETY: fcntl is async-signal-safe and the descriptors remain open through spawn.
    unsafe {
        command.pre_exec(move || {
            for &fd in base_fds[..base_count].iter().chain(&extra_fds) {
                let flags = libc::fcntl(fd, libc::F_GETFD);
                if flags < 0 || libc::fcntl(fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) < 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
    let (reader, writer) = output_pipe()?;
    let stderr = Diagnostics::start(reader)?;
    let (network, stdout) = serial(spec)?;
    let mut child = if let Some(executable) = sealed_executable {
        let owner =
            owner.ok_or_else(|| io::Error::other("sealed executable has no process owner"))?;
        crate::spawner::spawn_with_executable(
            owner,
            &command,
            executable,
            (
                crate::ProcessRedirect::Null,
                stdout,
                crate::ProcessRedirect::Fd(writer),
            ),
            inherited,
            false,
        )?
    } else {
        crate::spawner::spawn_configured(
            owner,
            command,
            crate::ProcessRedirect::Null,
            stdout,
            crate::ProcessRedirect::Fd(writer),
            inherited,
            false,
        )?
    };
    drop(filesystem_streams);
    drop(control_stream);
    drop(qmp_child);
    if let Some(passt) = &mut passt {
        drop(passt.qemu_peer.take());
    }
    // The record is how a later host finds this machine if the kernel did not kill it with us.
    if confined.is_none()
        && let Some(dir) = socket.parent()
        && let Err(error) = crate::orphans::record(
            &child,
            passt
                .as_ref()
                .map(|passt| &passt.child)
                .or(nestlet_net.as_ref().map(|helper| &helper.child)),
            dir,
        )
    {
        let _ = child.kill();
        let _ = child.wait();
        return Err(error);
    }
    Ok(QemuMachine {
        child,
        passt,
        nestlet_net,
        stderr,
        network,
        qmp: if monitored(spec) {
            Some(match qmp_host {
                Some(stream) => Monitor::Stream {
                    pending: Some(stream),
                    ready: None,
                },
                None => Monitor::Path(socket.with_extension("qmp")),
            })
        } else {
            None
        },
        owner: owner.cloned(),
        captures: 0,
        system_node: if confined.is_some() && matches!(spec.boot, Boot::SystemDisk(_)) {
            Some("nestlet-disk-0".to_owned())
        } else {
            None
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(target_os = "linux")]
    use crate::{BridgeAttachment, NetworkConfig, tap::Tap};
    use crate::{DirectBoot, MachineResources, Platform};

    #[test]
    fn the_netdev_escapes_commas_of_the_socket_path() {
        assert_eq!(
            netdev(Path::new("/a,b/passt.sock")),
            "stream,id=net0,server=off,addr.type=unix,addr.path=/a,,b/passt.sock"
        );
    }

    #[test]
    fn explicit_rom_directory_is_passed_without_changing_default() {
        let path = Path::new("/x");
        let spec = MachineSpec {
            platform: Platform::LINUX_X86_64,
            resources: MachineResources::default(),
            boot: Boot::Direct(DirectBoot {
                kernel: path,
                initramfs: path,
                firmware: None,
                cmdline: "",
            }),
            disks: &[],
            network: None,
            filesystems: &[],
            restore: false,
        };
        let build = |dir| {
            command(
                path,
                &spec,
                path,
                None,
                None,
                (dir, None),
                (None, &[], None),
            )
            .unwrap()
            .get_args()
            .map(|arg| arg.to_owned())
            .collect::<Vec<_>>()
        };
        assert!(!build(None).iter().any(|arg| arg == "-L"));
        let args = build(Some(Path::new("/verified/roms")));
        assert!(
            args.windows(2)
                .any(|pair| pair[0] == "-L" && pair[1] == "/verified/roms")
        );
    }

    #[cfg(target_os = "linux")]
    fn stand_in(_: &str) -> io::Result<Tap> {
        Ok(Tap::from_parts(
            "nsttest".into(),
            std::fs::File::open("/dev/null")?.into(),
        ))
    }

    #[cfg(target_os = "linux")]
    fn args_for(network: &NetworkConfig) -> Vec<String> {
        let path = Path::new("/x");
        let spec = MachineSpec {
            platform: Platform::LINUX_X86_64,
            resources: MachineResources::default(),
            boot: Boot::Direct(DirectBoot {
                kernel: path,
                initramfs: path,
                firmware: None,
                cmdline: "",
            }),
            disks: &[],
            network: Some(network),
            filesystems: &[],
            restore: false,
        };
        let tap = (network.bridge.as_ref().unwrap().tap_source)("br0").unwrap();
        command(
            path,
            &spec,
            path,
            Some(tap.fd().as_raw_fd()),
            None,
            (None, None),
            (None, &[], None),
        )
        .unwrap()
        .get_args()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect()
    }

    fn args_with(
        boot: Boot<'_>,
        filesystems: &[crate::FilesystemAttach],
        restore: bool,
    ) -> io::Result<Vec<String>> {
        let path = Path::new("/x");
        let spec = MachineSpec {
            platform: Platform::LINUX_X86_64,
            resources: MachineResources {
                cpus: 2,
                memory_mib: 768,
            },
            boot,
            disks: &[],
            network: None,
            filesystems,
            restore,
        };
        command(
            path,
            &spec,
            Path::new("/run/control.sock"),
            None,
            None,
            (None, None),
            (None, &[], None),
        )
        .map(|command| {
            command
                .get_args()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect()
        })
    }

    fn direct() -> Boot<'static> {
        let path = Path::new("/x");
        Boot::Direct(DirectBoot {
            kernel: path,
            initramfs: path,
            firmware: None,
            cmdline: "",
        })
    }

    fn fs(socket: &str, tag: &str) -> crate::FilesystemAttach {
        crate::FilesystemAttach {
            socket: socket.into(),
            tag: tag.into(),
        }
    }

    fn pairs(args: &[String], flag: &str) -> Vec<String> {
        args.windows(2)
            .filter(|pair| pair[0] == flag)
            .map(|pair| pair[1].clone())
            .collect()
    }

    #[test]
    fn only_a_direct_boot_with_a_firmware_gets_bios() {
        let path = Path::new("/x");
        let direct_with = |firmware| {
            Boot::Direct(DirectBoot {
                kernel: path,
                initramfs: path,
                firmware,
                cmdline: "",
            })
        };
        let bios = |boot| pairs(&args_with(boot, &[], false).unwrap(), "-bios");
        assert_eq!(
            bios(direct_with(Some(Path::new("/guest/qboot.rom")))),
            ["/guest/qboot.rom"]
        );
        assert!(bios(direct_with(None)).is_empty());
        let system = Boot::SystemDisk(crate::SystemDiskBoot {
            code: path,
            vars: path,
        });
        assert!(bios(system).is_empty());
    }

    #[test]
    fn directory_mounts_add_shared_memory_and_one_vhost_user_device_each_in_order() {
        let list = [
            fs("/run/a/fs.sock", "nstvol0"),
            fs("/run/b/fs,odd.sock", "nstvol1"),
        ];
        let args = args_with(direct(), &list, false).unwrap();
        assert_eq!(
            pairs(&args, "-object"),
            ["memory-backend-memfd,id=mem,size=768M,share=on"]
        );
        assert_eq!(pairs(&args, "-machine"), ["memory-backend=mem"]);
        assert_eq!(pairs(&args, "-m"), ["768"]);
        let chardevs: Vec<_> = pairs(&args, "-chardev")
            .into_iter()
            .filter(|c| c.starts_with("socket,id=nstfs"))
            .collect();
        // A comma in a path is doubled, so it stays inside the option.
        assert_eq!(
            chardevs,
            [
                "socket,id=nstfs0,path=/run/a/fs.sock",
                "socket,id=nstfs1,path=/run/b/fs,,odd.sock",
            ]
        );
        let devices: Vec<_> = pairs(&args, "-device")
            .into_iter()
            .filter(|d| d.starts_with("vhost-user-fs-pci"))
            .collect();
        assert_eq!(
            devices,
            [
                "vhost-user-fs-pci,chardev=nstfs0,tag=nstvol0",
                "vhost-user-fs-pci,chardev=nstfs1,tag=nstvol1",
            ]
        );
        // The control channel keeps its own chardev.
        assert!(
            chardevs_of(&args).contains(&"socket,id=control,path=/run/control.sock".to_owned())
        );
        // Restoring declares exactly the same devices.
        let restored = args_with(direct(), &list, true).unwrap();
        let without = |args: &[String]| -> Vec<String> {
            args.iter()
                .filter(|a| *a != "-incoming" && *a != "defer")
                .cloned()
                .collect()
        };
        assert_eq!(without(&restored), args);
        assert!(restored.iter().any(|a| a == "-incoming"));
    }

    fn chardevs_of(args: &[String]) -> Vec<String> {
        pairs(args, "-chardev")
    }

    #[test]
    fn a_system_disk_machine_shares_its_memory_through_its_machine_type() {
        let path = Path::new("/x");
        let boot = || {
            Boot::SystemDisk(crate::SystemDiskBoot {
                code: path,
                vars: path,
            })
        };
        let with = args_with(boot(), &[fs("/s", "t")], false).unwrap();
        assert_eq!(pairs(&with, "-machine"), ["q35,memory-backend=mem"]);
        let without = args_with(boot(), &[], false).unwrap();
        assert_eq!(pairs(&without, "-machine"), ["q35"]);
    }

    #[test]
    fn a_machine_without_directory_mounts_has_no_shared_memory_or_filesystem_devices() {
        let args = args_with(direct(), &[], false).unwrap();
        assert!(pairs(&args, "-object").is_empty());
        assert!(pairs(&args, "-machine").is_empty());
        assert!(
            !args
                .iter()
                .any(|a| a.contains("vhost-user") || a.contains("nstfs") || a.contains("memfd"))
        );
    }

    #[test]
    fn a_tag_that_could_add_device_options_is_refused() {
        for tag in ["", "a,b", "has space", &"t".repeat(37), "caf\u{e9}"] {
            let error = args_with(direct(), &[fs("/s", tag)], false).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{tag:?}");
        }
        assert!(args_with(direct(), &[fs("/s", &"t".repeat(36))], false).is_ok());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn every_launch_of_a_machine_reuses_its_mac_and_gets_a_descriptor_not_a_helper() {
        let mut bridge = BridgeAttachment::new("br0").unwrap();
        bridge.tap_source = stand_in;
        let network = NetworkConfig {
            bridge: Some(bridge),
            ..Default::default()
        };
        let (first, second) = (args_for(&network), args_for(&network));
        let device = |args: &[String]| {
            args.iter()
                .find(|arg| arg.starts_with("virtio-net-pci"))
                .cloned()
                .unwrap()
        };
        assert_eq!(device(&first), device(&second));
        assert!(device(&first).contains(&format!(
            "mac={}",
            network.bridge.as_ref().unwrap().mac_string()
        )));
        assert!(first.iter().any(|arg| arg.starts_with("tap,id=net0,fd=")));
        assert!(!first.iter().any(|arg| arg.contains("bridge,id=")));
    }
}
