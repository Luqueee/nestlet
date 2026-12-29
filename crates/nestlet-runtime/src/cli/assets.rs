//! The guest assets `nestlet daemon install` installs: the manifest compiled into the binary, the
//! download or copy that fills a staging directory, and the atomic move into
//! `guest/<version>/`.
//!
//! The digests are pinned in the binary, so the download location is not trusted. While the
//! manifest still holds placeholder digests (no release published its assets yet) nothing is
//! downloaded, and a local `--assets` directory is accepted unverified.

use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::{install, registry};

const MANIFEST: &str = include_str!("../../guest-assets.json");
/// The digest of a file whose release has not been published.
const PLACEHOLDER: &str = "0000000000000000000000000000000000000000000000000000000000000000";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Manifest {
    version: String,
    /// Where the files of one version live; `{version}` stands for it and the file name follows.
    base_url: String,
    files: Vec<Entry>,
    /// The files of a macOS host, which come in its archive. The digest of a raw disk leaves its
    /// holes out (`sparse`).
    #[serde(default)]
    aarch64_files: Vec<Entry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    name: String,
    size: u64,
    sha256: String,
}

pub(super) enum Source<'a> {
    /// Download from the manifest's URL.
    Download,
    /// Copy from a local directory holding the guest files.
    Directory(&'a Path),
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Outcome {
    /// Already installed and matching the pinned digests; nothing was fetched.
    Current,
    /// Installed; `verified` is false when the manifest has no real digests to check against.
    Installed { verified: bool },
}

fn invalid(text: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, text.into())
}

impl Manifest {
    /// The manifest of this binary. Debug builds (the integration tests) read the file named by
    /// `NESTLET_TEST_GUEST_MANIFEST` instead, so those tests need no 18 MB of real assets; release
    /// builds ignore it.
    pub(super) fn embedded() -> io::Result<Self> {
        #[cfg(debug_assertions)]
        let text = match std::env::var_os("NESTLET_TEST_GUEST_MANIFEST") {
            Some(path) => fs::read_to_string(path)?,
            None => MANIFEST.to_owned(),
        };
        #[cfg(not(debug_assertions))]
        let text = MANIFEST;
        let manifest = Self::parse(&text)?;
        if manifest.version != install::VERSION {
            return Err(invalid(format!(
                "guest-assets.json is for nestlet {}, this is {}",
                manifest.version,
                install::VERSION
            )));
        }
        Ok(manifest)
    }

    fn parse(text: &str) -> io::Result<Self> {
        let mut manifest: Self = serde_json::from_str(text)
            .map_err(|error| invalid(format!("invalid guest-assets.json: {error}")))?;
        if cfg!(target_os = "macos") {
            manifest.files = std::mem::take(&mut manifest.aarch64_files);
        }
        let names: Vec<_> = manifest.files.iter().map(|f| f.name.as_str()).collect();
        if names != install::GUEST_FILES {
            return Err(invalid(format!(
                "guest-assets.json must list exactly {}",
                install::GUEST_FILES.join(", ")
            )));
        }
        let hex =
            |s: &str| s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        if !manifest.files.iter().all(|f| hex(&f.sha256)) || !manifest.base_url.ends_with('/') {
            return Err(invalid(
                "guest-assets.json needs lowercase SHA-256 digests and a base_url ending in `/`",
            ));
        }
        Ok(manifest)
    }

    /// Whether the digests are real: every file has a size and a digest other than the placeholder.
    pub(super) fn published(&self) -> bool {
        self.files
            .iter()
            .all(|f| f.size > 0 && f.sha256 != PLACEHOLDER)
    }

    fn url(&self, name: &str) -> String {
        format!(
            "{}{name}",
            self.base_url.replace("{version}", &self.version)
        )
    }
}

/// A file being written: its size and digest are computed as the bytes go by.
struct Staged {
    file: File,
    hasher: Sha256,
    written: u64,
}

impl Staged {
    fn create(path: &Path) -> io::Result<Self> {
        Ok(Self {
            file: File::create(path)?,
            hasher: Sha256::new(),
            written: 0,
        })
    }

    fn write(&mut self, bytes: &[u8], limit: Option<u64>) -> io::Result<()> {
        self.written += bytes.len() as u64;
        if limit.is_some_and(|limit| self.written > limit) {
            return Err(invalid("larger than the pinned size"));
        }
        self.hasher.update(bytes);
        self.file.write_all(bytes)
    }

    /// Flush the file and compare it with `entry` when `verify` holds.
    fn finish(self, entry: &Entry, verify: bool) -> io::Result<()> {
        self.file.sync_all()?;
        if !verify {
            return Ok(());
        }
        if self.written != entry.size {
            return Err(invalid(format!(
                "size {} does not match the pinned {}",
                self.written, entry.size
            )));
        }
        if hex(self.hasher) != entry.sha256 {
            return Err(invalid("SHA-256 does not match the pinned digest"));
        }
        Ok(())
    }
}

fn hex(hasher: Sha256) -> String {
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn named(entry: &Entry) -> impl Fn(io::Error) -> io::Error + '_ {
    move |error| io::Error::new(error.kind(), format!("{}: {error}", entry.name))
}

/// The first guest file that is not in `dir` as the manifest has it.
fn mismatch<'a>(dir: &Path, manifest: &'a Manifest) -> Option<&'a str> {
    let is_pinned = |entry: &Entry| -> io::Result<bool> {
        let mut file = File::open(dir.join(&entry.name))?;
        let mut hasher = Sha256::new();
        if file.metadata()?.len() != entry.size {
            return Ok(false);
        }
        if entry.name.ends_with(".raw") {
            crate::sparse::hash_blocks(&mut hasher, &file)?;
        } else {
            io::copy(&mut file, &mut hasher)?;
        }
        Ok(hex(hasher) == entry.sha256)
    };
    manifest
        .files
        .iter()
        .find(|entry| !is_pinned(entry).unwrap_or(false))
        .map(|entry| entry.name.as_str())
}

/// Whether the guest files in `dir` are the ones this binary pins. A binary whose manifest holds
/// placeholder digests (a build that has no published assets) cannot check and accepts them.
pub(crate) fn verify_dir(dir: &Path) -> io::Result<()> {
    let manifest = Manifest::embedded()?;
    if manifest.published()
        && let Some(name) = mismatch(dir, &manifest)
    {
        return Err(invalid(format!(
            "the guest assets in {} are not the ones pinned by nestletd {}: {name} differs",
            dir.display(),
            install::VERSION
        )));
    }
    Ok(())
}

/// Swap the staged directory in for `target`, restoring the previous one if the swap fails.
fn replace(stage: PathBuf, target: &Path) -> io::Result<()> {
    #[cfg(unix)]
    fs::set_permissions(&stage, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
    let old = target.with_file_name(format!(".{}.old-{}", install::VERSION, std::process::id()));
    let had_previous = target.exists();
    if had_previous {
        let _ = fs::remove_dir_all(&old);
        fs::rename(target, &old)?;
    }
    if let Err(error) = fs::rename(&stage, target) {
        if had_previous {
            let _ = fs::rename(&old, target);
        }
        let _ = fs::remove_dir_all(&stage);
        return Err(error);
    }
    if had_previous {
        let _ = fs::remove_dir_all(&old);
    }
    Ok(())
}

/// Install the guest assets into the directory `target`. Nothing is moved into place before every file
/// matched; any failure removes the staging directory and leaves a previous installation as it
/// was.
pub(super) async fn install(
    manifest: &Manifest,
    target: &Path,
    source: Source<'_>,
) -> io::Result<Outcome> {
    let root = target.parent().expect("a guest directory has a parent");
    let published = manifest.published();
    if matches!(source, Source::Download) {
        if !published {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!(
                    "no published guest assets for version {}; use --assets DIR",
                    manifest.version
                ),
            ));
        }
        if mismatch(target, manifest).is_none() {
            return Ok(Outcome::Current);
        }
    }
    fs::create_dir_all(root)?;
    let stage = tempfile::Builder::new()
        .prefix(".setup-")
        .tempdir_in(root)?;
    for entry in &manifest.files {
        let mut staged = Staged::create(&stage.path().join(&entry.name)).map_err(named(entry))?;
        let limit = published.then_some(entry.size);
        match &source {
            Source::Download => {
                println!("downloading {} ({} bytes)", entry.name, entry.size);
                registry::download(&manifest.url(&entry.name), None, |chunk| {
                    staged.write(chunk, limit)
                })
                .await
            }
            Source::Directory(dir) => (|| {
                let mut file = File::open(dir.join(&entry.name))?;
                let mut buffer = vec![0; 1 << 20];
                loop {
                    let n = file.read(&mut buffer)?;
                    if n == 0 {
                        return Ok(());
                    }
                    staged.write(&buffer[..n], limit)?;
                }
            })(),
        }
        .and_then(|()| staged.finish(entry, published))
        .map_err(named(entry))?;
    }
    replace(stage.keep(), target)?;
    Ok(Outcome::Installed {
        verified: published,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guest_files_that_are_not_the_pinned_ones_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        for name in install::GUEST_FILES {
            fs::write(dir.path().join(name), b"not the asset").unwrap();
        }
        let error = verify_dir(dir.path()).unwrap_err().to_string();
        assert!(error.contains("not the ones pinned"), "{error}");
        assert!(error.contains(&dir.path().display().to_string()), "{error}");
    }

    #[test]
    fn the_embedded_manifest_is_valid_for_this_version() {
        let manifest = Manifest::embedded().unwrap();
        assert_eq!(manifest.version, install::VERSION);
        // A binary is released only with the digests of the published files (`bun run guest:pin`).
        assert!(manifest.published());
        assert!(
            manifest
                .url("kernel")
                .ends_with(&format!("/v{}/kernel", install::VERSION))
        );
    }
}

/// A macOS host installs no guest files.
#[cfg(all(test, target_os = "linux"))]
mod install_tests {
    use super::*;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    const CONTENT: [&str; 5] = [
        "kernel bytes",
        "initramfs bytes",
        "boot bytes",
        "blank bytes",
        "firmware bytes",
    ];

    fn digest(bytes: &[u8]) -> String {
        Sha256::digest(bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    fn manifest(base: &str, content: &[&str; 5]) -> Manifest {
        let files: Vec<_> = install::GUEST_FILES
            .iter()
            .zip(content)
            .map(|(name, body)| {
                serde_json::json!({ "name": name, "size": body.len(), "sha256": digest(body.as_bytes()) })
            })
            .collect();
        Manifest::parse(
            &serde_json::json!({ "version": install::VERSION, "base_url": base, "files": files })
                .to_string(),
        )
        .unwrap()
    }

    /// Serves `/<name>` from `content`, counting the requests it answers.
    async fn serve(
        content: [&'static str; 5],
    ) -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!(
            "http://127.0.0.1:{}/dl/",
            listener.local_addr().unwrap().port()
        );
        let count = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = count.clone();
        tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                let seen = seen.clone();
                tokio::spawn(async move {
                    let mut request = Vec::new();
                    let mut buffer = [0; 1024];
                    while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                        let n = stream.read(&mut buffer).await.unwrap();
                        if n == 0 {
                            return;
                        }
                        request.extend_from_slice(&buffer[..n]);
                    }
                    seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let line = String::from_utf8_lossy(&request);
                    let path = line.split_whitespace().nth(1).unwrap().to_owned();
                    let body = install::GUEST_FILES
                        .iter()
                        .position(|name| path == format!("/dl/{name}"))
                        .map(|i| content[i]);
                    let reply = match body {
                        Some(body) => format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        ),
                        None => "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
                    };
                    let _ = stream.write_all(reply.as_bytes()).await;
                });
            }
        });
        (base, count)
    }

    fn listing(dir: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[tokio::test]
    async fn download_verifies_installs_and_is_idempotent() {
        let (base, requests) = serve(CONTENT).await;
        let manifest = manifest(&base, &CONTENT);
        let data = tempfile::tempdir().unwrap();
        let outcome = install(
            &manifest,
            &install::guest_dir(data.path()),
            Source::Download,
        )
        .await
        .unwrap();
        assert_eq!(outcome, Outcome::Installed { verified: true });
        let target = install::guest_dir(data.path());
        for (name, body) in install::GUEST_FILES.iter().zip(CONTENT) {
            assert_eq!(fs::read_to_string(target.join(name)).unwrap(), body);
        }
        assert_eq!(listing(target.parent().unwrap()), [install::VERSION]);
        assert_eq!(requests.load(std::sync::atomic::Ordering::SeqCst), 5);
        let again = install(
            &manifest,
            &install::guest_dir(data.path()),
            Source::Download,
        )
        .await
        .unwrap();
        assert_eq!(again, Outcome::Current);
        assert_eq!(
            requests.load(std::sync::atomic::Ordering::SeqCst),
            5,
            "nothing re-downloaded"
        );
    }

    #[tokio::test]
    async fn a_digest_mismatch_installs_nothing_and_keeps_the_previous_install() {
        let mut served = CONTENT;
        served[2] = "tampered boot";
        let (base, _) = serve(served).await;
        let manifest = manifest(&base, &CONTENT);
        let data = tempfile::tempdir().unwrap();
        let error = install(
            &manifest,
            &install::guest_dir(data.path()),
            Source::Download,
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("boot.qcow2"), "{error}");
        assert_eq!(
            listing(&data.path().join("nestlet/guest")),
            Vec::<String>::new()
        );

        let target = install::guest_dir(data.path());
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("kernel"), "previous").unwrap();
        install(
            &manifest,
            &install::guest_dir(data.path()),
            Source::Download,
        )
        .await
        .unwrap_err();
        assert_eq!(
            fs::read_to_string(target.join("kernel")).unwrap(),
            "previous"
        );
        assert_eq!(listing(target.parent().unwrap()), [install::VERSION]);
    }

    #[tokio::test]
    async fn a_missing_release_file_fails_naming_it() {
        let (base, _) = serve(CONTENT).await;
        let mut manifest = manifest(&base, &CONTENT);
        manifest.base_url = format!("{}other/", base.trim_end_matches("dl/"));
        let data = tempfile::tempdir().unwrap();
        let error = install(
            &manifest,
            &install::guest_dir(data.path()),
            Source::Download,
        )
        .await
        .unwrap_err();
        assert!(error.to_string().starts_with("kernel: "), "{error}");
    }

    #[tokio::test]
    async fn placeholder_digests_refuse_a_download_and_accept_a_directory_unverified() {
        let files: Vec<_> = install::GUEST_FILES
            .iter()
            .map(|name| serde_json::json!({ "name": name, "size": 0, "sha256": PLACEHOLDER }))
            .collect();
        let placeholder = Manifest::parse(
            &serde_json::json!({ "version": install::VERSION, "base_url": "http://127.0.0.1:1/", "files": files })
                .to_string(),
        )
        .unwrap();
        assert!(!placeholder.published());
        let data = tempfile::tempdir().unwrap();
        let error = install(
            &placeholder,
            &install::guest_dir(data.path()),
            Source::Download,
        )
        .await
        .unwrap_err();
        assert!(
            error.to_string().contains("no published guest assets"),
            "{error}"
        );
        assert!(error.to_string().contains("--assets DIR"), "{error}");
        assert!(!data.path().join("nestlet").exists());

        let local = tempfile::tempdir().unwrap();
        for (name, body) in install::GUEST_FILES.iter().zip(CONTENT) {
            fs::write(local.path().join(name), body).unwrap();
        }
        let outcome = install(
            &placeholder,
            &install::guest_dir(data.path()),
            Source::Directory(local.path()),
        )
        .await
        .unwrap();
        assert_eq!(outcome, Outcome::Installed { verified: false });
        let target = install::guest_dir(data.path());
        assert_eq!(
            fs::read_to_string(target.join("blank.qcow2")).unwrap(),
            "blank bytes"
        );
    }

    #[tokio::test]
    async fn a_directory_is_checked_against_real_digests() {
        let manifest = manifest("http://127.0.0.1:1/", &CONTENT);
        let local = tempfile::tempdir().unwrap();
        for (name, body) in install::GUEST_FILES.iter().zip(CONTENT) {
            fs::write(local.path().join(name), body).unwrap();
        }
        let data = tempfile::tempdir().unwrap();
        let outcome = install(
            &manifest,
            &install::guest_dir(data.path()),
            Source::Directory(local.path()),
        )
        .await
        .unwrap();
        assert_eq!(outcome, Outcome::Installed { verified: true });
        fs::write(local.path().join("kernel"), "other").unwrap();
        let error = install(
            &manifest,
            &install::guest_dir(data.path()),
            Source::Directory(local.path()),
        )
        .await
        .unwrap_err();
        assert!(error.to_string().starts_with("kernel: "), "{error}");
        let target = install::guest_dir(data.path());
        assert_eq!(
            fs::read_to_string(target.join("kernel")).unwrap(),
            "kernel bytes"
        );
        fs::remove_file(local.path().join("kernel")).unwrap();
        install(
            &manifest,
            &install::guest_dir(data.path()),
            Source::Directory(local.path()),
        )
        .await
        .unwrap_err();
    }
}
