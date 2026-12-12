//! Restores real macOS memory states through the backend. Ignored by default: needs QEMU,
//! `kvm.ignore_msrs=Y`, about 8 GB of free memory and a lab directory with saved states.
//!
//! `NESTLET_MACOS_LAB=/path/to/macos-lab cargo test -p nestlet-vmm --test macos_lab -- --ignored --nocapture`
//!
//! The lab holds `OSX-KVM/OVMF_CODE_4M.fd`, `oc.raw`, `boot2.sh` (for the SMC key) and
//! `snap/b1/{base-overlay.qcow2,VARS.fd,state.mapped}` and `snap/b2/{idle.qcow2,idle.VARS.fd,
//! state-idle.mapped}` (the latter with a minimal agent answering framed pings on the serial port).

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use nestlet_vmm::qemu::QemuBackend;
use nestlet_vmm::{
    Backend, Boot, DiskAttach, DiskFormat, DiskRole, Machine, MachineResources, MachineSpec,
    Platform, RestoreBoot, UefiBoot,
};

const CPU: &str = "Skylake-Client,-hle,-rtm,kvm=on,vendor=GenuineIntel,vmware-cpuid-freq=on,+ssse3,+sse4.2,+popcnt,+avx,+aes,+xsave,+xsaveopt,check";

struct Restored {
    dir: PathBuf,
    machine: Box<dyn Machine>,
    control: UnixStream,
    started: Instant,
    launched: Duration,
}

impl Restored {
    fn stop(mut self) {
        self.machine.terminate().unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while self.machine.exited().unwrap().is_none() {
            assert!(Instant::now() < deadline, "QEMU did not exit");
            std::thread::sleep(Duration::from_millis(20));
        }
        fs::remove_dir_all(self.dir).unwrap();
    }
}

fn restore(lab: &Path, overlay: &str, vars: &str, state: &str) -> Restored {
    let boot_script = fs::read_to_string(lab.join("boot2.sh")).unwrap();
    let osk = boot_script
        .split("osk=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    let dir = std::env::temp_dir().join(format!("nestlet-macos-lab-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let (root, firmware_vars, socket) = (
        dir.join("root.qcow2"),
        dir.join("VARS.fd"),
        dir.join("control"),
    );
    fs::copy(lab.join(overlay), &root).unwrap();
    fs::copy(lab.join(vars), &firmware_vars).unwrap();
    let backend = QemuBackend::new("qemu-system-x86_64".into(), "qemu-img".into()).with_macos();
    let (code, loader, state) = (
        lab.join("OSX-KVM/OVMF_CODE_4M.fd"),
        lab.join("oc.raw"),
        lab.join(state),
    );
    let disks = [DiskAttach {
        path: &root,
        role: DiskRole::Root,
        format: DiskFormat::Qcow2,
        read_only: false,
    }];
    let spec = MachineSpec {
        platform: Platform::MACOS_X86_64,
        resources: MachineResources {
            cpus: 4,
            memory_mib: 6144,
        },
        boot: Boot::Restore(RestoreBoot {
            uefi: UefiBoot {
                machine: "q35",
                cpu_model: CPU,
                smc_osk: osk,
                firmware_code: &code,
                firmware_vars: &firmware_vars,
                loader_disk: &loader,
            },
            state: &state,
        }),
        disks: &disks,
        network: None,
    };
    let listener = UnixListener::bind(&socket).unwrap();
    listener.set_nonblocking(true).unwrap();
    let started = Instant::now();
    let machine = backend
        .launch(&spec, &socket)
        .unwrap_or_else(|error| panic!("launch: {error}"));
    let launched = started.elapsed();
    let control = loop {
        match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(_) if started.elapsed() < Duration::from_secs(10) => {
                std::thread::sleep(Duration::from_millis(5))
            }
            Err(error) => panic!("QEMU never connected to the control socket: {error}"),
        }
    };
    control.set_nonblocking(false).unwrap();
    Restored {
        dir,
        machine,
        control,
        started,
        launched,
    }
}

fn lab() -> PathBuf {
    PathBuf::from(std::env::var("NESTLET_MACOS_LAB").expect("NESTLET_MACOS_LAB"))
}

fn query_status(socket: &Path) -> String {
    let stream = UnixStream::connect(socket).unwrap();
    let mut writer = stream.try_clone().unwrap();
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    writeln!(writer, r#"{{"execute":"qmp_capabilities"}}"#).unwrap();
    reader.read_line(&mut line).unwrap();
    writeln!(writer, r#"{{"execute":"query-status"}}"#).unwrap();
    line.clear();
    reader.read_line(&mut line).unwrap();
    line
}

#[test]
#[ignore = "needs a macOS lab, QEMU and 8 GB of free memory"]
fn restores_the_lab_state_and_connects_the_serial_control_port() {
    let mut restored = restore(
        &lab(),
        "snap/b1/base-overlay.qcow2",
        "snap/b1/VARS.fd",
        "snap/b1/state.mapped",
    );
    std::thread::sleep(Duration::from_secs(2));
    assert!(
        restored.machine.exited().unwrap().is_none(),
        "{}",
        restored.machine.diagnostics(true)
    );
    let status = query_status(&restored.dir.join("control").with_extension("qmp"));
    println!("launch returned after {:?}; {status}", restored.launched);
    assert!(status.contains("\"running\""), "{status}");
    restored.stop();
}

/// `K1`, big-endian length and sequence, payload, big-endian byte sum.
fn frame(seq: u32, payload: &[u8]) -> Vec<u8> {
    let mut bytes = b"K1".to_vec();
    bytes.extend((payload.len() as u32).to_be_bytes());
    bytes.extend(seq.to_be_bytes());
    bytes.extend(payload);
    bytes.extend(
        payload
            .iter()
            .map(|&b| u32::from(b))
            .sum::<u32>()
            .to_be_bytes(),
    );
    bytes
}

#[test]
#[ignore = "needs a macOS lab, QEMU and 8 GB of free memory"]
fn a_restored_guest_agent_answers_a_framed_ping_on_the_control_port() {
    let restored = restore(
        &lab(),
        "snap/b2/idle.qcow2",
        "snap/b2/idle.VARS.fd",
        "snap/b2/state-idle.mapped",
    );
    let mut control = &restored.control;
    control
        .set_read_timeout(Some(Duration::from_millis(200)))
        .unwrap();
    let mut reply: Vec<u8> = Vec::new();
    let mut buffer = [0u8; 256];
    // Replies the guest buffered before the save carry low sequence numbers; only an answer to
    // a sequence number first sent after the restore proves the agent is alive now.
    const FIRST: u32 = 1_000_000;
    let mut seq = FIRST;
    let answered = loop {
        assert!(
            restored.started.elapsed() < Duration::from_secs(20),
            "no ACK; got {reply:?}"
        );
        seq += 1;
        control.write_all(&frame(seq, b"ping")).unwrap();
        // The reply arrives a few bytes per read; keep pinging with fresh sequence numbers.
        if let Ok(count @ 1..) = control.read(&mut buffer) {
            reply.extend(&buffer[..count]);
        }
        if let Some(start) = reply.windows(2).position(|w| w == b"K1")
            && reply.len() >= start + 10
        {
            let length =
                u32::from_be_bytes(reply[start + 2..start + 6].try_into().unwrap()) as usize;
            let answered = u32::from_be_bytes(reply[start + 6..start + 10].try_into().unwrap());
            if reply.len() >= start + 14 + length {
                let body = &reply[start + 10..start + 10 + length];
                let sum = u32::from_be_bytes(
                    reply[start + 10 + length..start + 14 + length]
                        .try_into()
                        .unwrap(),
                );
                assert_eq!(
                    sum,
                    body.iter().map(|&b| u32::from(b)).sum::<u32>(),
                    "bad checksum"
                );
                println!(
                    "reply: {length} payload bytes, answers seq {answered}, raw={:02x?}",
                    &reply[start..start + 14 + length]
                );
                if answered > FIRST && answered <= seq {
                    break restored.started.elapsed();
                }
                reply.drain(..start + 14 + length);
            }
        }
    };
    println!(
        "launch returned after {:?}; first framed reply after {answered:?} (ping {seq})",
        restored.launched
    );
    restored.stop();
}
