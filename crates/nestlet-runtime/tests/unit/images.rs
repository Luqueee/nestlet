use std::io::ErrorKind;
use std::time::Duration;

use nestlet_images::GuestArch;
use sha2::{Digest, Sha256};

use super::*;
use crate::Actor;

struct Dir(PathBuf);

impl Dir {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("nestlet-images-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    /// Files staged and not cleaned up: in `tmp` (what older hosts left) and in the staging
    /// directory of every live catalog.
    fn staged(&self) -> usize {
        let sessions = fs::read_dir(self.0.join("images/sessions")).unwrap();
        let inside: usize = sessions
            .flatten()
            .filter(|entry| entry.path().is_dir())
            .map(|entry| fs::read_dir(entry.path()).unwrap().count())
            .sum();
        fs::read_dir(self.0.join("images/tmp")).unwrap().count() + inside
    }

    fn catalog(&self) -> ImageCatalog {
        ImageCatalog::open(&self.0, ImageLimits::default()).unwrap()
    }

    /// Write `bytes` as a file and return its path.
    fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.0.join(name);
        fs::write(&path, bytes).unwrap();
        path
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn sha(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// One tar entry, written byte by byte so that unsafe names and kinds can be built.
enum Entry<'a> {
    File(&'a str, &'a [u8]),
    Dir(&'a str),
    Symlink(&'a str, &'a str),
    Hardlink(&'a str, &'a str),
    Device(&'a str),
}

fn tar_bytes(entries: &[Entry]) -> Vec<u8> {
    let mut out = Vec::new();
    for entry in entries {
        let (name, kind, link, body): (&str, u8, &str, &[u8]) = match entry {
            Entry::File(n, b) => (n, b'0', "", b),
            Entry::Dir(n) => (n, b'5', "", b""),
            Entry::Symlink(n, t) => (n, b'2', t, b""),
            Entry::Hardlink(n, t) => (n, b'1', t, b""),
            Entry::Device(n) => (n, b'3', "", b""),
        };
        let mut header = tar::Header::new_old();
        {
            let old = header.as_old_mut();
            old.name[..name.len()].copy_from_slice(name.as_bytes());
            old.linkname[..link.len()].copy_from_slice(link.as_bytes());
        }
        header.set_mode(0o644);
        header.set_uid(0);
        header.set_gid(0);
        header.set_mtime(0);
        header.set_size(body.len() as u64);
        header.set_entry_type(tar::EntryType::new(kind));
        header.set_cksum();
        out.extend_from_slice(header.as_bytes());
        out.extend_from_slice(body);
        out.resize(out.len().div_ceil(512) * 512, 0);
    }
    out.resize(out.len() + 1024, 0);
    out
}

fn blob(name: &str, body: &[u8]) -> (String, Vec<u8>) {
    (format!("blobs/sha256/{name}"), body.to_vec())
}

/// An OCI layout archive of uncompressed layers, with its manifest digest.
pub(crate) fn archive(layers: &[Vec<u8>], created: &str) -> (Vec<u8>, String) {
    let diff_ids: Vec<String> = layers
        .iter()
        .map(|l| format!("sha256:{}", sha(l)))
        .collect();
    let config = serde_json::json!({
        "created": created,
        "architecture": GuestArch::native().oci_name(),
        "os": "linux",
        "config": { "Env": ["A=1"] },
        "rootfs": { "type": "layers", "diff_ids": diff_ids },
    })
    .to_string();
    let descriptor = |media: &str, body: &[u8]| serde_json::json!({ "mediaType": media, "digest": format!("sha256:{}", sha(body)), "size": body.len() });
    let manifest = serde_json::json!({
        "schemaVersion": 2,
        "mediaType": "application/vnd.oci.image.manifest.v1+json",
        "config": descriptor("application/vnd.oci.image.config.v1+json", config.as_bytes()),
        "layers": layers.iter().map(|l| descriptor("application/vnd.oci.image.layer.v1.tar", l)).collect::<Vec<_>>(),
    })
    .to_string();
    let index = serde_json::json!({
        "schemaVersion": 2,
        "manifests": [descriptor("application/vnd.oci.image.manifest.v1+json", manifest.as_bytes())],
    })
    .to_string();
    let mut files = vec![
        (
            "oci-layout".to_owned(),
            br#"{"imageLayoutVersion":"1.0.0"}"#.to_vec(),
        ),
        ("index.json".to_owned(), index.into_bytes()),
        blob(&sha(config.as_bytes()), config.as_bytes()),
        blob(&sha(manifest.as_bytes()), manifest.as_bytes()),
    ];
    files.extend(layers.iter().map(|l| blob(&sha(l), l)));
    let mut entries = vec![Entry::Dir("blobs/"), Entry::Dir("blobs/sha256/")];
    entries.extend(files.iter().map(|(n, b)| Entry::File(n, b)));
    (
        tar_bytes(&entries),
        format!("sha256:{}", sha(manifest.as_bytes())),
    )
}

pub(crate) fn rootfs() -> Vec<u8> {
    tar_bytes(&[
        Entry::Dir("etc/"),
        Entry::File("etc/hostname", b"nestlet\n"),
        Entry::Symlink("etc/localtime", "/usr/share/zoneinfo/UTC"),
        Entry::Symlink("bin/sh", "../usr/bin/dash"),
        Entry::Hardlink("etc/hostname2", "etc/hostname"),
    ])
}

/// An uncompressed layer of files (`None` body is an empty file) for the tests of commits.
pub(crate) fn layer(files: &[(&str, Option<&[u8]>)]) -> Vec<u8> {
    let entries: Vec<Entry> = files
        .iter()
        .map(|(name, body)| Entry::File(name, body.unwrap_or(b"")))
        .collect();
    tar_bytes(&entries)
}

pub(crate) const CREATED: &str = "2024-01-02T03:04:05Z";

#[test]
fn an_archive_is_verified_loaded_tagged_listed_and_inspected() {
    let dir = Dir::new("load");
    let catalog = dir.catalog();
    let (bytes, digest) = archive(&[rootfs()], CREATED);
    let info = catalog
        .load(&dir.file("a.tar", &bytes), Some("App"), Actor::Unrestricted)
        .unwrap_err();
    // Tags are lower case: the failure leaves nothing behind.
    assert_eq!(info.kind(), ErrorKind::InvalidInput);
    assert!(catalog.list().unwrap().is_empty());
    let info = catalog
        .load(&dir.file("a.tar", &bytes), Some("app"), Actor::Unrestricted)
        .unwrap();
    assert_eq!(info.digest, digest);
    assert_eq!(info.tags, ["app:latest"]);
    assert_eq!(
        (info.os.as_str(), info.architecture.as_str()),
        ("linux", GuestArch::native().oci_name())
    );
    assert_eq!(info.created_unix_ms, 1_704_164_645_000);
    let detail = catalog.inspect("app").unwrap();
    assert_eq!(detail.layers.len(), 1);
    assert_eq!(detail.layers[0].size, rootfs().len() as u64);
    // The size counts the layers and the config.
    assert!(info.size_bytes > detail.layers[0].size);
    let config: serde_json::Value = serde_json::from_str(&detail.config_json).unwrap();
    assert_eq!(config["config"]["Env"][0], "A=1");
    // By digest, by tag with an explicit version and by the normalized form.
    for reference in [digest.as_str(), "app", "app:latest"] {
        assert_eq!(catalog.inspect(reference).unwrap().info.digest, digest);
    }
    // The same archive again changes nothing.
    assert_eq!(
        catalog
            .load(&dir.file("a.tar", &bytes), None, Actor::Unrestricted)
            .unwrap()
            .digest,
        digest
    );
    assert_eq!(catalog.list().unwrap().len(), 1);
    assert_eq!(dir.staged(), 0);
}

#[test]
fn a_saved_image_loads_elsewhere_with_the_same_digest() {
    let dir = Dir::new("roundtrip");
    let catalog = dir.catalog();
    let (bytes, digest) = archive(
        &[rootfs(), tar_bytes(&[Entry::File("app", b"v2")])],
        CREATED,
    );
    catalog
        .load(
            &dir.file("a.tar", &bytes),
            Some("app:1"),
            Actor::Unrestricted,
        )
        .unwrap();
    let mut saved = Vec::new();
    catalog.save("app:1", &mut saved).unwrap();
    // Saving is reproducible.
    let mut again = Vec::new();
    catalog.save(&digest, &mut again).unwrap();
    assert_eq!(saved, again);
    let other = Dir::new("roundtrip-other");
    let loaded = other
        .catalog()
        .load(&other.file("s.tar", &saved), None, Actor::Unrestricted)
        .unwrap();
    assert_eq!(loaded.digest, digest);
    assert_eq!(other.catalog().inspect(&digest).unwrap().layers.len(), 2);
}

#[test]
fn a_digest_mismatch_adds_nothing_and_leaves_earlier_images_alone() {
    let dir = Dir::new("mismatch");
    let catalog = dir.catalog();
    let (good, digest) = archive(&[rootfs()], CREATED);
    catalog
        .load(
            &dir.file("good.tar", &good),
            Some("keep"),
            Actor::Unrestricted,
        )
        .unwrap();
    // Flip one byte of the layer inside the archive.
    let layer = rootfs();
    let mut bad = good.clone();
    let at = bad
        .windows(layer.len())
        .position(|w| w == layer.as_slice())
        .unwrap()
        + 600;
    bad[at] ^= 1;
    let (other, _) = archive(&[tar_bytes(&[Entry::File("x", b"y")])], CREATED);
    for corrupt in [bad, other[..other.len() / 2].to_vec()] {
        let error = catalog
            .load(
                &dir.file("bad.tar", &corrupt),
                Some("new"),
                Actor::Unrestricted,
            )
            .unwrap_err();
        assert!(
            error.to_string().contains("verification failed")
                || error.kind() != ErrorKind::NotFound,
            "{error}"
        );
    }
    let listed = catalog.list().unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].digest, digest);
    assert_eq!(
        catalog.inspect("new").unwrap_err().kind(),
        ErrorKind::NotFound
    );
    assert_eq!(dir.staged(), 0);
}

#[test]
fn unsafe_layer_entries_and_foreign_archives_are_rejected() {
    let dir = Dir::new("unsafe");
    let catalog = dir.catalog();
    let escapes: [Entry; 6] = [
        Entry::File("../evil", b"x"),
        Entry::File("/etc/evil", b"x"),
        Entry::Symlink("a/link", "../../../etc"),
        Entry::Hardlink("h", "/etc/passwd"),
        Entry::Device("etc/null"),
        Entry::File("a/../../evil", b"x"),
    ];
    for entry in escapes {
        let (bytes, _) = archive(&[tar_bytes(&[entry])], CREATED);
        let error = catalog
            .load(
                &dir.file("u.tar", &bytes),
                Some("evil"),
                Actor::Unrestricted,
            )
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidInput);
        assert!(
            error.to_string().starts_with("image verification failed:"),
            "{error}"
        );
        let (reason, metadata) = crate::host_grpc::reason::details(
            &crate::host_grpc::reason::from_io(tonic::Code::InvalidArgument, &error),
        )
        .unwrap();
        assert_eq!(reason, "image_verification_failed");
        assert!(metadata.is_empty());
    }
    // A confined relative link and an absolute link are fine (see `rootfs`).
    assert!(catalog.list().unwrap().is_empty());
    // Entries that are not part of an OCI layout, links and traversal at the archive level.
    for foreign in [
        tar_bytes(&[Entry::File("manifest.json", b"[]")]),
        tar_bytes(&[Entry::Symlink("index.json", "/etc/passwd")]),
        tar_bytes(&[Entry::File("../index.json", b"{}")]),
        tar_bytes(&[Entry::File("blobs/sha256/../../x", b"{}")]),
    ] {
        let error = catalog
            .load(&dir.file("f.tar", &foreign), None, Actor::Unrestricted)
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidInput, "{error}");
    }
    assert!(catalog.list().unwrap().is_empty());
    assert_eq!(dir.staged(), 0);
}

#[test]
fn an_archive_over_the_limit_is_refused() {
    let dir = Dir::new("limit");
    let catalog = ImageCatalog::open(
        &dir.0,
        ImageLimits {
            max_archive_bytes: 4096,
            max_archive_entries: 100,
        },
    )
    .unwrap();
    let (bytes, _) = archive(&[rootfs()], CREATED);
    let error = catalog
        .load(&dir.file("big.tar", &bytes), None, Actor::Unrestricted)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::StorageFull);
    assert!(catalog.list().unwrap().is_empty());
}

#[test]
fn tags_move_without_touching_content_and_remove_respects_pins() {
    let dir = Dir::new("tags");
    let catalog = dir.catalog();
    let (one, d1) = archive(&[rootfs()], CREATED);
    let (two, d2) = archive(&[rootfs(), tar_bytes(&[Entry::File("n", b"2")])], CREATED);
    catalog
        .load(&dir.file("1.tar", &one), Some("api:1"), Actor::Unrestricted)
        .unwrap();
    catalog
        .load(&dir.file("2.tar", &two), None, Actor::Unrestricted)
        .unwrap();
    // Moving a tag leaves the old content where it was.
    let moved = catalog.tag(&d2, "api:1", Actor::Unrestricted).unwrap();
    assert_eq!(moved.tags, ["api:1"]);
    assert_eq!(catalog.inspect("api:1").unwrap().info.digest, d2);
    let old = catalog.inspect(&d1).unwrap().info;
    assert!(old.tags.is_empty());
    // A pinned image cannot be deleted, and neither pruned.
    let pin = catalog.pin(&d1).unwrap();
    assert_eq!(pin.digest(), d1);
    let error = catalog.remove(&d1, Actor::Unrestricted).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::ResourceBusy);
    assert_eq!(error.to_string(), format!("image in use: {d1}"));
    assert_eq!(
        catalog.prune(Actor::Unrestricted).unwrap(),
        Pruned::default()
    );
    drop(pin);
    // Untagging keeps the content; deleting by digest removes it with its tags.
    let (info, deleted) = catalog.remove("api:1", Actor::Unrestricted).unwrap();
    assert_eq!((info.digest.as_str(), deleted), (d2.as_str(), false));
    assert_eq!(catalog.list().unwrap().len(), 2);
    catalog.tag(&d2, "keep", Actor::Unrestricted).unwrap();
    let pruned = catalog.prune(Actor::Unrestricted).unwrap();
    assert_eq!(pruned.removed, std::slice::from_ref(&d1));
    assert!(pruned.reclaimed_bytes > 0, "{pruned:?}");
    let (_, deleted) = catalog.remove(&d2, Actor::Unrestricted).unwrap();
    assert!(deleted);
    assert!(catalog.list().unwrap().is_empty());
    assert_eq!(
        catalog.inspect("keep").unwrap_err().kind(),
        ErrorKind::NotFound
    );
    assert_eq!(
        catalog.remove(&d1, Actor::Unrestricted).unwrap_err().kind(),
        ErrorKind::NotFound
    );
}

/// Docker's short form: what a pull stores and what a lookup, load, tag or remove resolves.
#[test]
fn references_normalize_to_docker_short_names() {
    for (given, normalized) in [
        ("alpine", "alpine:latest"),
        ("alpine:latest", "alpine:latest"),
        ("docker.io/alpine", "alpine:latest"),
        ("docker.io/library/alpine:latest", "alpine:latest"),
        ("library/alpine:3.20", "alpine:3.20"),
        ("fixture:1", "fixture:1"),
        ("acme/app:1.2", "acme/app:1.2"),
        ("docker.io/acme/app:1.2", "acme/app:1.2"),
        ("docker.io/library/a/b", "library/a/b:latest"),
        ("ghcr.io/acme/app", "ghcr.io/acme/app:latest"),
        ("localhost/app:dev", "localhost/app:dev"),
        ("localhost:5000/app", "localhost:5000/app:latest"),
        (
            "registry.example.com:5000/team/app",
            "registry.example.com:5000/team/app:latest",
        ),
    ] {
        assert_eq!(normalize_tag(given).unwrap(), normalized, "{given}");
    }
}

#[test]
fn every_spelling_of_a_tag_finds_the_same_image_and_old_catalogs_still_resolve() {
    let dir = Dir::new("spellings");
    let catalog = dir.catalog();
    let (bytes, digest) = archive(&[rootfs()], CREATED);
    let file = dir.file("a.tar", &bytes);
    // Stored as a pull stores it (fully qualified) and as a local load names it.
    catalog
        .load(
            &file,
            Some("docker.io/library/alpine:latest"),
            Actor::Unrestricted,
        )
        .unwrap();
    catalog
        .tag(&digest, "fixture:1", Actor::Unrestricted)
        .unwrap();
    for spelling in [
        "alpine",
        "alpine:latest",
        "docker.io/library/alpine:latest",
        "fixture:1",
    ] {
        assert_eq!(
            catalog.inspect(spelling).unwrap().info.digest,
            digest,
            "{spelling}"
        );
        assert!(catalog.contains(spelling).unwrap());
    }
    assert!(!catalog.contains("alpine:3").unwrap());
    assert!(catalog.contains(&format!("alpine@{digest}")).unwrap());
    assert_eq!(
        catalog.inspect(&digest).unwrap().info.tags,
        ["alpine:latest", "fixture:1"]
    );
    // A catalog written before the short form kept the qualified name as its key.
    let legacy = Dir::new("legacy-tags");
    let old = legacy.catalog();
    old.load(&legacy.file("a.tar", &bytes), None, Actor::Unrestricted)
        .unwrap();
    std::fs::write(
        legacy.0.join("images").join("tags.json"),
        serde_json::json!({"tags": {"docker.io/library/alpine:3": digest}}).to_string(),
    )
    .unwrap();
    assert_eq!(old.inspect("alpine:3").unwrap().info.digest, digest);
    // Removing by another spelling removes that tag only.
    catalog
        .remove("docker.io/library/alpine", Actor::Unrestricted)
        .unwrap();
    assert!(!catalog.contains("alpine").unwrap());
    assert!(catalog.contains("fixture:1").unwrap());
}

#[test]
fn references_are_validated_and_the_host_identity_is_stable() {
    let dir = Dir::new("refs");
    let catalog = dir.catalog();
    for tag in [
        "Upper",
        "",
        "a b",
        "-x",
        "a//b",
        "sha256:abc",
        "x:",
        "x:-y",
        &"n".repeat(256),
    ] {
        assert_eq!(
            normalize_tag(tag).unwrap_err().kind(),
            ErrorKind::InvalidInput,
            "{tag:?}"
        );
    }
    for (given, normalized) in [
        ("api", "api:latest"),
        ("api:1", "api:1"),
        ("a/b-c.d:v_1.2", "a/b-c.d:v_1.2"),
    ] {
        assert_eq!(normalize_tag(given).unwrap(), normalized);
    }
    let digest = format!("app@sha256:{}", "0".repeat(64));
    assert!(normalize_tag(&digest).is_err());
    assert_eq!(
        catalog.inspect("sha256:zz").unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    assert_eq!(
        catalog
            .inspect(&format!("sha256:{}", "0".repeat(64)))
            .unwrap_err()
            .kind(),
        ErrorKind::NotFound
    );
    assert_eq!(
        catalog.inspect("absent").unwrap_err().kind(),
        ErrorKind::NotFound
    );
    let id = catalog.host_id().to_owned();
    assert_eq!(id.len(), 32);
    drop(catalog);
    assert_eq!(dir.catalog().host_id(), id);
    assert_ne!(Dir::new("refs-other").catalog().host_id(), id);
}

#[test]
fn staging_left_by_a_crash_is_swept() {
    let dir = Dir::new("sweep");
    drop(dir.catalog());
    fs::create_dir_all(dir.0.join("images/tmp/upload-x.layout/blobs")).unwrap();
    fs::write(dir.0.join("images/tmp/upload-y.tar"), b"x").unwrap();
    drop(dir.catalog());
    assert_eq!(dir.staged(), 0);
}

#[test]
fn a_committed_layer_is_published_over_its_source() {
    let dir = Dir::new("commit-a");
    let catalog = dir.catalog();
    let (bytes, digest) = archive(&[rootfs()], CREATED);
    let archive_file = dir.file("app.tar", &bytes);
    catalog
        .load(&archive_file, Some("app"), Actor::Unrestricted)
        .unwrap();
    let extra = layer(&[("etc/added", Some(b"new\n")), ("etc/.wh.hostname2", None)]);
    let extra_file = dir.file("layer.tar", &extra);
    let info = catalog
        .commit_layer(
            &digest,
            &extra_file,
            "app:2",
            "2025-12-15T00:00:00Z",
            Actor::Unrestricted,
        )
        .unwrap();
    assert_ne!(info.digest, digest);
    let detail = catalog.inspect("app:2").unwrap();
    assert_eq!(detail.layers.len(), 2);
    assert_eq!(detail.layers[1].digest, format!("sha256:{}", sha(&extra)));
    assert!(
        detail
            .config_json
            .contains(&format!("sha256:{}", sha(&extra)))
    );
    assert!(detail.config_json.contains("2025-12-15T00:00:00Z"));
    // The source keeps its content and its tag; the result saves and loads like any image.
    assert_eq!(catalog.inspect("app").unwrap().info.digest, digest);
    let mut saved = Vec::new();
    catalog.save("app:2", &mut saved).unwrap();
    assert_eq!(
        Dir::new("commit-b")
            .catalog()
            .load(&dir.file("again.tar", &saved), None, Actor::Unrestricted)
            .unwrap()
            .digest,
        info.digest
    );
}

#[test]
fn a_bad_layer_or_source_adds_nothing() {
    let dir = Dir::new("commit-c");
    let catalog = dir.catalog();
    let (bytes, digest) = archive(&[rootfs()], CREATED);
    catalog
        .load(
            &dir.file("app.tar", &bytes),
            Some("app"),
            Actor::Unrestricted,
        )
        .unwrap();
    let escape = dir.file("bad.tar", &layer(&[("../escape", Some(b"x"))]));
    let error = catalog
        .commit_layer(&digest, &escape, "bad:1", CREATED, Actor::Unrestricted)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
    let good = dir.file("good.tar", &layer(&[("etc/x", Some(b"x"))]));
    let error = catalog
        .commit_layer("absent", &good, "bad:1", CREATED, Actor::Unrestricted)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::NotFound);
    assert_eq!(catalog.list().unwrap().len(), 1);
    assert!(catalog.inspect("bad:1").is_err());
    let staging = fs::read_dir(dir.0.join("tmp")).map_or(0, Iterator::count);
    assert_eq!(staging, 0);
}

/// Layer, blob and metadata names directly under `layouts`, sorted.
fn published(dir: &Dir) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir.0.join("images/layouts"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn concurrent_pins_removals_and_prunes_never_take_a_held_image() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let dir = Dir::new("concurrent");
    let catalog = dir.catalog();
    let (bytes, digest) = archive(&[rootfs()], CREATED);
    let file = dir.file("a.tar", &bytes);
    catalog.load(&file, None, Actor::Unrestricted).unwrap();
    let held = AtomicUsize::new(0);
    let pinned = AtomicUsize::new(0);
    let expected =
        |error: &io::Error| matches!(error.kind(), ErrorKind::NotFound | ErrorKind::ResourceBusy);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                for _ in 0..150 {
                    match catalog.pin(&digest) {
                        Ok(pin) => {
                            held.fetch_add(1, Ordering::SeqCst);
                            pinned.fetch_add(1, Ordering::SeqCst);
                            // Whatever the others do, the image stays whole while held.
                            for _ in 0..2 {
                                assert!(pin.layout().join("index.json").is_file());
                                assert_eq!(catalog.inspect(&digest).unwrap().info.digest, digest);
                                std::thread::sleep(Duration::from_millis(1));
                            }
                            held.fetch_sub(1, Ordering::SeqCst);
                        }
                        Err(error) => assert_eq!(error.kind(), ErrorKind::NotFound, "{error}"),
                    }
                }
            });
        }
        scope.spawn(|| {
            for _ in 0..150 {
                if let Err(error) = catalog.remove(&digest, Actor::Unrestricted) {
                    assert!(expected(&error), "{error}");
                }
                catalog.load(&file, None, Actor::Unrestricted).unwrap();
            }
        });
        scope.spawn(|| {
            for _ in 0..150 {
                catalog.prune(Actor::Unrestricted).unwrap();
                catalog.list().unwrap();
                catalog.load(&file, None, Actor::Unrestricted).unwrap();
            }
        });
    });
    assert_eq!(held.load(Ordering::SeqCst), 0);
    assert!(pinned.load(Ordering::SeqCst) > 0);
    // Pins left with their holders: the image is removable once, and no layout is orphaned.
    catalog.load(&file, None, Actor::Unrestricted).unwrap();
    assert!(catalog.remove(&digest, Actor::Unrestricted).unwrap().1);
    assert!(catalog.list().unwrap().is_empty());
    assert_eq!(
        catalog
            .remove(&digest, Actor::Unrestricted)
            .unwrap_err()
            .kind(),
        ErrorKind::NotFound
    );
    assert!(published(&dir).is_empty(), "{:?}", published(&dir));
    assert_eq!(dir.staged(), 0);
}

#[test]
fn a_held_pin_survives_removal_and_prune_attempts_from_other_threads() {
    let dir = Dir::new("held");
    let catalog = dir.catalog();
    let (bytes, digest) = archive(&[rootfs()], CREATED);
    catalog
        .load(&dir.file("a.tar", &bytes), None, Actor::Unrestricted)
        .unwrap();
    let pin = catalog.pin(&digest).unwrap();
    let second = catalog.pin(&digest).unwrap();
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                for _ in 0..20 {
                    assert_eq!(
                        catalog
                            .remove(&digest, Actor::Unrestricted)
                            .unwrap_err()
                            .kind(),
                        ErrorKind::ResourceBusy
                    );
                    assert!(
                        catalog
                            .prune(Actor::Unrestricted)
                            .unwrap()
                            .removed
                            .is_empty()
                    );
                }
            });
        }
    });
    assert!(pin.layout().join("index.json").is_file());
    // Every holder must let go before the image can go.
    drop(pin);
    assert_eq!(
        catalog
            .remove(&digest, Actor::Unrestricted)
            .unwrap_err()
            .kind(),
        ErrorKind::ResourceBusy
    );
    drop(second);
    assert!(catalog.remove(&digest, Actor::Unrestricted).unwrap().1);
}

#[test]
fn an_interrupted_transfer_leaves_no_entry_and_the_next_open_sweeps_its_staging() {
    let dir = Dir::new("interrupted");
    let catalog = dir.catalog();
    let (keep, keep_digest) = archive(&[rootfs()], CREATED);
    catalog
        .load(&dir.file("k.tar", &keep), Some("keep"), Actor::Unrestricted)
        .unwrap();
    let before = published(&dir);
    // The stream ends in the middle of the layer blob, after everything before it was unpacked.
    let layer = tar_bytes(&[Entry::File("big", &[7u8; 20_000])]);
    let (full, digest) = archive(std::slice::from_ref(&layer), CREATED);
    let at = full
        .windows(layer.len())
        .position(|w| w == layer.as_slice())
        .unwrap();
    let error = catalog
        .load(
            &dir.file("cut.tar", &full[..at + layer.len() / 2]),
            Some("new"),
            Actor::Unrestricted,
        )
        .unwrap_err();
    assert_ne!(error.kind(), ErrorKind::NotFound, "{error}");
    assert_eq!(dir.staged(), 0);
    assert_eq!(published(&dir), before);
    assert_eq!(catalog.list().unwrap().len(), 1);
    assert!(catalog.inspect("new").is_err());
    // A process that died at the same point leaves its staging behind; the next open sweeps it
    // and the same image then loads whole.
    let staging = dir.0.join("images/tmp/upload-dead.layout");
    fs::create_dir_all(staging.join("blobs/sha256")).unwrap();
    fs::write(staging.join("blobs/sha256/partial"), &full[..at + 100]).unwrap();
    drop(catalog);
    let catalog = dir.catalog();
    assert_eq!(dir.staged(), 0);
    assert_eq!(
        catalog
            .load(
                &dir.file("full.tar", &full),
                Some("new"),
                Actor::Unrestricted
            )
            .unwrap()
            .digest,
        digest
    );
    assert_eq!(
        catalog.inspect(&keep_digest).unwrap().info.tags,
        ["keep:latest"]
    );
}

#[test]
fn a_layout_left_by_a_crash_before_its_metadata_is_not_an_image_and_is_replaced() {
    let dir = Dir::new("crash-publish");
    let catalog = dir.catalog();
    let (bytes, digest) = archive(&[rootfs()], CREATED);
    // Published layout directory without the metadata file that makes it an image.
    let orphan = dir
        .0
        .join("images/layouts")
        .join(&digest["sha256:".len()..]);
    fs::create_dir_all(orphan.join("blobs/sha256")).unwrap();
    fs::write(orphan.join("junk"), b"x").unwrap();
    assert!(catalog.list().unwrap().is_empty());
    assert_eq!(
        catalog.inspect(&digest).unwrap_err().kind(),
        ErrorKind::NotFound
    );
    assert_eq!(
        catalog.pin(&digest).unwrap_err().kind(),
        ErrorKind::NotFound
    );
    let info = catalog
        .load(&dir.file("a.tar", &bytes), None, Actor::Unrestricted)
        .unwrap();
    assert_eq!(info.digest, digest);
    assert!(!orphan.join("junk").exists());
    assert!(
        catalog
            .pin(&digest)
            .unwrap()
            .layout()
            .join("index.json")
            .is_file()
    );
}

/// Runs in a child process whose files cannot grow past a few KiB (see the test below).
#[cfg(unix)]
#[test]
#[ignore = "run by a_write_failure_during_a_load_leaves_the_catalog_unchanged"]
fn storage_exhausted_child() {
    let Some(root) = std::env::var_os("NESTLET_TEST_FULL_ROOT").map(PathBuf::from) else {
        return;
    };
    let catalog = ImageCatalog::open(&root, ImageLimits::default()).unwrap();
    let before = catalog.list().unwrap();
    let error = catalog
        .load(&root.join("big.tar"), Some("big"), Actor::Unrestricted)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::FileTooLarge, "{error}");
    assert_eq!(catalog.list().unwrap(), before);
    assert!(catalog.inspect("big").is_err());
    assert_eq!(fs::read_dir(root.join("images/tmp")).unwrap().count(), 0);
}

#[cfg(unix)]
#[test]
fn a_write_failure_during_a_load_leaves_the_catalog_unchanged() {
    let dir = Dir::new("storage-full");
    let catalog = dir.catalog();
    let (keep, keep_digest) = archive(&[rootfs()], CREATED);
    catalog
        .load(&dir.file("k.tar", &keep), Some("keep"), Actor::Unrestricted)
        .unwrap();
    let (big, big_digest) = archive(
        &[tar_bytes(&[Entry::File("big", &[7u8; 64 << 10])])],
        CREATED,
    );
    dir.file("big.tar", &big);
    let before = published(&dir);
    // A file size limit is the closest a test gets to a full disk: every write that would make
    // a file larger than 16 blocks fails, so the layer blob cannot be unpacked. SIGXFSZ is
    // ignored so that the write returns an error instead of killing the process.
    let output = std::process::Command::new("sh")
        .args(["-c", "trap '' XFSZ; ulimit -f 16 && exec \"$0\" \"$@\""])
        .arg(std::env::current_exe().unwrap())
        .args(["--ignored", "--nocapture", "storage_exhausted_child"])
        .env("NESTLET_TEST_FULL_ROOT", &dir.0)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout).into_owned()
        + &String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success() && text.contains("1 passed"),
        "{text}"
    );
    // Seen from outside, nothing changed, and the same archive loads once space is back.
    assert_eq!(published(&dir), before);
    assert_eq!(dir.catalog().list().unwrap().len(), 1);
    assert_eq!(
        dir.catalog()
            .load(&dir.0.join("big.tar"), Some("big"), Actor::Unrestricted)
            .unwrap()
            .digest,
        big_digest
    );
    assert_eq!(
        dir.catalog().inspect("keep").unwrap().info.digest,
        keep_digest
    );
}

#[test]
fn hosts_opening_a_fresh_catalog_together_agree_on_one_identity() {
    let dir = Dir::new("shared-init");
    let barrier = std::sync::Barrier::new(6);
    let ids: Vec<String> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..6)
            .map(|_| {
                scope.spawn(|| {
                    barrier.wait();
                    dir.catalog().host_id().to_owned()
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert!(
        ids.iter().all(|id| id == &ids[0] && id.len() == 32),
        "{ids:?}"
    );
    assert_eq!(dir.catalog().host_id(), ids[0]);
}

#[test]
fn opening_a_catalog_leaves_another_hosts_active_staging_and_sweeps_only_dead_hosts() {
    let dir = Dir::new("shared-sweep");
    let active = dir.catalog();
    let upload = active.staging_file().unwrap();
    fs::write(&upload, b"half an archive").unwrap();
    let layout = active.staging_layout().unwrap();
    fs::create_dir_all(layout.join("blobs/sha256")).unwrap();
    // A host that died leaves its lock unheld.
    let sessions = dir.0.join("images/sessions");
    fs::create_dir(sessions.join("00000000deadbeef")).unwrap();
    fs::write(sessions.join("00000000deadbeef/upload.tar"), b"x").unwrap();
    fs::write(sessions.join("00000000deadbeef.lock"), b"").unwrap();
    let other = dir.catalog();
    assert_eq!(fs::read(&upload).unwrap(), b"half an archive");
    assert!(layout.join("blobs/sha256").is_dir());
    assert!(!sessions.join("00000000deadbeef").exists());
    assert!(!sessions.join("00000000deadbeef.lock").exists());
    // Each host's staging goes with it, the other's stays.
    drop(other);
    assert!(upload.is_file());
    drop(active);
    assert!(!upload.exists());
}

#[test]
fn two_hosts_publishing_the_same_image_leave_one_intact_image_with_every_tag() {
    let dir = Dir::new("shared-publish");
    let (bytes, digest) = archive(&[rootfs()], CREATED);
    let file = dir.file("a.tar", &bytes);
    let barrier = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        for tag in ["first", "second"] {
            let (dir, file, barrier, digest) = (&dir, &file, &barrier, &digest);
            scope.spawn(move || {
                let catalog = dir.catalog();
                barrier.wait();
                for round in 0..10 {
                    let info = catalog
                        .load(file, Some(&format!("{tag}:{round}")), Actor::Unrestricted)
                        .unwrap();
                    assert_eq!(info.digest, *digest);
                }
            });
        }
    });
    let catalog = dir.catalog();
    let images = catalog.list().unwrap();
    assert_eq!(images.len(), 1);
    // Every tag from both hosts survived: updates to the tag file are not lost.
    assert_eq!(images[0].tags.len(), 20, "{:?}", images[0].tags);
    let hex = digest.trim_start_matches("sha256:");
    assert_eq!(published(&dir), [hex.to_owned(), format!("{hex}.json")]);
    let pin = catalog.pin("first:3").unwrap();
    assert!(pin.layout().join("index.json").is_file());
    assert_eq!(dir.staged(), 0);
}

#[test]
fn a_pin_held_by_one_host_protects_the_image_from_removal_and_prune_by_another() {
    let dir = Dir::new("shared-pin");
    let (bytes, digest) = archive(&[rootfs()], CREATED);
    let (first, second) = (dir.catalog(), dir.catalog());
    first
        .load(&dir.file("a.tar", &bytes), None, Actor::Unrestricted)
        .unwrap();
    let pin = first.pin(&digest).unwrap();
    assert_eq!(
        second
            .remove(&digest, Actor::Unrestricted)
            .unwrap_err()
            .kind(),
        ErrorKind::ResourceBusy
    );
    assert!(
        second
            .prune(Actor::Unrestricted)
            .unwrap()
            .removed
            .is_empty()
    );
    assert!(pin.layout().join("index.json").is_file());
    drop(pin);
    assert!(second.remove(&digest, Actor::Unrestricted).unwrap().1);
    assert!(first.list().unwrap().is_empty());
}

#[test]
fn a_system_hosts_tags_belong_to_the_user_who_made_them() {
    let dir = Dir::new("tag-owners");
    let catalog = dir.catalog();
    let (one, d1) = archive(&[rootfs()], CREATED);
    let (two, d2) = archive(&[rootfs(), tar_bytes(&[Entry::File("n", b"2")])], CREATED);
    let (alice, bob, root) = (Actor::User(1000), Actor::User(1001), Actor::User(0));
    catalog
        .load(&dir.file("1.tar", &one), Some("team/app:1"), alice)
        .unwrap();
    catalog.load(&dir.file("2.tar", &two), None, bob).unwrap();

    // Another user's tag cannot be moved, by load or by tag, and a refused load adds nothing.
    let error = catalog.tag(&d2, "team/app:1", bob).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::PermissionDenied, "{error}");
    let (three, _) = archive(&[rootfs(), tar_bytes(&[Entry::File("n", b"3")])], CREATED);
    let error = catalog
        .load(&dir.file("3.tar", &three), Some("team/app:1"), bob)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::PermissionDenied, "{error}");
    assert_eq!(catalog.list().unwrap().len(), 2);
    let error = catalog.remove("team/app:1", bob).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::PermissionDenied, "{error}");

    // The owner moves it, and everyone may use it by name.
    catalog.tag(&d2, "team/app:1", alice).unwrap();
    assert_eq!(catalog.inspect("team/app:1").unwrap().info.digest, d2);
    // A tag nobody made yet is free, and root may take any.
    catalog.tag(&d1, "team/app:2", bob).unwrap();
    catalog.tag(&d1, "team/app:2", root).unwrap();
    // What a registry made is root's: users cannot move it, a pull can.
    catalog.tag(&d1, "alpine", Actor::Registry).unwrap();
    assert_eq!(
        catalog.tag(&d2, "alpine", alice).unwrap_err().kind(),
        ErrorKind::PermissionDenied
    );
    catalog.tag(&d2, "alpine", Actor::Registry).unwrap();
}

#[test]
fn only_root_removes_content_and_prunes_on_a_system_host() {
    let dir = Dir::new("root-only");
    let catalog = dir.catalog();
    let (one, d1) = archive(&[rootfs()], CREATED);
    let alice = Actor::User(1000);
    catalog
        .load(&dir.file("1.tar", &one), Some("mine"), alice)
        .unwrap();
    for error in [
        catalog.remove(&d1, alice).unwrap_err(),
        catalog.prune(alice).map(|_| ()).unwrap_err(),
    ] {
        assert_eq!(error.kind(), ErrorKind::PermissionDenied, "{error}");
    }
    // Her own tag she may remove; the content stays for root to prune.
    catalog.remove("mine", alice).unwrap();
    assert_eq!(catalog.prune(Actor::User(0)).unwrap().removed, [d1]);
}

#[cfg(target_os = "linux")]
#[test]
fn eviction_takes_unused_pulled_images_oldest_first_and_nothing_else() {
    let dir = Dir::new("evict");
    let catalog = dir.catalog();
    let prepared = dir.0.join("prepared");
    fs::create_dir(&prepared).unwrap();
    let add = |name: &str, actor: Actor| {
        let body = vec![name.as_bytes()[0]; 4096];
        let (bytes, _) = archive(&[layer(&[(name, Some(&body))])], CREATED);
        let digest = catalog
            .load(&dir.file(name, &bytes), Some(name), actor)
            .unwrap()
            .digest;
        let disk = prepared.join(format!("{name}-key"));
        fs::create_dir(&disk).unwrap();
        fs::write(disk.join("disk.qcow2"), vec![0; 100_000]).unwrap();
        fs::write(disk.join("image"), &digest).unwrap();
        digest
    };
    let used = |digest: &str, age: u64| {
        drop(catalog.pin(digest).unwrap());
        let pin = File::options()
            .write(true)
            .open(dir.0.join("images/pins").join(hex_of(digest).unwrap()))
            .unwrap();
        let then = std::time::SystemTime::now() - Duration::from_secs(age);
        pin.set_modified(then).unwrap();
    };
    let built = add("built", Actor::Unrestricted);
    let old = add("old", Actor::Registry);
    let older = add("older", Actor::Registry);
    let held = add("held", Actor::Registry);
    let named = add("named", Actor::Registry);
    let fresh = add("fresh", Actor::Registry);
    // Pulled first, and then loaded from an archive by someone.
    let loaded = add("loaded", Actor::Registry);
    catalog
        .load(&dir.0.join("loaded"), None, Actor::Unrestricted)
        .unwrap();
    catalog.tag("named", "mine", Actor::Unrestricted).unwrap();
    for (digest, age) in [
        (&built, 900),
        (&old, 100),
        (&older, 200),
        (&held, 800),
        (&named, 700),
        (&loaded, 600),
    ] {
        used(digest, age);
    }
    let pin = catalog.pin("held").unwrap();
    let none = HashSet::new();
    // A disk whose image is gone, and one still being written.
    let orphan = prepared.join("orphan");
    fs::create_dir(&orphan).unwrap();
    fs::write(orphan.join("image"), format!("sha256:{}", "0".repeat(64))).unwrap();

    assert!(
        catalog
            .evict(&prepared, u64::MAX, &none)
            .unwrap()
            .is_empty()
    );
    assert!(!orphan.exists());
    // Room for all but one: only the least recently used goes, with its disk and tag.
    let layouts: u64 = [&built, &old, &older, &held, &named, &fresh, &loaded]
        .iter()
        .map(|digest| dir_size(&catalog.layout(hex_of(digest).unwrap())))
        .sum();
    let limit = dir_size(&prepared) + layouts - 1;
    assert_eq!(catalog.evict(&prepared, limit, &none).unwrap(), [older]);
    assert!(!prepared.join("older-key").exists());
    assert!(!catalog.contains("older").unwrap());
    // Above any limit, what is in use, built, loaded or named by someone stays.
    let snapshots = HashSet::from([fresh.clone()]);
    assert_eq!(catalog.evict(&prepared, 0, &snapshots).unwrap(), [old]);
    assert_eq!(catalog.evict(&prepared, 0, &none).unwrap(), [fresh]);
    drop(pin);
    assert_eq!(catalog.evict(&prepared, 0, &none).unwrap(), [held]);
    for name in ["built", "named", "mine", "loaded"] {
        assert!(catalog.contains(name).unwrap(), "{name}");
    }
    assert!(prepared.join("built-key").is_dir());
}

/// Windows moves no directory that has an open file in it.
#[cfg(windows)]
#[test]
fn an_antivirus_that_holds_every_new_file_open_does_not_stop_an_image() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Instant;

    fn scan(dir: &Path, seen: &mut HashSet<PathBuf>, held: &mut Vec<(Instant, File)>) {
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                scan(&path, seen, held);
            } else if !seen.contains(&path)
                && let Ok(file) = File::open(&path)
            {
                held.push((Instant::now(), file));
                seen.insert(path);
            }
        }
    }

    let dir = Dir::new("antivirus");
    let catalog = dir.catalog();
    let (bytes, digest) = archive(&[rootfs()], CREATED);
    let file = dir.file("a.tar", &bytes);
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let scanner = scope.spawn(|| {
            let (mut seen, mut held) = (HashSet::new(), Vec::new());
            while !done.load(Ordering::Relaxed) {
                scan(&dir.0.join("images"), &mut seen, &mut held);
                held.retain(|(since, _)| since.elapsed() < Duration::from_millis(300));
            }
            seen.len()
        });
        let loaded = catalog.load(&file, Some("app"), Actor::Unrestricted);
        let removed = catalog.remove(&digest, Actor::Unrestricted);
        done.store(true, Ordering::Relaxed);
        assert!(scanner.join().unwrap() > 0);
        assert_eq!(loaded.unwrap().digest, digest);
        removed.unwrap();
    });
    assert!(catalog.list().unwrap().is_empty());
}
