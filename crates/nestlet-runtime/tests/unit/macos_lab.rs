//! Restores a real macOS state with the Darwin agent running and drives it through the same
//! host code paths production uses (serial link bridge, readiness framing, `GuestControl`).
//! Ignored by default: needs QEMU, `kvm.ignore_msrs=Y`, about 8 GB of free memory and a lab.
//!
//! `NESTLET_MACOS_LAB=/data/projects/macos-lab cargo test -p nestlet-runtime --lib macos_lab -- --ignored --nocapture`
//! The lab holds `snap/b4/{golden.qcow2,golden.VARS.fd,state.mapped}`: a guest with
//! `nestlet-agent` running as root on the serial port.

use crate::control::GuestControl;
use crate::serial_link;
use nestlet_protocol::{READY, link, v3};
use nestlet_vmm::qemu::QemuBackend;
use nestlet_vmm::{
    Backend, Boot, DiskAttach, DiskFormat, DiskRole, MachineResources, MachineSpec, Platform,
    RestoreBoot, UefiBoot,
};
use std::fs;
use std::io::Read;
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const CPU: &str = "Skylake-Client,-hle,-rtm,kvm=on,vendor=GenuineIntel,vmware-cpuid-freq=on,+ssse3,+sse4.2,+popcnt,+avx,+aes,+xsave,+xsaveopt,check";

#[test]
#[ignore = "needs a macOS lab, QEMU and 8 GB of free memory"]
fn a_restored_macos_guest_negotiates_runs_a_command_and_sets_its_clock() {
    let lab = PathBuf::from(std::env::var("NESTLET_MACOS_LAB").expect("NESTLET_MACOS_LAB"));
    let script = fs::read_to_string(lab.join("boot2.sh")).unwrap();
    let osk = script
        .split("osk=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (root, vars, socket) = (
        dir.path().join("root.qcow2"),
        dir.path().join("VARS.fd"),
        dir.path().join("control"),
    );
    fs::copy(lab.join("snap/b4/golden.qcow2"), &root).unwrap();
    fs::copy(lab.join("snap/b4/golden.VARS.fd"), &vars).unwrap();
    let (code, loader, state) = (
        lab.join("OSX-KVM/OVMF_CODE_4M.fd"),
        lab.join("oc.raw"),
        lab.join("snap/b4/state.mapped"),
    );
    let backend = QemuBackend::new("qemu-system-x86_64".into(), "qemu-img".into()).with_macos();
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
                firmware_vars: &vars,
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
    let mut machine = backend
        .launch(&spec, &socket)
        .unwrap_or_else(|error| panic!("launch: {error}"));
    let launched = started.elapsed();
    let device = loop {
        match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(_) if started.elapsed() < Duration::from_secs(10) => {
                std::thread::sleep(Duration::from_millis(5))
            }
            Err(error) => panic!("QEMU never connected: {error}"),
        }
    };
    device.set_nonblocking(false).unwrap();

    // Real defaults: the guest was saved mid-session, so the host must open a new one.
    let mut stream = serial_link::bridge(device, link::Config::default()).unwrap();
    stream.set_nonblocking(false).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    let mut ready = vec![0; READY.len()];
    stream.read_exact(&mut ready).unwrap();
    assert_eq!(ready, READY);
    let ready_at = started.elapsed();

    let mut control = GuestControl::spawn(stream, Platform::MACOS_X86_64, None).unwrap();
    control.wait_ready(Duration::from_secs(20)).unwrap();
    let negotiated = started.elapsed();
    let session = control.connection.clone().unwrap();
    assert!(session.supports(v3::Capability::SetClock));
    assert!(!session.supports(v3::Capability::WorkspaceRoot));

    let run = |argv: &[&str]| -> String {
        session.runtime.block_on(async {
            let mut client = v3::control_client::ControlClient::new(session.channel.clone());
            let mut events = client
                .start(v3::StartRequest {
                    root: v3::ProcessRoot::Guest as i32,
                    argv: argv.iter().map(|a| a.to_string()).collect(),
                    cwd: Some("/".into()),
                    ..Default::default()
                })
                .await
                .unwrap()
                .into_inner();
            let (mut out, mut exit) = (Vec::new(), None);
            while let Some(event) = events.message().await.unwrap() {
                match event.event {
                    Some(v3::process_event::Event::Stdout(bytes)) => out.extend(bytes),
                    Some(v3::process_event::Event::Exited(exited)) => exit = Some(exited.outcome),
                    _ => {}
                }
            }
            assert_eq!(exit, Some(Some(v3::exited::Outcome::Code(0))), "{argv:?}");
            String::from_utf8(out).unwrap()
        })
    };
    let whoami = run(&["/usr/bin/id", "-un"]);
    let before: i64 = run(&["/bin/date", "+%s"]).trim().parse().unwrap();

    let host_now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    session.runtime.block_on(async {
        let mut client = v3::control_client::ControlClient::new(session.channel.clone());
        client
            .set_clock(v3::SetClockRequest {
                unix_seconds: host_now.as_secs() as i64,
                nanos: 0,
            })
            .await
            .unwrap();
    });
    let after: i64 = run(&["/bin/date", "+%s"]).trim().parse().unwrap();
    let host_after = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    println!(
        "launch returned {launched:?}; READY {ready_at:?}; negotiated {negotiated:?}; user {}; guest clock {}s behind before, {}s off after SetClock",
        whoami.trim(),
        host_after - before,
        (host_after - after).abs()
    );
    assert!(
        (host_after - after).abs() <= 3,
        "clock still off by {}",
        host_after - after
    );

    drop(control);
    machine.terminate().unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while machine.exited().unwrap().is_none() {
        assert!(Instant::now() < deadline, "QEMU did not exit");
        std::thread::sleep(Duration::from_millis(20));
    }
}
