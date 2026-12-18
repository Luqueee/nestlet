//! Content-addressed, exclusively published prepared labs.

use crate::{digest, guest_build::GuestBinaries, guest_prepare, sync};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::fs::{self, OpenOptions};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};

#[derive(Deserialize)]
struct Disk {
    id: String,
    parent: Option<String>,
    role: String,
    sha256: String,
    bytes: u64,
}

fn file_hash(path: &Path) -> Result<String, String> {
    digest::file(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn disk_inputs(store: &Path, id: &str, input: &mut BTreeMap<String, String>) -> Result<(), String> {
    let mut current = id.to_owned();
    let mut seen = HashSet::new();
    for _ in 0..8 {
        if current.is_empty()
            || current.len() > 64
            || current.starts_with('.')
            || !current
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
            || !seen.insert(current.clone())
        {
            return Err(format!("invalid or cyclic system disk id {current:?}"));
        }
        let manifest = store.join("disks").join(format!("{current}.json"));
        let data = fs::read(&manifest).map_err(|e| format!("{}: {e}", manifest.display()))?;
        let parsed: Disk =
            serde_json::from_slice(&data).map_err(|e| format!("{}: {e}", manifest.display()))?;
        if parsed.id != current {
            return Err(format!("{} identifies another disk", manifest.display()));
        }
        let image = store.join("disks").join(format!("{current}.qcow2"));
        let meta = fs::metadata(&image).map_err(|e| format!("{}: {e}", image.display()))?;
        let actual = file_hash(&image)?;
        if parsed.bytes != meta.len() || parsed.sha256 != actual {
            return Err(format!("disk {current} differs from its manifest"));
        }
        input.insert(
            format!("disk:{current}:manifest"),
            format!("{:x}", Sha256::digest(&data)),
        );
        input.insert(format!("disk:{current}:content"), actual);
        input.insert(format!("disk:{current}:role"), parsed.role);
        match parsed.parent {
            Some(parent) => current = parent,
            None => return Ok(()),
        }
    }
    Err(format!("disk chain for {id} exceeds eight generations"))
}

fn identity(
    env: &Path,
    binaries: &GuestBinaries,
    host: &Path,
    runner: &Path,
    conformance: &Path,
) -> Result<String, String> {
    let vars: BTreeMap<_, _> = sync::lab_variables(env)?.into_iter().collect();
    let mut inputs = BTreeMap::new();
    inputs.insert("format".to_owned(), "prepared-guest-v3".to_owned());
    // The configured OCI archive no longer affects the result: the rig generates its own fixture.
    for (name, value) in vars.iter().filter(|(n, _)| *n != "NESTLET_OCI_ARCHIVE") {
        // Values may contain credentials; only the final digest is persisted.
        inputs.insert(format!("env:{name}"), value.clone());
    }
    for (name, path) in [
        ("agent", binaries.agent.as_path()),
        ("oci-prepare", binaries.oci_prepare.as_path()),
        ("host", host),
        ("runner", runner),
        ("oci-workload", binaries.workload.as_path()),
        ("oci-fixture-script", binaries.fixture_script.as_path()),
    ] {
        inputs.insert(format!("binary:{name}"), file_hash(path)?);
    }
    inputs.insert(
        "binary:rig".to_owned(),
        file_hash(&std::env::current_exe().map_err(|e| e.to_string())?)?,
    );
    for (name, hash) in files(conformance)? {
        inputs.insert(format!("conformance:{name}"), hash);
    }
    for name in ["NESTLET_OVMF_CODE", "NESTLET_OVMF_VARS"] {
        if let Some(path) = vars.get(name).filter(|v| !v.is_empty()) {
            inputs.insert(format!("file:{name}"), file_hash(Path::new(path))?);
        }
    }
    // The baseline guest files of the lab's install directory.
    let data = vars
        .get("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .ok_or("XDG_DATA_HOME is missing")?;
    let guest = nestlet_runtime::install::guest_dir(Path::new(data));
    for name in nestlet_runtime::install::GUEST_FILES {
        inputs.insert(format!("file:{name}"), file_hash(&guest.join(name))?);
    }
    let store = vars
        .get("NESTLET_SYSTEM_DISK_STORE")
        .ok_or("NESTLET_SYSTEM_DISK_STORE is missing")?;
    for name in ["NESTLET_SYSTEM_DISK_ID", "NESTLET_BUILD_DISK_ID"] {
        let id = vars
            .get(name)
            .filter(|v| !v.is_empty())
            .ok_or_else(|| format!("{name} is missing"))?;
        disk_inputs(Path::new(store), id, &mut inputs)?;
    }
    let data = serde_json::to_vec(&inputs).map_err(|e| e.to_string())?;
    Ok(format!("{:x}", Sha256::digest(data)))
}

#[derive(Serialize, Deserialize)]
struct Marker {
    identity: String,
    files: BTreeMap<String, String>,
}

fn files(root: &Path) -> Result<BTreeMap<String, String>, String> {
    fn walk(root: &Path, dir: &Path, found: &mut BTreeMap<String, String>) -> Result<(), String> {
        for entry in fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))? {
            let entry = entry.map_err(|e| e.to_string())?;
            let path = entry.path();
            let kind = entry.file_type().map_err(|e| e.to_string())?;
            if kind.is_dir() {
                walk(root, &path, found)?;
            } else if kind.is_file() {
                let rel = path
                    .strip_prefix(root)
                    .map_err(|e| e.to_string())?
                    .to_str()
                    .ok_or("non-UTF-8 cache path")?;
                if rel != ".complete.json" {
                    found.insert(rel.to_owned(), file_hash(&path)?);
                }
            } else {
                return Err(format!("unexpected cache entry {}", path.display()));
            }
        }
        Ok(())
    }
    let mut found = BTreeMap::new();
    walk(root, root, &mut found)?;
    Ok(found)
}

fn valid(root: &Path, id: &str) -> bool {
    let marker = fs::read(root.join(".complete.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<Marker>(&b).ok());
    marker.is_some_and(|m| {
        m.identity == id
            && files(root).is_ok_and(|f| f == m.files)
            && root.join("prepared.env").is_file()
    })
}

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The lock is held until the complete entry is visible; interrupted stages never become hits.
pub(crate) fn prepare(
    env: &Path,
    binaries: &GuestBinaries,
    host: &Path,
    runner: &Path,
    conformance: &Path,
    cache: &Path,
    timeout_s: u64,
) -> Result<(PathBuf, String), String> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(cache)
        .map_err(|e| e.to_string())?;
    let cache = fs::canonicalize(cache).map_err(|e| e.to_string())?;
    // SIGINT/SIGTERM end the preparation through the normal returns below, so `Scratch` removes the stage.
    let _interrupts = guest_prepare::Interrupts::install()?;
    let id = identity(env, binaries, host, runner, conformance)?;
    let lock_path = cache.join(format!("{id}.lock"));
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(&lock_path)
        .map_err(|e| format!("{}: {e}", lock_path.display()))?;
    // Polled instead of blocking so an interrupt is noticed while another preparation holds the lock.
    while unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        let error = std::io::Error::last_os_error();
        if error.kind() != std::io::ErrorKind::WouldBlock {
            return Err(format!("locking {}: {error}", lock_path.display()));
        }
        if guest_prepare::interrupted() {
            return Err("interrupted while waiting for the cache lock".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    if identity(env, binaries, host, runner, conformance)? != id {
        return Err("guest inputs changed while waiting for the cache lock".into());
    }
    let final_dir = cache.join(&id);
    if valid(&final_dir, &id) {
        return Ok((final_dir.join("prepared.env"), id));
    }
    if final_dir.exists() {
        return Err(format!(
            "invalid or incomplete prepared lab {}; remove it only after inspection",
            final_dir.display()
        ));
    }
    let stage = cache.join(format!(".{id}.{}", std::process::id()));
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&stage)
        .map_err(|e| format!("{}: {e}", stage.display()))?;
    let guard = Scratch(stage.clone());
    let prepared = guest_prepare::prepare(
        env,
        binaries,
        host,
        runner,
        conformance,
        &guest_prepare::Dirs {
            staging: &stage,
            final_dir: &final_dir,
        },
        timeout_s,
    )?;
    if identity(env, binaries, host, runner, conformance)? != id {
        return Err("guest inputs changed during preparation".into());
    }
    if prepared != stage.join("prepared.env") {
        return Err("guest preparation returned an unexpected environment path".into());
    }
    let marker = Marker {
        identity: id.clone(),
        files: files(&stage)?,
    };
    let bytes = serde_json::to_vec(&marker).map_err(|e| e.to_string())?;
    fs::write(stage.join(".complete.json"), bytes).map_err(|e| e.to_string())?;
    fs::rename(&stage, &final_dir)
        .map_err(|e| format!("publishing {}: {e}", final_dir.display()))?;
    drop(guard);
    Ok((final_dir.join("prepared.env"), id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    fn scratch() -> Scratch {
        let path = std::env::temp_dir().join(format!(
            "nestlet-guest-cache-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Scratch(path)
    }

    #[test]
    fn rejects_changed_disks_and_parent_cycles() {
        let dir = scratch();
        let disks = dir.0.join("disks");
        fs::create_dir(&disks).unwrap();
        let image = disks.join("base.qcow2");
        fs::write(&image, b"disk").unwrap();
        let digest = file_hash(&image).unwrap();
        let manifest = |parent: Option<&str>| {
            serde_json::json!({
                "id": "base", "parent": parent, "role": "node", "sha256": digest, "bytes": 4
            })
        };
        fs::write(
            disks.join("base.json"),
            serde_json::to_vec(&manifest(None)).unwrap(),
        )
        .unwrap();
        assert!(disk_inputs(&dir.0, "base", &mut BTreeMap::new()).is_ok());
        fs::write(&image, b"bad!").unwrap();
        assert!(
            disk_inputs(&dir.0, "base", &mut BTreeMap::new())
                .unwrap_err()
                .contains("differs")
        );
        fs::write(&image, b"disk").unwrap();
        fs::write(
            disks.join("base.json"),
            serde_json::to_vec(&manifest(Some("base"))).unwrap(),
        )
        .unwrap();
        assert!(
            disk_inputs(&dir.0, "base", &mut BTreeMap::new())
                .unwrap_err()
                .contains("cyclic")
        );
    }

    #[test]
    fn fixture_identity_tracks_generated_inputs_but_not_configured_archive() {
        let dir = scratch();
        let disks = dir.0.join("disks");
        let conformance = dir.0.join("conformance");
        fs::create_dir(&disks).unwrap();
        fs::create_dir(&conformance).unwrap();
        for id in ["system", "builder"] {
            let image = disks.join(format!("{id}.qcow2"));
            fs::write(&image, b"disk").unwrap();
            let manifest = serde_json::json!({
                "id": id, "parent": null, "role": "node",
                "sha256": file_hash(&image).unwrap(), "bytes": 4
            });
            fs::write(
                disks.join(format!("{id}.json")),
                serde_json::to_vec(&manifest).unwrap(),
            )
            .unwrap();
        }
        let file = |name: &str| {
            let path = dir.0.join(name);
            fs::write(&path, name).unwrap();
            path
        };
        let binaries = GuestBinaries {
            agent: file("agent"),
            oci_prepare: file("helper"),
            workload: file("workload"),
            fixture_script: file("recipe"),
        };
        let host = file("host");
        let runner = file("runner");
        let env = dir.0.join("env");
        let data = dir.0.join("data");
        let guest = nestlet_runtime::install::guest_dir(&data);
        fs::create_dir_all(&guest).unwrap();
        for name in nestlet_runtime::install::GUEST_FILES {
            fs::write(guest.join(name), name).unwrap();
        }
        let write_env = |archive: &str| {
            fs::write(
                &env,
                format!(
                    "export NESTLET_SYSTEM_DISK_STORE='{}'\nexport XDG_DATA_HOME='{}'\nexport NESTLET_SYSTEM_DISK_ID=system\nexport NESTLET_BUILD_DISK_ID=builder\nexport NESTLET_OCI_ARCHIVE='{archive}'\n",
                    dir.0.display(),
                    data.display()
                ),
            )
            .unwrap();
        };
        write_env("/missing/first");
        let original = identity(&env, &binaries, &host, &runner, &conformance).unwrap();
        write_env("/missing/second");
        assert_eq!(
            original,
            identity(&env, &binaries, &host, &runner, &conformance).unwrap()
        );
        fs::write(&binaries.workload, b"different workload").unwrap();
        let changed = identity(&env, &binaries, &host, &runner, &conformance).unwrap();
        assert_ne!(original, changed);
        fs::write(&binaries.fixture_script, b"different recipe").unwrap();
        assert_ne!(
            changed,
            identity(&env, &binaries, &host, &runner, &conformance).unwrap()
        );
        // A new agent or OCI helper must never reuse a prepared lab built with the old one.
        let mut seen = vec![original, changed];
        for guest in [&binaries.agent, &binaries.oci_prepare] {
            fs::write(guest, b"rebuilt").unwrap();
            let next = identity(&env, &binaries, &host, &runner, &conformance).unwrap();
            assert!(!seen.contains(&next));
            seen.push(next);
        }
    }

    #[test]
    fn incomplete_or_changed_cache_is_never_reused() {
        let dir = scratch();
        fs::write(dir.0.join("prepared.env"), b"original").unwrap();
        assert!(!valid(&dir.0, "key"));
        let marker = Marker {
            identity: "key".into(),
            files: files(&dir.0).unwrap(),
        };
        fs::write(
            dir.0.join(".complete.json"),
            serde_json::to_vec(&marker).unwrap(),
        )
        .unwrap();
        assert!(valid(&dir.0, "key"));
        assert!(!valid(&dir.0, "other"));
        fs::write(dir.0.join("prepared.env"), b"changed").unwrap();
        assert!(!valid(&dir.0, "key"));
    }

    /// An agent that lacks `foreground` (needed to run a process in an image machine) is only visible by
    /// booting it: the boot validation of the prepared guest must refuse it by capability name, leave no
    /// cache entry and no QEMU. Lab: `NESTLET_LAB_ENV_FILE`, plus `NESTLET_HOST_BIN`.
    #[test]
    #[ignore = "requires KVM, QEMU, the musl toolchain, Go and a lab (NESTLET_LAB_ENV_FILE, NESTLET_HOST_BIN)"]
    fn an_agent_without_a_needed_capability_is_refused_at_boot_validation_and_leaves_nothing() {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let env =
            PathBuf::from(std::env::var_os("NESTLET_LAB_ENV_FILE").expect("NESTLET_LAB_ENV_FILE"));
        let host = PathBuf::from(std::env::var_os("NESTLET_HOST_BIN").expect("NESTLET_HOST_BIN"));
        let dir = scratch();
        let target = std::env::temp_dir().join("nestlet-hidden-agent-target");
        let binaries = crate::guest_build::build_with(
            &repo,
            &target,
            &dir.0.join("bin"),
            &[("RUSTFLAGS", r#"--cfg nestlet_hide_capability="foreground""#)],
        )
        .unwrap();
        let runner = dir.0.join("runner");
        let built = std::process::Command::new("go")
            .env("GOTOOLCHAIN", "local")
            .env("GOPROXY", "off")
            .args(["build", "-buildvcs=false", "-trimpath", "-o"])
            .arg(&runner)
            .arg("./conformance")
            .current_dir(repo.join("sdks/go"))
            .status()
            .unwrap();
        assert!(built.success());
        let cache = dir.0.join("cache");
        let error = prepare(
            &env,
            &binaries,
            &host,
            &runner,
            &repo.join("api/conformance"),
            &cache,
            600,
        )
        .unwrap_err();
        assert!(
            error.contains("validation scenario") && error.contains("foreground"),
            "{error}"
        );
        let left: Vec<_> = fs::read_dir(&cache)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| !name.ends_with(".lock"))
            .collect();
        assert!(left.is_empty(), "cache entries left behind: {left:?}");
        let qemu = std::process::Command::new("pgrep")
            .args(["-f", &format!("qemu-system.*{}", dir.0.display())])
            .status()
            .unwrap();
        assert!(!qemu.success(), "QEMU left running");
    }
}
