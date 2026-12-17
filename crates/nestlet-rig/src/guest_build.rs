//! Builds the guest binaries (agent and `nestlet-oci-prepare`) for musl. Only checks that they are static
//! ELF; proving they run on a baseline CPU (TCG `qemu64`) is the caller's job before publishing.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const TARGET: &str = "x86_64-unknown-linux-musl";

/// The outputs of `build` and the checked-in recipe that turns the workload into an OCI fixture.
pub(crate) struct GuestBinaries {
    pub agent: PathBuf,
    pub oci_prepare: PathBuf,
    /// Static baseline x86-64 musl ELF built from the fixture's `workload.c`.
    pub workload: PathBuf,
    /// `crates/nestlet-runtime/tests/fixtures/oci/build.sh`; run with `NESTLET_OCI_WORKLOAD`.
    pub fixture_script: PathBuf,
}

const FIXTURE_DIR: &str = "crates/nestlet-runtime/tests/fixtures/oci";

/// Builds both guest binaries from `repo` into `target_dir` (shared by runs: cargo serializes
/// builds on it) and returns private copies in `private`, which no other run's build can replace. Honors the caller's `CARGO`, `CC_*` and
/// `CARGO_TARGET_*_LINKER` environment; nothing is downloaded (`--offline --locked`).
///
/// The tool is chosen by prerequisites, never by retrying after a failure: plain `cargo build` when a musl
/// linker is configured (`CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER`, `CC_x86_64_unknown_linux_musl`
/// or `musl-gcc` on PATH), otherwise `cargo zigbuild` when it and `zig` are installed.
pub(crate) fn build(
    repo: &Path,
    target_dir: &Path,
    private: &Path,
) -> Result<GuestBinaries, String> {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let sub = if has_musl_linker() {
        "build"
    } else if succeeds(Command::new(&cargo).args(["zigbuild", "--help"]))
        && succeeds(Command::new("zig").arg("version"))
    {
        "zigbuild"
    } else {
        return Err(format!(
            "no musl toolchain for {TARGET}: set CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER or \
             CC_x86_64_unknown_linux_musl, install musl-gcc, or install zig and cargo-zigbuild (nothing is downloaded)"
        ));
    };
    let status = Command::new(&cargo)
        .current_dir(repo)
        .args([
            sub,
            "--locked",
            "--offline",
            "--release",
            "--target",
            TARGET,
        ])
        .arg("--target-dir")
        .arg(target_dir)
        .args(["-p", "nestlet-agent", "--bin", "nestlet-agent"])
        .args(["-p", "nestlet-images", "--bin", "nestlet-oci-prepare"])
        .status()
        .map_err(|e| format!("cannot run {}: {e}", Path::new(&cargo).display()))?;
    if !status.success() {
        return Err(format!(
            "`cargo {sub}` failed ({status}) in {}; also check that the {TARGET} std is installed \
             (`rustup target add {TARGET}`) and that crates are available offline",
            repo.display()
        ));
    }
    let out = target_dir.join(TARGET).join("release");
    let binaries = GuestBinaries {
        agent: out.join("nestlet-agent"),
        oci_prepare: out.join("nestlet-oci-prepare"),
        workload: build_workload(repo, target_dir)?,
        fixture_script: repo.join(FIXTURE_DIR).join("build.sh"),
    };
    if !binaries.fixture_script.is_file() {
        return Err(format!(
            "the OCI fixture recipe {} is missing",
            binaries.fixture_script.display()
        ));
    }
    std::fs::create_dir_all(private).map_err(|e| format!("{}: {e}", private.display()))?;
    let mut copies = Vec::new();
    for path in [&binaries.agent, &binaries.oci_prepare, &binaries.workload] {
        let copy = private.join(path.file_name().unwrap_or_default());
        std::fs::copy(path, &copy).map_err(|e| format!("copying {}: {e}", path.display()))?;
        verify(&copy)?;
        copies.push(copy);
    }
    let [agent, oci_prepare, workload]: [PathBuf; 3] = copies.try_into().expect("three binaries");
    Ok(GuestBinaries {
        agent,
        oci_prepare,
        workload,
        fixture_script: binaries.fixture_script,
    })
}

/// Compiles the fixture workload for baseline x86-64 musl: `zig cc` when zig is installed, else the
/// musl compiler the caller names (`CC_x86_64_unknown_linux_musl`) or `musl-gcc`. Nothing is downloaded.
fn build_workload(repo: &Path, target_dir: &Path) -> Result<PathBuf, String> {
    let source = repo.join(FIXTURE_DIR).join("workload.c");
    let dir = target_dir.join("guest-workload");
    std::fs::create_dir_all(&dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
    let output = dir.join("workload");
    // Compiled under a name of this process and renamed into place, so a concurrent rig never reads
    // (or links against) a partly written ELF.
    let partial = dir.join(format!(".workload.{}", std::process::id()));
    let mut command = if succeeds(Command::new("zig").arg("version")) {
        let mut c = Command::new("zig");
        c.args(["cc", "-target", "x86_64-linux-musl", "-mcpu=x86_64"]);
        c
    } else if let Some(cc) = std::env::var_os("CC_x86_64_unknown_linux_musl")
        .filter(|v| !v.is_empty())
        .or_else(|| succeeds(Command::new("musl-gcc").arg("--version")).then(|| "musl-gcc".into()))
    {
        let mut c = Command::new(cc);
        c.arg("-march=x86-64");
        c
    } else {
        return Err(
            "no compiler for the conformance workload: install zig, or musl-gcc, or set \
             CC_x86_64_unknown_linux_musl (nothing is downloaded)"
                .into(),
        );
    };
    let status = command
        .args(["-static", "-Os", "-Wall", "-Wextra", "-Werror"])
        .arg("-o")
        .arg(&partial)
        .arg(&source)
        .status()
        .map_err(|e| format!("compiling {}: {e}", source.display()))?;
    if !status.success() {
        let _ = std::fs::remove_file(&partial);
        return Err(format!("compiling {} failed ({status})", source.display()));
    }
    std::fs::rename(&partial, &output).map_err(|e| {
        let _ = std::fs::remove_file(&partial);
        format!("publishing {}: {e}", output.display())
    })?;
    Ok(output)
}

fn succeeds(cmd: &mut Command) -> bool {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn has_musl_linker() -> bool {
    std::env::var_os("CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER").is_some()
        || std::env::var_os("CC_x86_64_unknown_linux_musl").is_some()
        || succeeds(Command::new("musl-gcc").arg("--version"))
}

fn verify(path: &Path) -> Result<(), String> {
    let bytes = std::fs::read(path).map_err(|e| {
        format!(
            "guest binary {} is missing or unreadable after build: {e}",
            path.display()
        )
    })?;
    check_static(&bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(())
}

/// A static musl binary is an x86-64 ELF without an interpreter (`PT_INTERP`).
fn check_static(b: &[u8]) -> Result<(), String> {
    if b.len() < 64 || &b[..4] != b"\x7fELF" || b[4] != 2 || b[5] != 1 {
        return Err("not a little-endian ELF64 executable".into());
    }
    let u16_at = |o: usize| u16::from_le_bytes([b[o], b[o + 1]]) as usize;
    let u64_at = |o: usize| u64::from_le_bytes(b[o..o + 8].try_into().unwrap()) as usize;
    if u16_at(18) != 62 {
        return Err("not an x86-64 binary".into());
    }
    let (phoff, phentsize, phnum) = (u64_at(32), u16_at(54), u16_at(56));
    for i in 0..phnum {
        let o = phoff
            .checked_add(i * phentsize)
            .filter(|o| o + 4 <= b.len());
        let Some(o) = o else {
            return Err("truncated ELF program headers".into());
        };
        if u32::from_le_bytes(b[o..o + 4].try_into().unwrap()) == 3 {
            return Err("dynamically linked (has PT_INTERP); build it for the musl target so it runs in the guest".into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn elf(phdr_types: &[u32]) -> Vec<u8> {
        let mut b = vec![0u8; 64 + 56 * phdr_types.len()];
        b[..4].copy_from_slice(b"\x7fELF");
        b[4] = 2;
        b[5] = 1;
        b[18..20].copy_from_slice(&62u16.to_le_bytes());
        b[32..40].copy_from_slice(&64u64.to_le_bytes());
        b[54..56].copy_from_slice(&56u16.to_le_bytes());
        b[56..58].copy_from_slice(&(phdr_types.len() as u16).to_le_bytes());
        for (i, t) in phdr_types.iter().enumerate() {
            let o = 64 + 56 * i;
            b[o..o + 4].copy_from_slice(&t.to_le_bytes());
        }
        b
    }

    #[test]
    fn static_elf_is_accepted_and_interp_rejected() {
        assert!(check_static(&elf(&[1, 2])).is_ok()); // LOAD + DYNAMIC (static-pie)
        assert!(
            check_static(&elf(&[3, 1]))
                .unwrap_err()
                .contains("PT_INTERP")
        );
    }

    #[test]
    fn non_elf_and_truncated_are_rejected() {
        assert!(check_static(b"#!/bin/sh\n").is_err());
        let mut b = elf(&[1, 1]);
        b.truncate(64 + 56 + 2);
        assert!(check_static(&b).unwrap_err().contains("truncated"));
    }

    #[test]
    fn missing_binary_is_reported() {
        let err = verify(Path::new("/nonexistent/nestlet-agent")).unwrap_err();
        assert!(err.contains("missing or unreadable"));
    }
}
