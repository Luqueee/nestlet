use std::io::ErrorKind;

use nestlet_images::GuestArch;
use sha2::{Digest, Sha256};

use super::*;

struct Dir(PathBuf);

impl Dir {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("nestlet-images-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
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
        .load(&dir.file("a.tar", &bytes), Some("App"))
        .unwrap_err();
    // Tags are lower case: the failure leaves nothing behind.
    assert_eq!(info.kind(), ErrorKind::InvalidInput);
    assert!(catalog.list().unwrap().is_empty());
    let info = catalog
        .load(&dir.file("a.tar", &bytes), Some("app"))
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
            .load(&dir.file("a.tar", &bytes), None)
            .unwrap()
            .digest,
        digest
    );
    assert_eq!(catalog.list().unwrap().len(), 1);
    assert_eq!(fs::read_dir(dir.0.join("images/tmp")).unwrap().count(), 0);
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
        .load(&dir.file("a.tar", &bytes), Some("app:1"))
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
        .load(&other.file("s.tar", &saved), None)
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
        .load(&dir.file("good.tar", &good), Some("keep"))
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
            .load(&dir.file("bad.tar", &corrupt), Some("new"))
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
    assert_eq!(fs::read_dir(dir.0.join("images/tmp")).unwrap().count(), 0);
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
        Entry::Device("dev/null"),
        Entry::File("a/../../evil", b"x"),
    ];
    for entry in escapes {
        let (bytes, _) = archive(&[tar_bytes(&[entry])], CREATED);
        let error = catalog
            .load(&dir.file("u.tar", &bytes), Some("evil"))
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidInput);
        assert!(
            error.to_string().starts_with("image verification failed:"),
            "{error}"
        );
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
            .load(&dir.file("f.tar", &foreign), None)
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidInput, "{error}");
    }
    assert!(catalog.list().unwrap().is_empty());
    assert_eq!(fs::read_dir(dir.0.join("images/tmp")).unwrap().count(), 0);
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
        .load(&dir.file("big.tar", &bytes), None)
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
        .load(&dir.file("1.tar", &one), Some("api:1"))
        .unwrap();
    catalog.load(&dir.file("2.tar", &two), None).unwrap();
    // Moving a tag leaves the old content where it was.
    let moved = catalog.tag(&d2, "api:1").unwrap();
    assert_eq!(moved.tags, ["api:1"]);
    assert_eq!(catalog.inspect("api:1").unwrap().info.digest, d2);
    let old = catalog.inspect(&d1).unwrap().info;
    assert!(old.tags.is_empty());
    // A pinned image cannot be deleted, and neither pruned.
    let pin = catalog.pin(&d1).unwrap();
    assert_eq!(pin.digest(), d1);
    let error = catalog.remove(&d1).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::ResourceBusy);
    assert_eq!(error.to_string(), format!("image in use: {d1}"));
    assert_eq!(catalog.prune().unwrap(), Pruned::default());
    drop(pin);
    // Untagging keeps the content; deleting by digest removes it with its tags.
    let (info, deleted) = catalog.remove("api:1").unwrap();
    assert_eq!((info.digest.as_str(), deleted), (d2.as_str(), false));
    assert_eq!(catalog.list().unwrap().len(), 2);
    catalog.tag(&d2, "keep").unwrap();
    let pruned = catalog.prune().unwrap();
    assert_eq!(pruned.removed, std::slice::from_ref(&d1));
    assert!(pruned.reclaimed_bytes > 0, "{pruned:?}");
    let (_, deleted) = catalog.remove(&d2).unwrap();
    assert!(deleted);
    assert!(catalog.list().unwrap().is_empty());
    assert_eq!(
        catalog.inspect("keep").unwrap_err().kind(),
        ErrorKind::NotFound
    );
    assert_eq!(catalog.remove(&d1).unwrap_err().kind(), ErrorKind::NotFound);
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
        &"n".repeat(129),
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
    assert_eq!(fs::read_dir(dir.0.join("images/tmp")).unwrap().count(), 0);
}

#[test]
fn a_committed_layer_is_published_over_its_source() {
    let dir = Dir::new("commit-a");
    let catalog = dir.catalog();
    let (bytes, digest) = archive(&[rootfs()], CREATED);
    let archive_file = dir.file("app.tar", &bytes);
    catalog.load(&archive_file, Some("app")).unwrap();
    let extra = layer(&[("etc/added", Some(b"new\n")), ("etc/.wh.hostname2", None)]);
    let extra_file = dir.file("layer.tar", &extra);
    let info = catalog
        .commit_layer(&digest, &extra_file, "app:2", "2025-12-15T00:00:00Z")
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
            .load(&dir.file("again.tar", &saved), None)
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
        .load(&dir.file("app.tar", &bytes), Some("app"))
        .unwrap();
    let escape = dir.file("bad.tar", &layer(&[("../escape", Some(b"x"))]));
    let error = catalog
        .commit_layer(&digest, &escape, "bad:1", CREATED)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
    let good = dir.file("good.tar", &layer(&[("etc/x", Some(b"x"))]));
    let error = catalog
        .commit_layer("absent", &good, "bad:1", CREATED)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::NotFound);
    assert_eq!(catalog.list().unwrap().len(), 1);
    assert!(catalog.inspect("bad:1").is_err());
    let staging = fs::read_dir(dir.0.join("tmp")).map_or(0, Iterator::count);
    assert_eq!(staging, 0);
}
