//! A private, built copy of the TypeScript SDK for one run. `npm run build` regenerates
//! `src/generated` and rewrites `dist`, so concurrent runs must not build in the checkout.
//!
//! The copy holds what the build and the runner read, at the same relative paths: `api/`, `buf*.yaml`
//! and from `sdks/typescript` the manifests, the sources (without `generated`), the scripts and the
//! conformance runner. `node_modules` is a symlink to the installed one, so versions are the checkout's.

use std::path::{Path, PathBuf};

const SDK: &str = "sdks/typescript";

/// Copies `from` to `to`, leaving out the entries `skip` names (by path relative to `from`).
fn copy(from: &Path, to: &Path, skip: &dyn Fn(&Path) -> bool) -> Result<(), String> {
    fn go(
        root: &Path,
        from: &Path,
        to: &Path,
        skip: &dyn Fn(&Path) -> bool,
    ) -> std::io::Result<()> {
        std::fs::create_dir_all(to)?;
        for entry in std::fs::read_dir(from)? {
            let entry = entry?;
            let path = entry.path();
            if skip(path.strip_prefix(root).unwrap_or(&path)) {
                continue;
            }
            let target = to.join(entry.file_name());
            if path.is_dir() {
                go(root, &path, &target, skip)?;
            } else {
                std::fs::copy(&path, &target)?;
            }
        }
        Ok(())
    }
    go(from, from, to, skip).map_err(|e| format!("copying {}: {e}", from.display()))
}

/// Lays the copy out under `root`, builds it with `npm run build` and returns its SDK directory,
/// where the runner is started.
pub fn build(repo: &Path, root: &Path) -> Result<PathBuf, String> {
    let source = repo.join(SDK);
    let modules = std::fs::canonicalize(source.join("node_modules")).map_err(|e| {
        format!(
            "{}: {e} (run `npm ci` in {SDK})",
            source.join("node_modules").display()
        )
    })?;
    let sdk = root.join(SDK);
    copy(&repo.join("api"), &root.join("api"), &|_| false)?;
    for entry in std::fs::read_dir(repo)
        .map_err(|e| e.to_string())?
        .flatten()
    {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with("buf") && name.ends_with(".yaml") {
            std::fs::copy(entry.path(), root.join(&name)).map_err(|e| format!("{name}: {e}"))?;
        }
    }
    std::fs::create_dir_all(&sdk).map_err(|e| e.to_string())?;
    for entry in std::fs::read_dir(&source)
        .map_err(|e| e.to_string())?
        .flatten()
    {
        let name = entry.file_name().to_string_lossy().into_owned();
        let is_file = entry.path().is_file();
        if is_file
            && (name.ends_with(".json") || name.ends_with(".ts"))
            && !name.starts_with("conformance-report")
        {
            std::fs::copy(entry.path(), sdk.join(&name)).map_err(|e| format!("{name}: {e}"))?;
        }
    }
    copy(&source.join("src"), &sdk.join("src"), &|p| {
        p == Path::new("generated")
    })?;
    copy(&source.join("scripts"), &sdk.join("scripts"), &|_| false)?;
    for dir in ["test/conformance", "test/support"] {
        copy(&source.join(dir), &sdk.join(dir), &|_| false)?;
    }
    std::os::unix::fs::symlink(modules, sdk.join("node_modules")).map_err(|e| e.to_string())?;
    let mut npm = std::process::Command::new("npm");
    npm.args(["run", "build"])
        .current_dir(&sdk)
        .stdout(std::process::Stdio::null());
    // npm, buf and tsdown write into the copy: they hold it even if this process is killed.
    crate::rundir::keep_alive(&mut npm, &[&sdk]);
    let status = npm.status().map_err(|e| format!("npm run build: {e}"))?;
    if !status.success() {
        return Err(format!("npm run build failed ({status})"));
    }
    Ok(sdk)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_copy_leaves_generated_and_shared_modules_alone() {
        let base = std::env::temp_dir().join(format!("rig-ts-copy.{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let src = base.join("src");
        std::fs::create_dir_all(src.join("generated")).unwrap();
        std::fs::create_dir_all(src.join("client")).unwrap();
        std::fs::write(src.join("generated/stale.ts"), "x").unwrap();
        std::fs::write(src.join("client/a.ts"), "a").unwrap();
        copy(&src, &base.join("out"), &|p| p == Path::new("generated")).unwrap();
        assert!(base.join("out/client/a.ts").exists());
        assert!(!base.join("out/generated").exists());
        std::fs::remove_dir_all(base).unwrap();
    }
}
