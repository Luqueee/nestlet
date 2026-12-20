use std::ffi::OsString;
use std::io;
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};

use super::QemuMachine;
use super::passt::{self, Passt};
use crate::diagnostics::Diagnostics;
use crate::tap::Tap;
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

/// `tap` is the open device of a bridge attachment; QEMU receives its descriptor number.
fn command(
    executable: &Path,
    spec: &MachineSpec<'_>,
    socket: &Path,
    tap: Option<&Tap>,
    passt_socket: Option<&Path>,
) -> io::Result<Command> {
    let mut command = Command::new(executable);
    command
        .args(["-enable-kvm", "-cpu", "host", "-m"])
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
            let tap = tap.ok_or_else(|| io::Error::other("a bridge attachment needs its TAP"))?;
            write!(device, ",mac={}", bridge.mac_string()).unwrap();
            OsString::from(format!("tap,id=net0,fd={}", tap.fd().as_raw_fd()))
        } else {
            let socket = passt_socket
                .ok_or_else(|| io::Error::other("user-mode networking needs its passt socket"))?;
            passt::netdev(socket)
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
    // One vhost-user filesystem per daemon; the daemon, not QEMU, decides how it caches.
    for (index, filesystem) in spec.filesystems.iter().enumerate() {
        filesystem.validate()?;
        command
            .arg("-chardev")
            .arg(path_option(
                &format!("socket,id=nstfs{index},path="),
                &filesystem.socket,
                "",
            ))
            .arg("-device")
            .arg(format!(
                "vhost-user-fs-pci,chardev=nstfs{index},tag={}",
                filesystem.tag
            ));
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

/// `passt` serves the NIC of a user-mode network; the machine owns the process it starts.
pub(super) fn launch(
    executable: &Path,
    passt: Option<&Path>,
    passt_dir: Option<&Path>,
    spec: &MachineSpec<'_>,
    socket: &Path,
) -> io::Result<QemuMachine> {
    // Dropped on every exit, so the device exists only while the child holds it.
    let tap = match spec.network.and_then(|network| network.bridge.as_ref()) {
        Some(bridge) => Some((bridge.tap_source)(&bridge.bridge)?),
        None => None,
    };
    // Dropped with the machine, or here if the launch fails: a passt never outlives its QEMU.
    let passt = match (spec.network, passt, socket.parent()) {
        (Some(network), passt, dir) if network.bridge.is_none() => {
            let passt =
                passt.ok_or_else(|| io::Error::other("user-mode networking needs passt"))?;
            let dir = dir.ok_or_else(|| io::Error::other("the control socket has no directory"))?;
            Some(Passt::start(
                passt,
                dir,
                passt_dir,
                &network.forwards,
                network.host_loopback,
            )?)
        }
        _ => None,
    };
    let passt_socket = passt
        .as_ref()
        .and_then(|_| socket.parent())
        .map(|dir| passt::files(dir, passt_dir).0);
    let mut command = command(
        executable,
        spec,
        socket,
        tap.as_ref(),
        passt_socket.as_deref(),
    )?;
    if let Some(tap) = &tap {
        let fd = tap.fd().as_raw_fd();
        // SAFETY: only fcntl runs between fork and exec; it is async-signal-safe.
        unsafe {
            command.pre_exec(move || {
                if libc::fcntl(fd, libc::F_SETFD, 0) == -1 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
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
    command
        .stdin(Stdio::null())
        .stdout(stdout)
        .stderr(Stdio::from(OwnedFd::from(writer)));
    let mut child = crate::spawner::spawn(command)?;
    // The record is how a later host finds this machine if the kernel did not kill it with us.
    if let Some(dir) = socket.parent()
        && let Err(error) =
            crate::orphans::record(&child, passt.as_ref().map(|passt| &passt.child), dir)
    {
        let _ = child.kill();
        let _ = child.wait();
        return Err(error);
    }
    Ok(QemuMachine {
        child,
        passt,
        stderr,
        network,
        qmp: monitored(spec).then(|| socket.with_extension("qmp")),
        captures: 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BridgeAttachment, DirectBoot, MachineResources, NetworkConfig, Platform};

    fn stand_in(_: &str) -> io::Result<Tap> {
        Ok(Tap::from_parts(
            "nsttest".into(),
            std::fs::File::open("/dev/null")?.into(),
        ))
    }

    fn args_for(network: &NetworkConfig) -> Vec<String> {
        let path = Path::new("/x");
        let spec = MachineSpec {
            platform: Platform::LINUX_X86_64,
            resources: MachineResources::default(),
            boot: Boot::Direct(DirectBoot {
                kernel: path,
                initramfs: path,
                cmdline: "",
            }),
            disks: &[],
            network: Some(network),
            filesystems: &[],
            restore: false,
        };
        let tap = (network.bridge.as_ref().unwrap().tap_source)("br0").unwrap();
        command(path, &spec, path, Some(&tap), None)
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
        command(path, &spec, Path::new("/run/control.sock"), None, None).map(|command| {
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
