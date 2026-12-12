//! macOS guests: UEFI and OpenCore, SATA disks, an ISA serial control port and an optional
//! memory-state restore. The device set mirrors the one the image bundle's state was saved
//! with; changing any device here invalidates saved states.

use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::launch::{path_option, user_netdev};
use super::{Diagnostics, QemuMachine};
use crate::{Boot, DiskFormat, DiskRole, MachineSpec, Platform, UefiBoot};

pub(super) const KVM: &str = "/dev/kvm";
pub(super) const IGNORE_MSRS: &str = "/sys/module/kvm/parameters/ignore_msrs";
/// Fixed so a restored guest sees the NIC it was saved with.
const MAC: &str = "52:54:00:c9:18:27";
const RESTORE_TIMEOUT: Duration = Duration::from_secs(120);

/// macOS needs `/dev/kvm` and `kvm.ignore_msrs=Y`; the latter is a host setting we never change.
pub(super) fn check_host(kvm: &Path, ignore_msrs: &Path) -> io::Result<()> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .open(kvm)
        .map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("cannot open {}: {error}", kvm.display()),
            )
        })?;
    let value = fs::read_to_string(ignore_msrs).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!("cannot read {}: {error}", ignore_msrs.display()),
        )
    })?;
    if value.trim() != "Y" {
        return Err(io::Error::other(format!(
            "macOS guests need kvm.ignore_msrs=Y but {} is {:?}",
            ignore_msrs.display(),
            value.trim()
        )));
    }
    Ok(())
}

fn smp(cpus: u32) -> String {
    if cpus > 1 && cpus.is_multiple_of(2) {
        format!("{cpus},cores={},threads=2,sockets=1", cpus / 2)
    } else {
        format!("{cpus},cores={cpus},threads=1,sockets=1")
    }
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

pub(super) fn command(
    executable: &Path,
    spec: &MachineSpec<'_>,
    uefi: &UefiBoot<'_>,
    restore: bool,
    socket: &Path,
    qmp: &Path,
) -> io::Result<Command> {
    if spec.platform != Platform::MACOS_X86_64 {
        return Err(invalid("UEFI boot is only implemented for macos/x86_64"));
    }
    let [root] = spec.disks else {
        return Err(invalid("a macOS machine takes exactly one root disk"));
    };
    if root.role != DiskRole::Root {
        return Err(invalid("a macOS machine takes exactly one root disk"));
    }
    let format = match root.format {
        DiskFormat::Qcow2 => "qcow2",
        DiskFormat::Raw => "raw",
    };
    let root_options = format!(
        ",format={format},discard=unmap,detect-zeroes=unmap{}",
        if root.read_only { ",readonly=on" } else { "" }
    );
    let mut command = Command::new(executable);
    command
        .args(["-enable-kvm", "-m"])
        .arg(spec.resources.memory_mib.to_string())
        .args(["-cpu", uefi.cpu_model, "-machine", uefi.machine])
        .args(["-device", "qemu-xhci,id=xhci"])
        .args([
            "-device",
            "usb-kbd,bus=xhci.0",
            "-device",
            "usb-tablet,bus=xhci.0",
        ])
        .arg("-smp")
        .arg(smp(spec.resources.cpus))
        .arg("-device")
        .arg(format!(
            "isa-applesmc,osk={}",
            uefi.smc_osk.replace(',', ",,")
        ))
        .arg("-drive")
        .arg(path_option(
            "if=pflash,format=raw,readonly=on,file=",
            uefi.firmware_code,
            "",
        ))
        .arg("-drive")
        .arg(path_option(
            "if=pflash,format=raw,file=",
            uefi.firmware_vars,
            "",
        ))
        .args(["-smbios", "type=2", "-device", "ich9-ahci,id=sata"])
        .arg("-drive")
        .arg(path_option(
            "id=OpenCoreBoot,if=none,snapshot=on,format=raw,file=",
            uefi.loader_disk,
            "",
        ))
        .args(["-device", "ide-hd,bus=sata.2,drive=OpenCoreBoot"])
        .arg("-drive")
        .arg(path_option(
            "id=MacHDD,if=none,file=",
            root.path,
            &root_options,
        ))
        .args(["-device", "ide-hd,bus=sata.4,drive=MacHDD"]);
    let netdev = match spec.network {
        Some(network) => user_netdev(network),
        None => "user,id=net0,restrict=on".to_owned(),
    };
    command
        .args(["-netdev", &netdev])
        .args([
            "-device",
            &format!("virtio-net-pci,netdev=net0,id=net0,mac={MAC}"),
        ])
        .args(["-device", "vmware-svga", "-display", "none", "-no-reboot"])
        .arg("-chardev")
        .arg(path_option("socket,id=control,path=", socket, ""))
        .args(["-device", "isa-serial,chardev=control"]);
    if restore {
        command
            .arg("-qmp")
            .arg(path_option("unix:", qmp, ",server=on,wait=off"))
            .args(["-incoming", "defer"]);
    }
    Ok(command)
}

pub(super) fn launch(
    executable: &Path,
    spec: &MachineSpec<'_>,
    control_socket: &Path,
) -> io::Result<QemuMachine> {
    let (uefi, state) = match &spec.boot {
        Boot::Uefi(uefi) => (uefi, None),
        Boot::Restore(restore) => (&restore.uefi, Some(restore.state)),
        Boot::Direct(_) => unreachable!("direct boot is handled by the Linux launcher"),
    };
    check_host(Path::new(KVM), Path::new(IGNORE_MSRS))?;
    let qmp = control_socket.with_extension("qmp");
    let mut command = command(
        executable,
        spec,
        uefi,
        state.is_some(),
        control_socket,
        &qmp,
    )?;
    let (reader, writer) = UnixStream::pair()?;
    let stderr = Diagnostics::start(reader)?;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(OwnedFd::from(writer)))
        .spawn()?;
    if let Some(state) = state
        && let Err(error) = restore(&mut child, &qmp, state, RESTORE_TIMEOUT)
    {
        let _ = child.kill();
        let _ = child.wait();
        let log = stderr.text(true);
        let detail = if log.is_empty() {
            String::new()
        } else {
            format!(": {log}")
        };
        return Err(io::Error::new(
            error.kind(),
            format!("restore {}: {error}{detail}", state.display()),
        ));
    }
    Ok(QemuMachine {
        child,
        stderr,
        network: None,
    })
}

/// The restoring QEMU waits in `-incoming defer`; load the state over QMP, then resume.
fn restore(child: &mut Child, qmp: &Path, state: &Path, timeout: Duration) -> io::Result<()> {
    let deadline = Instant::now() + timeout;
    let mut qmp = Qmp::connect(child, qmp, deadline)?;
    qmp.call(
        "migrate-set-capabilities",
        json!({"capabilities": [
            {"capability": "mapped-ram", "state": true},
            {"capability": "multifd", "state": true},
        ]}),
    )?;
    qmp.call(
        "migrate-set-parameters",
        json!({"multifd-channels": 4, "direct-io": true}),
    )?;
    qmp.call(
        "migrate-incoming",
        json!({"uri": format!("file:{}", state.display())}),
    )?;
    loop {
        let status = qmp.call("query-status", json!({}))?;
        match status["status"].as_str() {
            Some("paused") => break,
            Some("inmigrate") => {
                let migrate = qmp.call("query-migrate", json!({}))?;
                if migrate["status"] == "failed" {
                    let reason = migrate["error-desc"]
                        .as_str()
                        .unwrap_or("no reason reported");
                    return Err(io::Error::other(format!(
                        "incoming migration failed: {reason}"
                    )));
                }
            }
            other => return Err(io::Error::other(format!("unexpected VM status {other:?}"))),
        }
        if let Some(exit) = child.try_wait()? {
            return Err(io::Error::other(format!(
                "QEMU exited during restore: {exit}"
            )));
        }
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "the state did not finish loading in time",
            ));
        }
        thread::sleep(Duration::from_millis(10));
    }
    qmp.call("cont", json!({}))?;
    Ok(())
}

struct Qmp {
    reader: BufReader<UnixStream>,
    writer: UnixStream,
    deadline: Instant,
}

impl Qmp {
    fn connect(child: &mut Child, path: &Path, deadline: Instant) -> io::Result<Self> {
        let stream = loop {
            match UnixStream::connect(path) {
                Ok(stream) => break stream,
                Err(error) => {
                    if let Some(exit) = child.try_wait()? {
                        return Err(io::Error::other(format!(
                            "QEMU exited before QMP was ready: {exit}"
                        )));
                    }
                    if Instant::now() >= deadline {
                        return Err(io::Error::new(
                            error.kind(),
                            format!("QMP socket {}: {error}", path.display()),
                        ));
                    }
                    thread::sleep(Duration::from_millis(5));
                }
            }
        };
        let mut qmp = Self {
            reader: BufReader::new(stream.try_clone()?),
            writer: stream,
            deadline,
        };
        qmp.read_message()?; // greeting
        qmp.call("qmp_capabilities", json!({}))?;
        Ok(qmp)
    }

    fn read_message(&mut self) -> io::Result<Value> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        self.reader
            .get_ref()
            .set_read_timeout(Some(left.max(Duration::from_millis(1))))?;
        let mut line = String::new();
        if self.reader.read_line(&mut line)? == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "QMP closed the connection",
            ));
        }
        serde_json::from_str(&line)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
    }

    fn call(&mut self, command: &str, arguments: Value) -> io::Result<Value> {
        let request = json!({"execute": command, "arguments": arguments});
        writeln!(self.writer, "{request}")?;
        loop {
            let message = self.read_message()?;
            if message.get("event").is_some() {
                continue;
            }
            if let Some(error) = message.get("error") {
                return Err(io::Error::other(format!(
                    "QMP {command}: {}",
                    error["desc"].as_str().unwrap_or("error")
                )));
            }
            return Ok(message["return"].clone());
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/macos.rs"]
mod tests;
