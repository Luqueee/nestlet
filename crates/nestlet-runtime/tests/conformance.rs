#[path = "conformance/common.rs"]
mod common;
#[path = "conformance/guest.rs"]
mod guest;
#[path = "conformance/harness.rs"]
mod harness;
#[path = "conformance/images.rs"]
mod images;
#[path = "conformance/lifecycle.rs"]
mod lifecycle;
#[path = "conformance/macos.rs"]
mod macos;
#[path = "conformance/network.rs"]
mod network;
#[path = "conformance/qemu_specific.rs"]
mod qemu_specific;
#[path = "conformance/registry.rs"]
mod registry;
#[path = "conformance/scripted.rs"]
mod scripted;
/// The unit tests use the rest of it.
#[allow(dead_code, unused_imports)]
#[path = "unit/test_support.rs"]
mod test_support;

use harness::{Capability, Case, Harness, Tier, run_cases};
use nestlet_runtime::Platform;
use std::sync::Arc;

#[test]
fn lifecycle_conformance() {
    let scripted = Arc::new(scripted::ScriptedBackend::ready());
    let harness = Harness::scripted(scripted, Platform::LINUX_AARCH64);
    run_cases(&harness, &lifecycle::scripted_cases());
}

#[test]
#[ignore = "requires a real backend and the readiness fixture"]
fn guest_ready_and_owned_cleanup() {
    run_cases(
        &Harness::selected(),
        &[Case {
            name: "guest_ready_and_owned_cleanup",
            tier: Tier::Lifecycle,
            requires: &[Capability::LinuxGuest],
            run: guest::guest_ready_and_owned_cleanup,
        }],
    );
}

#[test]
#[ignore = "requires a real backend and a verified pre-v3 control fixture"]
fn legacy_guest_control_rejected() {
    use nestlet_runtime::{LogMode, ProcessRequest, Workspace};
    use std::{io, time::Duration};

    let harness = Harness::selected();
    if harness.is_macos() {
        println!("skipped: missing LinuxGuest");
        return;
    }
    let fixture = harness.control_fixture();
    let mut workspace = Workspace::start(harness.workspace(&fixture))
        .expect("legacy guest must still report transport readiness");
    let directory = workspace.directory().to_owned();
    let error = workspace
        .enable_control(Duration::from_secs(5))
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert!(error.to_string().contains("nestlet.control.v3"), "{error}");
    let result = workspace.spawn(
        ProcessRequest {
            argv: vec!["/process".into(), "context".into()],
            cwd: "/".into(),
            env: vec![],
            use_proxy: false,
        },
        LogMode::Ignore,
        Duration::from_secs(2),
    );
    assert!(matches!(result, Err(error) if error.to_string() == "guest control unavailable"));
    workspace.stop().unwrap();
    assert!(!workspace.is_running().unwrap());
    assert!(!directory.exists());
}

macro_rules! guest_cases {
    ($($name:ident => $module:ident $tier:ident [$($capability:ident),*]),+ $(,)?) => {
        const GUEST_CASES: &[Case] = &[$(Case {
            name: stringify!($name), tier: Tier::$tier, requires: &[$(Capability::$capability),*],
            run: $module::$name,
        }),+];

        $(#[test]
        #[ignore = "requires a real backend and guest fixture; see the runtime guide"]
        fn $name() {
            let case = GUEST_CASES.iter().find(|case| case.name == stringify!($name)).unwrap();
            run_cases(&Harness::selected(), std::slice::from_ref(case));
        })+
    };
}

guest_cases! {
    guest_control => guest Guest [GuestControl, LinuxGuest],
    guest_process_execution => guest Guest [GuestControl, LinuxGuest],
    workspace_exec => guest Guest [GuestControl, WorkspaceDisk],
    workspace_disk => guest Guest [GuestControl, WorkspaceDisk],
    workspace_network_offline => network Network [GuestControl, WorkspaceDisk, UserNetwork, HostForwards, HostLoopback],
    workspace_default_dns => network Network [GuestControl, WorkspaceDisk, UserNetwork, HostLoopback],
    local_dns_http_https_and_proxy => network Network [GuestControl, UserNetwork, HostLoopback],
    default_dns_forwarder => network Network [GuestControl, UserNetwork, HostLoopback],
    forwarding_collision_and_isolation => network Network [GuestControl, UserNetwork, HostForwards],
    guest_oci_preparation => images Images [GuestControl, WorkspaceDisk, LinuxOci, UserNetwork, HostForwards, HostLoopback],
    consumer_api => images Images [GuestControl, WorkspaceDisk, LinuxOci],
    macos_guest_ready_and_owned_cleanup => macos Lifecycle [MacOsGuest],
    macos_guest_control_and_processes => macos Guest [GuestControl, MacOsGuest],
    macos_concurrent_instances_and_limit => macos Guest [GuestControl, MacOsGuest],
}

#[test]
#[ignore = "requires a real backend, the network/OCI fixtures, and isolated namespaces"]
fn guest_conformance() {
    run_cases(&Harness::selected(), GUEST_CASES);
}
