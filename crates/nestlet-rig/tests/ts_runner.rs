//! Two runs building the TypeScript runner at the same time, against a throwaway checkout whose
//! `build` script (like the real one) regenerates `src/generated` and rewrites `dist`, slowly.
use std::path::Path;

fn checkout(tag: &str) -> std::path::PathBuf {
    let repo = std::env::temp_dir().join(format!("rig-ts.{}.{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&repo);
    let sdk = repo.join("sdks/typescript");
    for dir in [
        "src/generated",
        "scripts",
        "test/conformance",
        "test/support",
        "node_modules/dep",
    ] {
        std::fs::create_dir_all(sdk.join(dir)).unwrap();
    }
    std::fs::create_dir_all(repo.join("api/conformance")).unwrap();
    std::fs::write(repo.join("buf.yaml"), "version: v2\n").unwrap();
    std::fs::write(repo.join("buf.gen.ts.yaml"), "version: v2\n").unwrap();
    std::fs::write(sdk.join("src/index.ts"), "").unwrap();
    std::fs::write(sdk.join("node_modules/dep/index.js"), "").unwrap();
    std::fs::write(sdk.join("src/generated/shared.ts"), "checkout").unwrap();
    std::fs::write(sdk.join("test/conformance/run.mjs"), "").unwrap();
    // Wipes `src/generated` and `dist` and rewrites them, as `scripts/build.mjs` does.
    std::fs::write(
        sdk.join("scripts/build.mjs"),
        r#"import fs from 'node:fs';
fs.rmSync('src/generated', { recursive: true, force: true });
fs.rmSync('dist', { recursive: true, force: true });
fs.mkdirSync('src/generated', { recursive: true });
fs.mkdirSync('dist', { recursive: true });
fs.writeFileSync('src/generated/own.ts', String(process.pid));
await new Promise((r) => setTimeout(r, 700));
if (fs.readdirSync('src/generated').join() !== 'own.ts') process.exit(3);
fs.writeFileSync('dist/index.js', fs.readFileSync('src/generated/own.ts'));
"#,
    )
    .unwrap();
    std::fs::write(
        sdk.join("package.json"),
        r#"{"type":"module","scripts":{"build":"node scripts/build.mjs"}}"#,
    )
    .unwrap();
    repo
}

#[test]
fn concurrent_builds_do_not_touch_the_checkout_or_each_other() {
    let repo = checkout("two");
    let roots: Vec<_> = (0..2)
        .map(|i| std::env::temp_dir().join(format!("rig-ts.{}.out{i}", std::process::id())))
        .collect();
    let built: Vec<_> = std::thread::scope(|scope| {
        let handles: Vec<_> = roots
            .iter()
            .map(|root| scope.spawn(|| nestlet_rig::ts_runner::build(&repo, root)))
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let dirs: Vec<_> = built.into_iter().map(|r| r.unwrap()).collect();
    assert_ne!(dirs[0], dirs[1]);
    for dir in &dirs {
        let own = std::fs::read_to_string(dir.join("src/generated/own.ts")).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("dist/index.js")).unwrap(),
            own
        );
        assert!(!dir.join("src/generated/shared.ts").exists());
        assert!(dir.join("test/conformance/run.mjs").exists());
        // Same installed packages as the checkout, not a copy.
        assert!(dir.join("node_modules/dep/index.js").exists());
    }
    let sdk = repo.join("sdks/typescript");
    assert_eq!(
        std::fs::read_to_string(sdk.join("src/generated/shared.ts")).unwrap(),
        "checkout"
    );
    assert!(!sdk.join("dist").exists());
    for root in &roots {
        std::fs::remove_dir_all(root).unwrap();
    }
    assert!(Path::new(&sdk.join("node_modules/dep/index.js")).exists());
    std::fs::remove_dir_all(repo).unwrap();
}

const LIMIT: std::time::Duration = std::time::Duration::from_secs(30);

/// Ends the coordinator and the build's process (pid when known) even when an assertion fails.
struct Killing(std::process::Child, i32);

impl Drop for Killing {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
        if self.1 > 0 {
            unsafe { libc::kill(self.1, libc::SIGKILL) };
        }
    }
}

const ROLE: &str = "RIG_TS_COORDINATOR";

/// Re-run as the coordinator of the test below: a run directory and a build that never ends.
#[test]
fn coordinator_role() {
    let Some(parent) = std::env::var_os(ROLE) else {
        return;
    };
    let repo = checkout("role");
    let sdk = repo.join("sdks/typescript");
    // Announces itself inside the copy, then keeps building.
    let script = std::fs::read_to_string(sdk.join("scripts/build.mjs")).unwrap();
    std::fs::write(
        sdk.join("scripts/build.mjs"),
        script.replace(
            "await new Promise((r) => setTimeout(r, 700));",
            "fs.writeFileSync('../../started', String(process.pid));\nawait new Promise((r) => setTimeout(r, 60000));",
        ),
    )
    .unwrap();
    let dir = nestlet_rig::rundir::RunDir::create(Path::new(&parent), "run").unwrap();
    let _ = nestlet_rig::ts_runner::build(&repo, &dir.path().join("ts"));
}

#[test]
fn a_build_survives_the_sweep_after_its_coordinator_is_killed() {
    let parent = std::env::temp_dir().join(format!("rig-ts.{}.killed", std::process::id()));
    let _ = std::fs::remove_dir_all(&parent);
    let started_at = std::time::Instant::now();
    let mut coordinator = Killing(
        std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "coordinator_role", "--nocapture"])
            .env(ROLE, &parent)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap(),
        0,
    );
    let started = || -> Option<(std::path::PathBuf, i32)> {
        let dir = std::fs::read_dir(&parent).ok()?.flatten().find_map(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("run-")
                .then(|| e.path())
        })?;
        let pid = std::fs::read_to_string(dir.join("ts/started")).ok()?;
        Some((dir, pid.trim().parse().ok()?))
    };
    let (dir, node) = loop {
        if let Some(found) = started() {
            break found;
        }
        assert!(started_at.elapsed() < LIMIT, "the build never started");
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    coordinator.1 = node;
    coordinator.0.kill().unwrap();
    coordinator.0.wait().unwrap();
    // The build is still running in the copy, so a new run's sweep must leave it.
    drop(nestlet_rig::rundir::RunDir::create(&parent, "run").unwrap());
    assert!(dir.join("ts/sdks/typescript/scripts/build.mjs").exists());
    unsafe { libc::kill(node, libc::SIGKILL) };
    let mut gone = false;
    for _ in 0..200 {
        drop(nestlet_rig::rundir::RunDir::create(&parent, "run").unwrap());
        if !dir.exists() {
            gone = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(gone, "nothing holds the copy any more");
    std::fs::remove_dir_all(parent).unwrap();
}
