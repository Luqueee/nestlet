//! Real TAP provisioning inside a throwaway user and network namespace. Skipped where
//! `unshare -Urn` is unavailable.
#![cfg(target_os = "linux")]

use std::process::Command;

use nestlet_vmm::tap;

const INSIDE: &str = "NESTLET_TAP_TEST_INSIDE";

fn ip(args: &[&str]) -> String {
    let out = Command::new("ip").args(args).output().expect("run ip");
    assert!(out.status.success(), "ip {args:?}: {out:?}");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

// /sys still shows the parent namespace, so ask the kernel through `ip`.
fn exists(name: &str) -> bool {
    Command::new("ip")
        .args(["link", "show", "dev", name])
        .output()
        .unwrap()
        .status
        .success()
}

#[test]
fn taps_attach_to_the_bridge_and_vanish_with_their_descriptors() {
    if std::env::var_os(INSIDE).is_some() {
        inside();
        return;
    }
    let usable = Command::new("unshare")
        .args(["-Urn", "ip", "link", "add", "probe0", "type", "bridge"])
        .output()
        .is_ok_and(|out| out.status.success());
    if !usable {
        eprintln!("skipped: `unshare -Urn` with bridge creation is unavailable");
        return;
    }
    let exe = std::env::current_exe().unwrap();
    let out = Command::new("unshare")
        .args(["-Urn"])
        .arg(exe)
        .args([
            "--exact",
            "taps_attach_to_the_bridge_and_vanish_with_their_descriptors",
            "--nocapture",
        ])
        .env(INSIDE, "1")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

fn inside() {
    ip(&["link", "add", "brt0", "type", "bridge"]);
    ip(&["link", "set", "brt0", "up"]);

    let first = tap::create("brt0").unwrap();
    let second = tap::create("brt0").unwrap();
    assert_ne!(first.name(), second.name());
    for tap in [&first, &second] {
        assert!(tap.name().len() <= 15 && tap.name().starts_with("nst"));
        let line = ip(&["-o", "link", "show", "dev", tap.name()]);
        assert!(
            line.contains("master brt0"),
            "enslaved to the bridge: {line}"
        );
        let flags = line.split(['<', '>']).nth(1).unwrap();
        assert!(flags.split(',').any(|flag| flag == "UP"), "up: {line}");
    }
    // The host leaves addresses and the bridge alone.
    let listing = ip(&["-o", "addr", "show", "brt0"]);
    assert!(!listing.contains("inet "), "{listing}");

    let (a, b) = (first.name().to_owned(), second.name().to_owned());
    drop(first);
    assert!(
        !exists(&a) && exists(&b),
        "only the closed device goes away"
    );
    drop(second);
    assert!(!exists(&b));

    // A bridge that does not exist leaves no device behind and names its cause.
    let error = tap::create("nobr0").unwrap_err().to_string();
    assert!(error.starts_with("cannot attach the network: "), "{error}");
    let leftover = ip(&["-o", "link", "show"]);
    assert!(!leftover.contains(": nst"), "{leftover}");
}
