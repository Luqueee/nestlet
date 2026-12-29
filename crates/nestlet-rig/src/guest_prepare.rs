//! Derives a prepared copy of the lab: the system and build disks get the current agent, and the
//! initramfs gets the current `agent` and `nestlet-oci-prepare` appended. The source lab is never
//! written: the disks are modified on the rig's copy-on-write sandbox, flattened with `qemu-img
//! convert` before the sandbox disappears, and imported into a new private store.
//!
//! The guest layout is the documented one of the fixtures (`tests/fixtures/system-disk`): the agent is
//! `/usr/local/bin/nestlet-agent` and a build disk also has the tools in `BUILD_TOOLS`. The lab needs
//! `NESTLET_SYSTEM_DISK_STORE`, `NESTLET_SYSTEM_DISK_ID`, `NESTLET_BUILD_DISK_ID` (different) and
//! `XDG_DATA_HOME` (an install-shaped directory holding the baseline guest files, see
//! `nestlet_runtime::install`). The prepared result is laid out the same way under `data/` and the
//! generated environment exports its `XDG_DATA_HOME`. The OCI fixture is generated, so a configured
//! `NESTLET_OCI_ARCHIVE` is ignored and never read.

use crate::guest_build::GuestBinaries;
use crate::transport::ssh::quote;
use std::fs;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const STORE_DIR: &str = "store";
const FLAT_DIR: &str = "flat";
const INITRAMFS: &str = nestlet_runtime::install::INITRAMFS;
/// The install-shaped data directory of a result: `data/nestlet/guest/<version>/`.
const DATA_DIR: &str = "data";
const ENV_FILE: &str = "prepared.env";
const STAGE_DIR: &str = ".stage";
const OCI_DIR: &str = ".oci";
const OCI_ARCHIVE: &str = "oci-fixture.tar";
const GUEST_AGENT: &str = "/usr/local/bin/nestlet-agent";
const BUILD_TOOLS: &str = "/usr/local/bin/buildkitd,/usr/local/bin/buildctl,/usr/local/bin/runc,/usr/local/bin/nestlet-build,/usr/local/bin/nestlet-commit";
/// Ids of the derived disks inside the sandbox only; the imported disks keep the lab's ids.
const VALIDATION_DIR: &str = ".validate";
/// Offline scenarios that must pass (not be skipped) on the prepared lab before it is returned: an image
/// machine booted from the new initramfs (`nestlet-oci-prepare` builds its root from the lab's local
/// OCI archive) running a foreground process through the new agent, and a process on the prepared system
/// disk. The build disk is validated by the driver: it boots the sealed disk, reads the agent back and
/// checks `BUILD_TOOLS`; no build scenario runs because they all pull from a registry.
const VALIDATION: [&str; 3] = [
    "processes.boot-runs-no-workload",
    "processes.explicit-values",
    "processes.exit-status-and-identity",
];
const SCRATCH_IDS: [&str; 2] = ["rig-prepared-system", "rig-prepared-build"];

/// Where a preparation is built (`staging`, `out_dir`) and where it will be renamed to (`final`).
pub(crate) struct Dirs<'a> {
    pub staging: &'a Path,
    pub final_dir: &'a Path,
}

/// Prepares the lab described by `env_file` into `out_dir` (created if missing; it must not already
/// hold a previous result) and returns the path of the generated environment file. It succeeds only
/// after real conformance scenarios (`conformance` is the `api/conformance` directory, run by
/// `go_binary`) have passed on the prepared lab, see `VALIDATION`.
///
/// The environment file points at `final_dir`, the place `out_dir` will be renamed to, never at
/// `out_dir` itself, so it stays valid after an atomic publication. On any failure everything this call
/// created is removed.
pub(crate) fn prepare(
    env_file: &Path,
    binaries: &GuestBinaries,
    host: &Path,
    go_binary: &Path,
    conformance: &Path,
    dirs: &Dirs,
    timeout_s: u64,
) -> Result<PathBuf, String> {
    let (out_dir, final_dir) = (dirs.staging, dirs.final_dir);
    if !final_dir.is_absolute() || final_dir.to_string_lossy().contains(['\n', '\0']) {
        return Err(format!(
            "final directory {} must be absolute and single-line",
            final_dir.display()
        ));
    }
    let lab = Lab::load(env_file)?;
    fs::create_dir_all(out_dir).map_err(|e| format!("creating {}: {e}", out_dir.display()))?;
    let created = [
        STORE_DIR,
        FLAT_DIR,
        DATA_DIR,
        ENV_FILE,
        VALIDATION_DIR,
        STAGE_DIR,
        OCI_DIR,
        OCI_ARCHIVE,
    ];
    if let Some(name) = created.iter().find(|n| out_dir.join(n).exists()) {
        return Err(format!(
            "{} already holds {name}; refusing to overwrite a previous result",
            out_dir.display()
        ));
    }
    let result = prepare_into(
        &lab,
        binaries,
        host,
        go_binary,
        conformance,
        dirs,
        timeout_s,
    );
    // Intermediate files are never part of a result.
    let _ = fs::remove_dir_all(out_dir.join(FLAT_DIR));
    let _ = fs::remove_dir_all(out_dir.join(VALIDATION_DIR));
    let _ = fs::remove_dir_all(out_dir.join(STAGE_DIR));
    let _ = fs::remove_dir_all(out_dir.join(OCI_DIR));
    if result.is_err() {
        for name in created {
            let path = out_dir.join(name);
            let _ = fs::remove_dir_all(&path).or_else(|_| fs::remove_file(&path));
        }
    }
    result
}

fn prepare_into(
    lab: &Lab,
    binaries: &GuestBinaries,
    host: &Path,
    go_binary: &Path,
    conformance: &Path,
    dirs: &Dirs,
    timeout_s: u64,
) -> Result<PathBuf, String> {
    let (out_dir, final_dir) = (dirs.staging, dirs.final_dir);
    let (system_id, build_id) = (
        lab.required("NESTLET_SYSTEM_DISK_ID")?,
        lab.required("NESTLET_BUILD_DISK_ID")?,
    );
    if system_id == build_id {
        return Err(
            "NESTLET_SYSTEM_DISK_ID and NESTLET_BUILD_DISK_ID must name different disks".into(),
        );
    }
    let source_store = PathBuf::from(lab.required("NESTLET_SYSTEM_DISK_STORE")?);
    let baseline = nestlet_runtime::install::guest_dir(Path::new(lab.required("XDG_DATA_HOME")?));
    // Read before anything runs: a lab without roles is a configuration error, not a default.
    let roles = [
        read_role(&source_store, system_id)?,
        read_role(&source_store, build_id)?,
    ];

    private_dir(&out_dir.join(FLAT_DIR))?;
    let flat = out_dir.join(FLAT_DIR);
    run_in_sandbox(lab, binaries, host, go_binary, &flat, timeout_s)?;

    let store = nestlet_runtime::SystemDiskStore::open(&out_dir.join(STORE_DIR))
        .map_err(|e| format!("opening the prepared store: {e}"))?;
    for (id, role, kind) in [
        (system_id, &roles[0], "system"),
        (build_id, &roles[1], "build"),
    ] {
        store
            .import_base(id, role, &flat.join(format!("{kind}.qcow2")))
            .map_err(|e| format!("importing the prepared {kind} disk {id}: {e}"))?;
    }
    // The store holds its own copies now; the flattened ones would only double the size.
    fs::remove_dir_all(&flat).map_err(|e| format!("removing {}: {e}", flat.display()))?;

    install_guest(&baseline, binaries, out_dir)?;

    build_oci_fixture(lab, binaries, out_dir)?;

    validate(lab, host, go_binary, conformance, out_dir, timeout_s)?;

    let text = render_env(lab, final_dir);
    if text.contains(out_dir.to_string_lossy().as_ref()) {
        return Err(format!(
            "the generated environment would point into the staging directory {}",
            out_dir.display()
        ));
    }
    let path = out_dir.join(ENV_FILE);
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .map_err(|e| format!("creating {}: {e}", path.display()))?;
    file.write_all(text.as_bytes())
        .and_then(|()| file.sync_all())
        .map_err(|e| format!("writing {}: {e}", path.display()))?;
    Ok(path)
}

/// Lays the guest out as an install under `out_dir/data`: the baseline's kernel, firmware, boot image
/// and blank disk, and its initramfs with the current binaries appended.
fn install_guest(baseline: &Path, binaries: &GuestBinaries, out_dir: &Path) -> Result<(), String> {
    use nestlet_runtime::install;
    let guest = install::guest_dir(&out_dir.join(DATA_DIR));
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&guest)
            .map_err(|e| format!("creating {}: {e}", guest.display()))?;
    }
    for name in [
        install::KERNEL,
        install::BOOT_IMAGE,
        install::BLANK_DISK,
        install::DIRECT_FIRMWARE,
    ] {
        fs::copy(baseline.join(name), guest.join(name))
            .map_err(|e| format!("copying {}: {e}", baseline.join(name).display()))?;
    }
    append_initramfs(&baseline.join(INITRAMFS), binaries, &guest)
}

/// The prepared lab: the same variables with the store, guest install and OCI fixture moved to `final_dir`.
/// The configured `NESTLET_OCI_ARCHIVE` is replaced by the generated one (added when it was not set).
fn render_env(lab: &Lab, final_dir: &Path) -> String {
    let mut text = String::new();
    if let Some(path) = &lab.path {
        text.push_str(&format!("export PATH={}\n", quote(path)));
    }
    let mut vars: Vec<(&str, String)> = lab
        .vars
        .iter()
        .filter(|(name, _)| name != "NESTLET_OCI_ARCHIVE")
        .map(|(name, value)| (name.as_str(), value.clone()))
        .collect();
    vars.push((
        "NESTLET_OCI_ARCHIVE",
        final_dir.join(OCI_ARCHIVE).to_string_lossy().into_owned(),
    ));
    vars.sort();
    for (name, value) in vars {
        let value = match name {
            "NESTLET_SYSTEM_DISK_STORE" => final_dir.join(STORE_DIR).to_string_lossy().into_owned(),
            "XDG_DATA_HOME" => final_dir.join(DATA_DIR).to_string_lossy().into_owned(),
            _ => value,
        };
        text.push_str(&format!("export {name}={}\n", quote(&value)));
    }
    text
}

/// What the environment file exports, in a clean environment: `NESTLET_*`, `XDG_DATA_HOME` and `PATH`.
struct Lab {
    vars: Vec<(String, String)>,
    path: Option<String>,
}

impl Lab {
    fn load(env_file: &Path) -> Result<Self, String> {
        let output = Command::new("env")
            .args(["-i", "sh", "-c", r#". "$1" >/dev/null && env -0"#, "sh"])
            .arg(env_file)
            .output()
            .map_err(|e| format!("running sh: {e}"))?;
        if !output.status.success() {
            return Err(format!(
                "cannot read {}: {}",
                env_file.display(),
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        Ok(Self::parse(&output.stdout))
    }

    fn parse(env0: &[u8]) -> Self {
        let mut lab = Lab {
            vars: Vec::new(),
            path: None,
        };
        for item in String::from_utf8_lossy(env0).split('\0') {
            match item.split_once('=') {
                Some(("PATH", value)) => lab.path = Some(value.to_owned()),
                Some((name, value)) if name.starts_with("NESTLET_") || name == "XDG_DATA_HOME" => {
                    lab.vars.push((name.to_owned(), value.to_owned()))
                }
                _ => {}
            }
        }
        lab.vars.sort();
        lab
    }

    fn get(&self, name: &str) -> Option<&str> {
        self.vars
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    fn required(&self, name: &str) -> Result<&str, String> {
        self.get(name)
            .filter(|v| !v.is_empty())
            .ok_or_else(|| format!("the lab environment does not set {name}"))
    }
}

fn read_role(store: &Path, id: &str) -> Result<String, String> {
    let path = store.join("disks").join(format!("{id}.json"));
    let manifest: serde_json::Value = serde_json::from_slice(
        &fs::read(&path).map_err(|e| format!("reading {}: {e}", path.display()))?,
    )
    .map_err(|e| format!("{}: {e}", path.display()))?;
    manifest["role"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| format!("{} has no role", path.display()))
}

fn private_dir(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new()
        .mode(0o700)
        .create(path)
        .map_err(|e| format!("creating {}: {e}", path.display()))
}

/// Runs the Go driver for both disks inside `nestlet-rig sandbox`, flattening each sealed disk into
/// `flat` while the overlay that holds it still exists.
fn run_in_sandbox(
    lab: &Lab,
    binaries: &GuestBinaries,
    host: &Path,
    go_binary: &Path,
    flat: &Path,
    timeout_s: u64,
) -> Result<(), String> {
    // $1.. are fixed by position; disk ids and the store come from the lab variables.
    const SCRIPT: &str = r#"set -eu
go=$1 agent=$2 flat=$3 gagent=$4 stools=$5 btools=$6 sysid=$7 buildid=$8 tsys=$9
shift 9
tbuild=$1
prep() {
  "$go" --prepare-guest --role "$1" --source-disk "$2" --target-disk "$3" --agent "$agent" --guest-agent "$gagent" --tools "$4" >/dev/null
  qemu-img convert -O qcow2 "$NESTLET_SYSTEM_DISK_STORE/disks/$3.qcow2" "$flat/$1.qcow2"
}
prep system "$sysid" "$tsys" "$stools"
prep build "$buildid" "$tbuild" "$btools"
"#;
    let mut command = sandboxed(lab, host, &[], timeout_s);
    command
        .args(["sh", "-c", SCRIPT, "sh"])
        .arg(go_binary)
        .arg(&binaries.agent)
        .arg(flat)
        .args([GUEST_AGENT, "", BUILD_TOOLS])
        .args([
            lab.required("NESTLET_SYSTEM_DISK_ID")?,
            lab.required("NESTLET_BUILD_DISK_ID")?,
        ])
        .args(SCRATCH_IDS);
    run_captured(&mut command, "preparing the disks")
}

/// `nestlet-rig sandbox -- ` with a clean environment: the lab's variables (with `overrides`), its
/// PATH (or this process's) and TMPDIR. The caller appends the command.
fn sandboxed(lab: &Lab, host: &Path, overrides: &[(&str, &Path)], timeout_s: u64) -> Command {
    let mut command = Command::new("timeout");
    command
        .args(["--signal=TERM", "--kill-after=5s", &format!("{timeout_s}s")])
        .arg(rig_exe())
        .args(["sandbox", "--"])
        .env_clear()
        // The configured OCI archive is never used: callers that need one pass the generated archive.
        .envs(
            lab.vars
                .iter()
                .filter(|(k, _)| k != "NESTLET_OCI_ARCHIVE")
                .map(|(k, v)| (k, v)),
        )
        .env("NESTLET_HOST_BIN", host)
        .stdin(Stdio::null());
    for (name, value) in overrides {
        command.env(name, value);
    }
    if let Some(path) = lab.path.clone().or_else(|| std::env::var("PATH").ok()) {
        command.env("PATH", path);
    }
    if let Some(tmp) = std::env::var_os("TMPDIR") {
        command.env("TMPDIR", tmp);
    }
    command
}

/// The executable that hosts `sandbox`: this one. Unit tests run inside the test harness instead, so
/// they use the `nestlet-rig` binary cargo builds next to it.
fn rig_exe() -> PathBuf {
    let me = std::env::current_exe().expect("current executable");
    if cfg!(test) {
        return me
            .ancestors()
            .map(|dir| dir.join("nestlet-rig"))
            .find(|bin| bin.is_file())
            .expect("the nestlet-rig binary below the target directory");
    }
    me
}

static INTERRUPTED: AtomicBool = AtomicBool::new(false);

extern "C" fn note_interrupt(_: libc::c_int) {
    INTERRUPTED.store(true, Ordering::SeqCst);
}

/// True once SIGINT or SIGTERM arrived while an `Interrupts` guard was alive.
pub(crate) fn interrupted() -> bool {
    INTERRUPTED.load(Ordering::SeqCst)
}

/// While alive, SIGINT and SIGTERM only set a flag (`interrupted`) instead of killing this process, so
/// the preparation can end its own child processes and unwind through its cleanup. The previous
/// handlers are restored on drop.
pub(crate) struct Interrupts {
    previous: [(libc::c_int, libc::sigaction); 2],
}

impl Interrupts {
    pub(crate) fn install() -> Result<Self, String> {
        INTERRUPTED.store(false, Ordering::SeqCst);
        let mut previous = [
            (libc::SIGINT, unsafe { std::mem::zeroed() }),
            (libc::SIGTERM, unsafe { std::mem::zeroed() }),
        ];
        for (signal, old) in previous.iter_mut() {
            let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
            action.sa_sigaction = note_interrupt as extern "C" fn(libc::c_int) as usize;
            // No SA_RESTART: a blocking call of this thread returns EINTR and notices the flag.
            unsafe { libc::sigemptyset(&mut action.sa_mask) };
            if unsafe { libc::sigaction(*signal, &action, old) } != 0 {
                return Err(format!(
                    "installing a signal handler: {}",
                    std::io::Error::last_os_error()
                ));
            }
        }
        Ok(Self { previous })
    }
}

impl Drop for Interrupts {
    fn drop(&mut self) {
        for (signal, old) in &self.previous {
            unsafe { libc::sigaction(*signal, old, std::ptr::null_mut()) };
        }
        INTERRUPTED.store(false, Ordering::SeqCst);
    }
}

fn run_captured(command: &mut Command, what: &str) -> Result<(), String> {
    run_until(command, what, &INTERRUPTED)
}

/// Runs `command` to the end, capturing the tail of its stderr. If `stop` is set meanwhile it sends
/// SIGTERM to that child only (`timeout`, which forwards it to the sandbox, which kills the namespace),
/// waits for it, escalates to SIGKILL and fails: its processes are gone when this returns.
fn run_until(command: &mut Command, what: &str, stop: &AtomicBool) -> Result<(), String> {
    if stop.load(Ordering::SeqCst) {
        return Err(format!("{what}: interrupted"));
    }
    // The command works on files of this run's private directories (binaries, stage, fixtures):
    // it holds them even if this process is killed.
    crate::rundir::keep_alive_all(command);
    let mut child = command
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{what}: {e}"))?;
    let mut stderr = child.stderr.take().expect("piped");
    let reader = std::thread::spawn(move || {
        let mut text = Vec::new();
        let _ = std::io::Read::read_to_end(&mut stderr, &mut text);
        text
    });
    let mut asked = None;
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| format!("{what}: {e}"))? {
            break status;
        }
        if stop.load(Ordering::SeqCst) {
            let since = *asked.get_or_insert_with(|| {
                unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
                Instant::now()
            });
            if since.elapsed() > Duration::from_secs(10) {
                let _ = child.kill();
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let stderr = String::from_utf8_lossy(&reader.join().unwrap_or_default()).into_owned();
    if asked.is_some() {
        return Err(format!("{what}: interrupted"));
    }
    if status.success() {
        return Ok(());
    }
    let tail: String = stderr
        .chars()
        .rev()
        .take(2000)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    Err(format!("{what} failed ({status}): {}", tail.trim()))
}

/// Builds the conformance OCI fixture from the checked-in recipe and the portable workload, then packs
/// its layout as `OCI_ARCHIVE` in `out_dir`. Needs only `bash`, `jq`, `tar` and `sha256sum`; the
/// configured `NESTLET_OCI_ARCHIVE` is neither read nor changed.
fn build_oci_fixture(lab: &Lab, binaries: &GuestBinaries, out_dir: &Path) -> Result<(), String> {
    let work = out_dir.join(OCI_DIR);
    let path = lab.path.clone().or_else(|| std::env::var("PATH").ok());
    let mut script = Command::new("bash");
    script
        .arg(&binaries.fixture_script)
        .arg(&work)
        .env_clear()
        .env("NESTLET_OCI_WORKLOAD", &binaries.workload)
        .stdin(Stdio::null());
    if let Some(path) = &path {
        script.env("PATH", path);
    }
    run_captured(&mut script, "building the OCI fixture")?;
    let mut pack = Command::new("tar");
    pack.args([
        "--format=ustar",
        "--mtime=@0",
        "--owner=0",
        "--group=0",
        "--numeric-owner",
    ])
    .arg("-C")
    .arg(work.join("layout"))
    .arg("-cf")
    .arg(out_dir.join(OCI_ARCHIVE))
    .args(["oci-layout", "index.json", "blobs"])
    .stdin(Stdio::null());
    run_captured(&mut pack, "packing the OCI fixture")?;
    fs::remove_dir_all(&work).map_err(|e| format!("removing {}: {e}", work.display()))
}

/// Boots the prepared lab for real: each scenario of `VALIDATION` runs in a sandbox over the prepared
/// store and must be reported `passed` (skipped or missing is a failure).
fn validate(
    lab: &Lab,
    host: &Path,
    go_binary: &Path,
    conformance: &Path,
    out_dir: &Path,
    timeout_s: u64,
) -> Result<(), String> {
    let (store, data, archive) = (
        out_dir.join(STORE_DIR),
        out_dir.join(DATA_DIR),
        out_dir.join(OCI_ARCHIVE),
    );
    let reports = out_dir.join(VALIDATION_DIR);
    private_dir(&reports)?;
    for id in VALIDATION {
        let report = reports.join(format!("{id}.json"));
        let mut command = sandboxed(
            lab,
            host,
            &[
                ("NESTLET_SYSTEM_DISK_STORE", &store),
                ("XDG_DATA_HOME", &data),
                ("NESTLET_OCI_ARCHIVE", &archive),
            ],
            timeout_s,
        );
        command
            .arg(go_binary)
            .args(["--host", "real", "--id", id])
            .arg("--conformance")
            .arg(conformance)
            .arg("--report")
            .arg(&report);
        let ran = run_captured(&mut command, &format!("validation scenario {id}"));
        let text = fs::read(&report).map_err(|e| {
            ran.clone()
                .err()
                .unwrap_or(format!("scenario {id} wrote no report: {e}"))
        })?;
        check_outcome(id, &text)?;
        ran?;
    }
    Ok(())
}

/// The runner's report must hold `id` as `passed`.
fn check_outcome(id: &str, report: &[u8]) -> Result<(), String> {
    let report: serde_json::Value =
        serde_json::from_slice(report).map_err(|e| format!("report of {id}: {e}"))?;
    let outcome = report["outcomes"]
        .as_array()
        .and_then(|all| all.iter().find(|o| o["id"] == id));
    match outcome {
        Some(o) if o["status"] == "passed" => Ok(()),
        Some(o) => Err(format!(
            "validation scenario {id} {}: {}",
            o["status"].as_str().unwrap_or("?"),
            o["reason"].as_str().unwrap_or("")
        )),
        None => Err(format!("validation scenario {id} is not in the report")),
    }
}

/// Copies the baseline and appends one gzip-compressed newc cpio per binary, as the real QEMU tests
/// do: the kernel unpacks concatenated archives in order, so the later `agent` and
/// `nestlet-oci-prepare` override those of the baseline and everything else stays.
fn append_initramfs(
    baseline: &Path,
    binaries: &GuestBinaries,
    out_dir: &Path,
) -> Result<(), String> {
    check_baseline(baseline)?;
    let stage = out_dir.join(STAGE_DIR);
    private_dir(&stage)?;
    let target = out_dir.join(INITRAMFS);
    fs::copy(baseline, &target).map_err(|e| format!("copying {}: {e}", baseline.display()))?;
    for (name, source) in [
        ("nestlet-oci-prepare", &binaries.oci_prepare),
        ("agent", &binaries.agent),
    ] {
        fs::copy(source, stage.join(name))
            .map_err(|e| format!("copying {}: {e}", source.display()))?;
        run_captured(
            Command::new("bash")
                .args(["-c", r#"set -euo pipefail; printf '%s\n' "$1" | cpio -o -H newc 2>/dev/null | gzip -n >> "$2""#, "sh", name])
                .arg(&target)
                .current_dir(&stage)
                .stdin(Stdio::null()),
            &format!("appending {name} to the initramfs"),
        )?;
    }
    fs::remove_dir_all(&stage).map_err(|e| format!("removing {}: {e}", stage.display()))
}

/// Refuses a baseline the appended archives cannot complete: it must be gzip-compressed newc cpio
/// and provide `/init`, which nothing appended replaces. The `agent` and `nestlet-oci-prepare` entries
/// are supplied by the appended archives, so the baseline need not hold them.
/// Whether the agent advertises what image workloads need is compiled into the binary and only
/// visible by running it, so that is left to the boot validation scenarios.
fn check_baseline(baseline: &Path) -> Result<(), String> {
    let shown = baseline.display();
    let output = Command::new("gzip")
        .arg("-dc")
        .arg(baseline)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("running gzip: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "unsupported initramfs {shown}: not a gzip-compressed archive"
        ));
    }
    let names =
        newc_names(&output.stdout).map_err(|e| format!("unsupported initramfs {shown}: {e}"))?;
    if !names.iter().any(|n| n == "init") {
        return Err(format!(
            "unsupported initramfs {shown}: it has no /init to start the guest"
        ));
    }
    Ok(())
}

/// Entry names (without a leading `./`) of every concatenated newc archive in `data`.
fn newc_names(data: &[u8]) -> Result<Vec<String>, String> {
    let hex = |at: usize, field: usize| -> Result<usize, String> {
        let start = at + 6 + 8 * field;
        data.get(start..start + 8)
            .and_then(|b| std::str::from_utf8(b).ok())
            .and_then(|s| usize::from_str_radix(s, 16).ok())
            .ok_or_else(|| "a cpio header is truncated or malformed".to_owned())
    };
    let (mut names, mut at) = (Vec::new(), 0);
    loop {
        while data.get(at) == Some(&0) {
            at += 1;
        }
        if at >= data.len() {
            return Ok(names);
        }
        if data.get(at..at + 6) != Some(b"070701") {
            return Err("it is not a newc (070701) cpio archive".into());
        }
        let (size, name_size) = (hex(at, 6)?, hex(at, 11)?);
        let name = data
            .get(at + 110..at + 110 + name_size.saturating_sub(1))
            .ok_or("a cpio entry name is truncated")?;
        let name = String::from_utf8_lossy(name);
        let name = name.trim_start_matches("./");
        at += (110 + name_size).next_multiple_of(4);
        at += size.next_multiple_of(4);
        if name != "TRAILER!!!" {
            names.push(name.to_owned());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The interrupt flag is process-wide: tests that run commands or raise signals take turns.
    static FLAG: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// Writes a gzip-compressed newc archive of `files` (name, content) to `path`.
    fn write_baseline(dir: &Path, path: &Path, files: &[(&str, &str)]) {
        let root = dir.join("baseline-root");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let mut list = String::from(".\n");
        for (name, content) in files {
            fs::write(root.join(name), content).unwrap();
            list.push_str(&format!("./{name}\n"));
        }
        run_captured(
            Command::new("bash")
                .args([
                    "-c",
                    r#"cd "$1" && printf '%s' "$3" | cpio --quiet -o -H newc | gzip -n > "$2""#,
                    "sh",
                ])
                .arg(&root)
                .arg(path)
                .arg(list),
            "writing the test baseline",
        )
        .unwrap();
    }

    #[test]
    fn initramfs_refuses_an_unsupported_baseline_and_copies_nothing() {
        let _turn = FLAG.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("guest-initramfs-bad-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("out")).unwrap();
        let (agent, helper) = (dir.join("a"), dir.join("h"));
        fs::write(&agent, b"A").unwrap();
        fs::write(&helper, b"H").unwrap();
        let binaries = GuestBinaries {
            agent,
            oci_prepare: helper,
            workload: PathBuf::new(),
            fixture_script: PathBuf::new(),
        };
        let try_baseline = |baseline: &Path| {
            let error = append_initramfs(baseline, &binaries, &dir.join("out")).unwrap_err();
            assert!(!dir.join("out").join(INITRAMFS).exists());
            assert!(!dir.join("out").join(STAGE_DIR).exists());
            error
        };
        let plain = dir.join("plain");
        fs::write(&plain, b"BASELINE").unwrap();
        assert!(try_baseline(&plain).contains("not a gzip"));
        let newc_not_gzip = dir.join("raw.cpio");
        fs::write(&newc_not_gzip, b"").unwrap();
        run_captured(
            Command::new("bash")
                .args([
                    "-c",
                    r#"printf './init\n' | cpio --quiet -o -H crc > "$1"; gzip -n "$1""#,
                    "sh",
                ])
                .arg(&newc_not_gzip),
            "writing a crc archive",
        )
        .unwrap();
        assert!(try_baseline(&dir.join("raw.cpio.gz")).contains("not a newc"));
        let no_init = dir.join("no-init");
        write_baseline(&dir, &no_init, &[("agent", "x"), ("etc", "y")]);
        assert!(try_baseline(&no_init).contains("no /init"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn initramfs_keeps_the_baseline_and_appends_both_binaries() {
        let _turn = FLAG.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("guest-initramfs-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let (baseline, agent, helper) = (dir.join("base"), dir.join("a"), dir.join("h"));
        write_baseline(&dir, &baseline, &[("init", "INIT"), ("kept", "KEPT-ENTRY")]);
        let baseline_bytes = fs::read(&baseline).unwrap();
        fs::write(&agent, b"AGENT-BYTES").unwrap();
        fs::write(&helper, b"HELPER-BYTES").unwrap();
        let out = dir.join("out");
        fs::create_dir(&out).unwrap();
        append_initramfs(
            &baseline,
            &GuestBinaries {
                agent,
                oci_prepare: helper,
                workload: PathBuf::new(),
                fixture_script: PathBuf::new(),
            },
            &out,
        )
        .unwrap();
        let bytes = fs::read(out.join(INITRAMFS)).unwrap();
        assert!(
            bytes.starts_with(&baseline_bytes),
            "the baseline is kept verbatim"
        );
        let unpacked = Command::new("gzip")
            .arg("-dc")
            .arg(out.join(INITRAMFS))
            .output()
            .unwrap();
        let names = newc_names(&unpacked.stdout).unwrap();
        assert!(
            ["init", "kept", "agent", "nestlet-oci-prepare"]
                .iter()
                .all(|n| names.contains(&n.to_string())),
            "{names:?}"
        );
        assert!(!out.join(STAGE_DIR).exists());
        fs::write(dir.join("tail.gz"), &bytes[baseline_bytes.len()..]).unwrap();
        let appended = Command::new("gzip")
            .arg("-dc")
            .stdin(fs::File::open(dir.join("tail.gz")).unwrap())
            .output()
            .unwrap();
        assert!(appended.status.success());
        let text = String::from_utf8_lossy(&appended.stdout);
        let (a, h) = (text.find("AGENT-BYTES"), text.find("HELPER-BYTES"));
        assert!(
            a.is_some() && h.is_some() && h < a,
            "helper then agent, both present"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn lab_parses_only_nestlet_data_home_and_path() {
        let lab = Lab::parse(
            b"HOME=/h\0XDG_STATE_HOME=/s\0PATH=/bin:/sbin\0NESTLET_B=2\0NESTLET_A=x=y\0",
        );
        assert_eq!(lab.path.as_deref(), Some("/bin:/sbin"));
        assert_eq!(
            lab.vars,
            [
                ("NESTLET_A".to_string(), "x=y".to_string()),
                ("NESTLET_B".to_string(), "2".to_string())
            ]
        );
        assert!(lab.required("NESTLET_C").unwrap_err().contains("NESTLET_C"));
        assert!(Lab::parse(b"NESTLET_E=\0").required("NESTLET_E").is_err());
    }

    #[test]
    fn env_points_at_the_final_directory_and_keeps_the_rest() {
        let lab = Lab::parse(
            b"PATH=/usr/sbin\0NESTLET_SYSTEM_DISK_STORE=/lab/store\0XDG_DATA_HOME=/lab/data\0NESTLET_CACHE_DIR=/lab/c y\0",
        );
        let text = render_env(&lab, Path::new("/cache/abc"));
        assert!(
            text.contains("export NESTLET_SYSTEM_DISK_STORE=") && text.contains("/cache/abc/store")
        );
        assert!(text.contains("export XDG_DATA_HOME=") && text.contains("/cache/abc/data"));
        assert!(text.contains("/lab/c y") && text.contains("/usr/sbin"));
        assert!(!text.contains("/lab/store") && !text.contains("/lab/data"));
    }

    #[test]
    fn interrupt_ends_the_child_and_restores_handlers() {
        let _turn = FLAG.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("guest-interrupt-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let pid_file = dir.join("pid");
        let before = current_handler(libc::SIGTERM);
        let stop = AtomicBool::new(false);
        let guard = Interrupts::install().unwrap();
        // The real signal path: SIGTERM to this process only sets the flag.
        // raise delivers to this thread, so the handler has run when it returns.
        unsafe { libc::raise(libc::SIGTERM) };
        assert!(interrupted());
        drop(guard);
        assert!(!interrupted());
        assert_eq!(current_handler(libc::SIGTERM), before);
        // The child is ended, and only that child.
        let mut command = Command::new("sh");
        command
            .args(["-c", "echo $$ > \"$1\"; exec sleep 60", "sh"])
            .arg(&pid_file);
        let started = Instant::now();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                while !pid_file.exists() {
                    std::thread::sleep(Duration::from_millis(10));
                }
                stop.store(true, Ordering::SeqCst);
            });
            let err = run_until(&mut command, "sleeping", &stop).unwrap_err();
            assert!(err.contains("interrupted"), "{err}");
        });
        assert!(started.elapsed() < Duration::from_secs(20));
        let pid: i32 = fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert_eq!(unsafe { libc::kill(pid, 0) }, -1, "the child is gone");
        assert!(
            run_until(&mut Command::new("true"), "late", &stop)
                .unwrap_err()
                .contains("interrupted")
        );
        let _ = fs::remove_dir_all(&dir);
    }

    fn current_handler(signal: libc::c_int) -> usize {
        let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
        unsafe { libc::sigaction(signal, std::ptr::null(), &mut action) };
        action.sa_sigaction
    }

    #[test]
    fn generated_oci_archive_replaces_the_configured_one() {
        let configured = Lab::parse(b"NESTLET_OCI_ARCHIVE=/lab/old.tar\0NESTLET_CACHE_DIR=/k\0");
        let text = render_env(&configured, Path::new("/cache/abc"));
        assert!(
            text.contains("NESTLET_OCI_ARCHIVE=") && text.contains("/cache/abc/oci-fixture.tar")
        );
        assert!(!text.contains("/lab/old.tar"));
        assert_eq!(text.matches("NESTLET_OCI_ARCHIVE").count(), 1);
        let unset = render_env(
            &Lab::parse(b"NESTLET_CACHE_DIR=/k\0"),
            Path::new("/cache/abc"),
        );
        assert!(unset.contains("/cache/abc/oci-fixture.tar"));
        // Sandboxed commands never see the configured archive; callers pass the generated one.
        let command = sandboxed(&configured, Path::new("/h"), &[], 5);
        assert!(!command.get_envs().any(|(k, _)| k == "NESTLET_OCI_ARCHIVE"));
        let command = sandboxed(
            &configured,
            Path::new("/h"),
            &[("NESTLET_OCI_ARCHIVE", Path::new("/new.tar"))],
            5,
        );
        assert!(command.get_envs().any(
            |(k, v)| k == "NESTLET_OCI_ARCHIVE" && v == Some(std::ffi::OsStr::new("/new.tar"))
        ));
    }

    #[test]
    fn only_a_passed_outcome_validates() {
        let report = |status: &str| {
            format!(r#"{{"outcomes":[{{"id":"a","status":"{status}","reason":"why"}}]}}"#)
        };
        assert!(check_outcome("a", report("passed").as_bytes()).is_ok());
        assert!(
            check_outcome("a", report("skipped").as_bytes())
                .unwrap_err()
                .contains("skipped: why")
        );
        assert!(check_outcome("a", report("failed").as_bytes()).is_err());
        assert!(
            check_outcome("b", report("passed").as_bytes())
                .unwrap_err()
                .contains("not in the report")
        );
        assert!(check_outcome("a", b"{").is_err());
    }

    #[test]
    fn a_lab_without_its_inputs_is_refused_by_name_before_any_unit_runs() {
        let dir = std::env::temp_dir().join(format!("guest-inputs-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let (store, out) = (dir.join("store"), dir.join("out"));
        fs::create_dir_all(store.join("disks")).unwrap();
        fs::write(store.join("disks/sys.json"), r#"{"role":"system"}"#).unwrap();
        fs::write(store.join("disks/bld.json"), "{}").unwrap();
        let binaries = GuestBinaries {
            agent: dir.join("agent"),
            oci_prepare: dir.join("helper"),
            workload: dir.join("workload"),
            fixture_script: dir.join("build.sh"),
        };
        let refused = |lines: &str| {
            let env = dir.join("lab.env");
            fs::write(
                &env,
                format!(
                    "export NESTLET_SYSTEM_DISK_ID=sys\nexport NESTLET_BUILD_DISK_ID=bld\n{lines}"
                ),
            )
            .unwrap();
            // The go driver and host do not exist: anything that ran a unit would name them instead.
            let error = prepare(
                &env,
                &binaries,
                Path::new("/no/host"),
                Path::new("/no/go"),
                Path::new("/c"),
                &Dirs {
                    staging: &out,
                    final_dir: Path::new("/final"),
                },
                30,
            )
            .unwrap_err();
            assert!(
                fs::read_dir(&out).unwrap().next().is_none(),
                "left behind: {error}"
            );
            error
        };
        let store_line = format!("export NESTLET_SYSTEM_DISK_STORE={}\n", store.display());
        assert!(refused("export XDG_DATA_HOME=/i\n").contains("NESTLET_SYSTEM_DISK_STORE"));
        assert!(refused(&store_line).contains("XDG_DATA_HOME"));
        let error = refused(&format!("{store_line}export XDG_DATA_HOME=/i\n"));
        assert!(
            error.contains("bld.json") && error.contains("has no role"),
            "{error}"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn prepare_refuses_before_running_anything() {
        let dir = std::env::temp_dir().join(format!("guest-prepare-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let env = dir.join("lab.env");
        fs::write(
            &env,
            "export NESTLET_SYSTEM_DISK_ID=a\nexport NESTLET_BUILD_DISK_ID=a\n",
        )
        .unwrap();
        let binaries = GuestBinaries {
            agent: dir.join("agent"),
            oci_prepare: dir.join("helper"),
            workload: dir.join("workload"),
            fixture_script: dir.join("build.sh"),
        };
        let go = |out: &Path, fin: &Path| {
            prepare(
                &env,
                &binaries,
                Path::new("/h"),
                Path::new("/g"),
                Path::new("/c"),
                &Dirs {
                    staging: out,
                    final_dir: fin,
                },
                30,
            )
        };
        assert!(
            go(&dir.join("out"), Path::new("relative"))
                .unwrap_err()
                .contains("absolute")
        );
        // The lab must name two different disks; nothing is left behind by the refusal.
        assert!(
            go(&dir.join("out"), Path::new("/final"))
                .unwrap_err()
                .contains("different disks")
        );
        assert!(fs::read_dir(dir.join("out")).unwrap().next().is_none());
        // A previous result is never overwritten and never removed by a refused run.
        fs::create_dir_all(dir.join("old").join(STORE_DIR)).unwrap();
        assert!(
            go(&dir.join("old"), Path::new("/final"))
                .unwrap_err()
                .contains("already holds")
        );
        assert!(dir.join("old").join(STORE_DIR).exists());
        let _ = fs::remove_dir_all(&dir);
    }

    /// A lab whose driver and `qemu-img` are scripts: the driver copies the source disk, "uploads" the
    /// agent into the copy and "seals" it under the target id, failing at `NESTLET_FAKE_FAIL`
    /// (boot, upload or seal) for the disk of role `NESTLET_FAKE_ROLE`. All of it inside the real sandbox.
    struct Fake {
        dir: PathBuf,
        store: PathBuf,
        env: PathBuf,
        binaries: GuestBinaries,
    }

    impl Fake {
        fn new(name: &str, fail: &str, role: &str) -> Option<Self> {
            if !Command::new("unshare")
                .args(["-Urm", "true"])
                .status()
                .is_ok_and(|s| s.success())
            {
                eprintln!("SKIPPED: unprivileged user namespaces are not available here");
                return None;
            }
            let dir =
                std::env::temp_dir().join(format!("rig-derive.{}.{name}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            let (store, bin) = (dir.join("store"), dir.join("bin"));
            fs::create_dir_all(store.join("disks")).unwrap();
            fs::create_dir_all(&bin).unwrap();
            for (id, role) in [("sys", "system"), ("bld", "build")] {
                fs::write(
                    store.join(format!("disks/{id}.json")),
                    format!(r#"{{"role":"{role}"}}"#),
                )
                .unwrap();
                fs::write(
                    store.join(format!("disks/{id}.qcow2")),
                    format!("{role}-base\n"),
                )
                .unwrap();
            }
            fs::write(dir.join("agent"), "agent\n").unwrap();
            let script = |file: &str, body: &str| {
                let path = bin.join(file);
                // A child writes it: a parallel test's fork would inherit this process's writable
                // descriptor, and running the script then fails with ETXTBSY.
                let written = std::process::Command::new("/bin/sh")
                    .args(["-c", r#"printf '%s' "$1" > "$0""#])
                    .arg(&path)
                    .arg(format!("#!/bin/sh\n{body}"))
                    .status()
                    .unwrap();
                assert!(written.success());
                fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o755))
                    .unwrap();
            };
            script("qemu-img", r#"cp "$4" "$5""#);
            script(
                "driver",
                r#"[ "$1" = --prepare-guest ] || exit 2
shift
while [ $# -gt 0 ]; do
  case $1 in --role) role=$2;; --source-disk) src=$2;; --target-disk) tgt=$2;; --agent) agent=$2;; esac
  shift 2
done
d=$NESTLET_SYSTEM_DISK_STORE/disks
step() { [ "$NESTLET_FAKE_FAIL" = "$1" ] && [ "$NESTLET_FAKE_ROLE" = "$role" ] && { echo "$2: injected" >&2; exit 1; }; return 0; }
step boot "booting source disk $src"
cp "$d/$src.qcow2" "$d/$tgt.work"
step upload "uploading the agent"
cat "$agent" >> "$d/$tgt.work"
step seal "sealing $tgt"
echo "role=$role" >> "$d/$tgt.work"
mv "$d/$tgt.work" "$d/$tgt.qcow2"
echo "{\"role\":\"$role\"}" > "$d/$tgt.json"
"#,
            );
            let env = dir.join("lab.env");
            fs::write(
                &env,
                format!(
                    "export PATH={}:/usr/bin:/bin\nexport NESTLET_SYSTEM_DISK_ID=sys\nexport NESTLET_BUILD_DISK_ID=bld\nexport NESTLET_SYSTEM_DISK_STORE={}\nexport XDG_DATA_HOME=/i\nexport NESTLET_FAKE_FAIL={fail}\nexport NESTLET_FAKE_ROLE={role}\n",
                    bin.display(),
                    store.display()
                ),
            )
            .unwrap();
            let binaries = GuestBinaries {
                agent: dir.join("agent"),
                oci_prepare: dir.join("helper"),
                workload: dir.join("workload"),
                fixture_script: dir.join("build.sh"),
            };
            Some(Fake {
                dir,
                store,
                env,
                binaries,
            })
        }

        fn driver(&self) -> PathBuf {
            self.dir.join("bin/driver")
        }

        /// Every file of the original store with its bytes.
        fn snapshot(&self) -> Vec<(PathBuf, Vec<u8>)> {
            let mut files: Vec<_> = fs::read_dir(self.store.join("disks"))
                .unwrap()
                .map(|e| e.unwrap().path())
                .map(|p| (p.clone(), fs::read(p).unwrap()))
                .collect();
            files.sort();
            files
        }
    }

    #[test]
    fn a_failing_boot_upload_or_seal_leaves_no_copy_and_the_original_store_unchanged() {
        let _turn = FLAG.lock().unwrap_or_else(|e| e.into_inner());
        for step in ["boot", "upload", "seal"] {
            for role in ["system", "build"] {
                let Some(fake) = Fake::new(&format!("{step}-{role}"), step, role) else {
                    return;
                };
                let before = fake.snapshot();
                let out = fake.dir.join("out");
                let error = prepare(
                    &fake.env,
                    &fake.binaries,
                    Path::new("/h"),
                    &fake.driver(),
                    Path::new("/c"),
                    &Dirs {
                        staging: &out,
                        final_dir: Path::new("/final"),
                    },
                    60,
                )
                .unwrap_err();
                let name = match step {
                    "boot" => "booting source disk",
                    "upload" => "uploading the agent",
                    _ => "sealing",
                };
                assert!(
                    error.starts_with("preparing the disks failed")
                        && error.contains(name)
                        && error.contains("injected"),
                    "{step}/{role}: {error}"
                );
                assert!(
                    fs::read_dir(&out).unwrap().next().is_none(),
                    "{step}/{role}: staging left behind"
                );
                assert!(
                    fake.snapshot() == before,
                    "{step}/{role}: the original store changed"
                );
                let _ = fs::remove_dir_all(&fake.dir);
            }
        }
    }

    #[test]
    fn derived_disks_keep_the_source_contents_the_agent_and_the_role_without_touching_the_store() {
        let _turn = FLAG.lock().unwrap_or_else(|e| e.into_inner());
        let Some(fake) = Fake::new("ok", "", "") else {
            return;
        };
        let before = fake.snapshot();
        let flat = fake.dir.join("flat");
        private_dir(&flat).unwrap();
        run_in_sandbox(
            &Lab::load(&fake.env).unwrap(),
            &fake.binaries,
            Path::new("/h"),
            &fake.driver(),
            &flat,
            60,
        )
        .unwrap();
        for kind in ["system", "build"] {
            assert_eq!(
                fs::read_to_string(flat.join(format!("{kind}.qcow2"))).unwrap(),
                format!("{kind}-base\nagent\nrole={kind}\n")
            );
        }
        assert!(fake.snapshot() == before, "the original store changed");
        let _ = fs::remove_dir_all(&fake.dir);
    }

    const ROLE: &str = "RIG_PREPARE_COORDINATOR";

    /// Ends the coordinator and the step (pid when known) even when an assertion fails.
    struct Reap(std::process::Child, i32);

    impl Drop for Reap {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
            if self.1 > 0 {
                unsafe { libc::kill(self.1, libc::SIGKILL) };
            }
        }
    }

    /// Re-run as the coordinator of the test below: a run directory and a preparation command
    /// that never ends, started through `run_until` like every preparation step.
    #[test]
    fn coordinator_role() {
        let Some(root) = std::env::var_os(ROLE) else {
            return;
        };
        let dir = crate::rundir::RunDir::create(Path::new(&root), "run").unwrap();
        let mut command = Command::new("sh");
        command
            .args(["-c", "echo $$ > \"$1\"; exec sleep 60", "sh"])
            .arg(dir.path().join("pid"));
        let _ = run_until(&mut command, "sleeping", &AtomicBool::new(false));
    }

    #[test]
    fn a_preparation_step_keeps_the_run_directory_after_the_coordinator_is_killed() {
        let root = std::env::temp_dir().join(format!("rig-prepare.{}.killed", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let began = Instant::now();
        let mut coordinator = Reap(
            Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "guest_prepare::tests::coordinator_role",
                    "--nocapture",
                ])
                .env(ROLE, &root)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
            0,
        );
        let (dir, step) = loop {
            let found = fs::read_dir(&root).ok().and_then(|entries| {
                entries.flatten().find_map(|e| {
                    let pid = fs::read_to_string(e.path().join("pid")).ok()?;
                    Some((e.path(), pid.trim().parse::<i32>().ok()?))
                })
            });
            if let Some(found) = found {
                break found;
            }
            assert!(
                began.elapsed() < Duration::from_secs(30),
                "the step never started"
            );
            std::thread::sleep(Duration::from_millis(50));
        };
        coordinator.1 = step;
        coordinator.0.kill().unwrap();
        coordinator.0.wait().unwrap();
        drop(crate::rundir::RunDir::create(&root, "run").unwrap());
        assert!(
            dir.exists(),
            "a sweep removed the directory under a live step"
        );
        unsafe { libc::kill(step, libc::SIGKILL) };
        let mut gone = false;
        for _ in 0..200 {
            drop(crate::rundir::RunDir::create(&root, "run").unwrap());
            if !dir.exists() {
                gone = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(gone, "nothing holds the directory any more");
        fs::remove_dir_all(root).unwrap();
    }
}
