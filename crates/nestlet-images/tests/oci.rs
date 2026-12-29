// Extraction, which most of these tests check, only exists on Linux.
#![cfg(target_os = "linux")]

use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use nestlet_images::{
    GuestArch, InputLimits, MaterializeLimits, OciError, OciLimits, materialize_oci_layout,
    verify_oci_layout,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

static NEXT: AtomicU64 = AtomicU64::new(0);
struct Fixture {
    path: PathBuf,
    manifest: Value,
    config: Value,
    layers: Vec<Vec<u8>>,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.path).unwrap();
    }
}
fn descriptor(path: &Path, media: &str, data: &[u8]) -> Value {
    let hex = format!("{:x}", Sha256::digest(data));
    fs::write(path.join("blobs/sha256").join(&hex), data).unwrap();
    json!({"mediaType": media, "digest": format!("sha256:{hex}"), "size": data.len()})
}
impl Fixture {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "nestlet-oci-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        fs::create_dir_all(path.join("blobs/sha256")).unwrap();
        fs::write(
            path.join("oci-layout"),
            b"{\"imageLayoutVersion\":\"1.0.0\"}",
        )
        .unwrap();
        let layers = vec![b"lower content".to_vec(), b"upper content".to_vec()];
        let layer_descriptors: Vec<_> = layers
            .iter()
            .map(|l| descriptor(&path, "application/vnd.oci.image.layer.v1.tar", l))
            .collect();
        let config = json!({"os":"linux", "architecture":"amd64", "config":{"Entrypoint":["/workload"], "Cmd":["sentinel"]}, "rootfs":{"type":"layers", "diff_ids": layer_descriptors.iter().map(|d| d["digest"].clone()).collect::<Vec<_>>()}});
        let manifest = json!({"schemaVersion":2, "mediaType":"application/vnd.oci.image.manifest.v1+json", "config":{}, "layers":layer_descriptors});
        let mut fixture = Self {
            path,
            manifest,
            config,
            layers,
        };
        fixture.publish();
        fixture
    }
    fn publish(&mut self) {
        self.manifest["config"] = descriptor(
            &self.path,
            "application/vnd.oci.image.config.v1+json",
            &serde_json::to_vec(&self.config).unwrap(),
        );
        let mut manifest = descriptor(
            &self.path,
            "application/vnd.oci.image.manifest.v1+json",
            &serde_json::to_vec(&self.manifest).unwrap(),
        );
        manifest["platform"] = json!({"os":"linux", "architecture":"amd64"});
        self.index(json!({"schemaVersion":2, "mediaType":"application/vnd.oci.image.index.v1+json", "manifests":[manifest]}));
    }
    fn index(&self, index: Value) {
        fs::write(
            self.path.join("index.json"),
            serde_json::to_vec(&index).unwrap(),
        )
        .unwrap();
    }
    fn read_index(&self) -> Value {
        serde_json::from_slice(&fs::read(self.path.join("index.json")).unwrap()).unwrap()
    }
    fn blob_path(&self, digest: &str) -> PathBuf {
        self.path
            .join("blobs/sha256")
            .join(digest.strip_prefix("sha256:").unwrap())
    }
    fn verify(&self) -> Result<nestlet_images::VerifiedOci, OciError> {
        verify_oci_layout(&self.path, GuestArch::Amd64, OciLimits::default())
    }
}

/// Descriptor of a second, different linux/amd64 manifest sharing the fixture's config and layers.
fn distinct_manifest(f: &Fixture) -> Value {
    let mut manifest = f.manifest.clone();
    manifest["annotations"] = json!({"variant": "2"});
    let mut descriptor = descriptor(
        &f.path,
        "application/vnd.oci.image.manifest.v1+json",
        &serde_json::to_vec(&manifest).unwrap(),
    );
    descriptor["platform"] = json!({"os": "linux", "architecture": "amd64"});
    descriptor
}

/// Publish the fixture as an `arch` image, with or without a platform on its descriptor.
fn publish_for(f: &mut Fixture, arch: &str, descriptor_platform: bool) {
    f.config["architecture"] = json!(arch);
    f.publish();
    let mut index = f.read_index();
    let manifest = index["manifests"][0].as_object_mut().unwrap();
    if descriptor_platform {
        manifest.insert(
            "platform".into(),
            json!({"os": "linux", "architecture": arch}),
        );
    } else {
        manifest.remove("platform");
    }
    f.index(index);
}

fn platform_detail(result: Result<nestlet_images::VerifiedOci, OciError>) -> String {
    match result {
        Err(OciError::Platform { detail }) => detail,
        other => panic!("expected a platform error, got {other:?}"),
    }
}

#[test]
fn selects_the_manifest_of_the_requested_guest_architecture() {
    let limits = OciLimits::default();
    let verify = |f: &Fixture, arch| verify_oci_layout(&f.path, arch, limits);
    for descriptor_platform in [true, false] {
        let mut f = Fixture::new();
        publish_for(&mut f, "arm64", descriptor_platform);
        assert_eq!(verify(&f, GuestArch::Arm64).unwrap().layer_count, 2);
        assert_eq!(
            platform_detail(verify(&f, GuestArch::Amd64)),
            "no unambiguous linux/amd64 manifest"
        );
        publish_for(&mut f, "amd64", descriptor_platform);
        assert_eq!(verify(&f, GuestArch::Amd64).unwrap().layer_count, 2);
        assert_eq!(
            platform_detail(verify(&f, GuestArch::Arm64)),
            "no unambiguous linux/arm64 manifest"
        );
    }

    // Distribution images for ARM64 name the variant `v8`, which every ARM64 CPU runs.
    for (arch, guest, variant, runs) in [
        ("arm64", GuestArch::Arm64, "v8", true),
        ("arm64", GuestArch::Arm64, "v9", false),
        ("amd64", GuestArch::Amd64, "v3", false),
    ] {
        for descriptor_platform in [true, false] {
            let mut f = Fixture::new();
            f.config["variant"] = json!(variant);
            publish_for(&mut f, arch, descriptor_platform);
            if descriptor_platform {
                let mut index = f.read_index();
                index["manifests"][0]["platform"]["variant"] = json!(variant);
                f.index(index);
            }
            assert_eq!(verify(&f, guest).is_ok(), runs, "{arch}/{variant}");
        }
    }

    // A descriptor for the requested architecture whose configuration disagrees.
    let mut f = Fixture::new();
    publish_for(&mut f, "amd64", true);
    let mut index = f.read_index();
    index["manifests"][0]["platform"]["architecture"] = json!("arm64");
    f.index(index);
    assert_eq!(
        platform_detail(verify(&f, GuestArch::Arm64)),
        "configuration does not match linux/arm64 descriptor"
    );

    // Two manifests for the requested architecture are ambiguous, and say which one.
    let mut f = Fixture::new();
    publish_for(&mut f, "arm64", true);
    let mut distinct = distinct_manifest(&f);
    distinct["platform"]["architecture"] = json!("arm64");
    let mut index = f.read_index();
    index["manifests"].as_array_mut().unwrap().push(distinct);
    f.index(index);
    let error = verify(&f, GuestArch::Arm64).unwrap_err();
    assert!(matches!(error, OciError::Ambiguous { .. }));
    assert_eq!(error.to_string(), "multiple linux/arm64 manifests");
}

#[test]
fn embedded_descriptor_data_is_ignored_and_urls_are_refused() {
    // Debian's manifest embeds its config. The copy is never read, so a wrong one changes nothing.
    let mut f = Fixture::new();
    f.manifest["layers"][0]["data"] = json!("bm90IHRoZSBsYXllcg==");
    f.publish();
    f.verify().unwrap();
    f.manifest["layers"][0]["urls"] = json!(["https://example.com/layer"]);
    f.publish();
    assert!(matches!(f.verify(), Err(OciError::Unsupported { .. })));
}

#[test]
fn verifies_layout_and_rejects_bad_inputs() {
    let mut f = Fixture::new();
    let result = f.verify().unwrap();
    assert_eq!(result.layer_count, 2);
    assert_eq!(result.config["config"]["Cmd"][0], "sentinel");
    let index = f.read_index();
    assert_eq!(
        result.manifest_digest,
        index["manifests"][0]["digest"].as_str().unwrap()
    );

    let layer = f.blob_path(f.manifest["layers"][0]["digest"].as_str().unwrap());
    fs::remove_file(&layer).unwrap();
    assert!(matches!(f.verify(), Err(OciError::Io { .. })));
    fs::write(&layer, vec![b'x'; f.layers[0].len()]).unwrap();
    assert!(matches!(f.verify(), Err(OciError::Digest { .. })));
    fs::write(&layer, &f.layers[0]).unwrap();
    f.manifest["layers"][0]["size"] = json!(999);
    f.publish();
    assert!(matches!(f.verify(), Err(OciError::Size { .. })));
    f.manifest["layers"][0]["size"] = json!(f.layers[0].len());
    f.manifest["layers"][0]["mediaType"] = json!("unsupported");
    f.publish();
    assert!(matches!(f.verify(), Err(OciError::Unsupported { .. })));
    f.manifest["layers"][0]["mediaType"] = json!("application/vnd.oci.image.layer.v1.tar");
    f.manifest["layers"][0]["digest"] = json!("sha256:../invalid");
    f.publish();
    assert!(matches!(f.verify(), Err(OciError::Malformed { .. })));
    f.manifest["layers"][0]["digest"] = json!(format!("sha256:{:x}", Sha256::digest(&f.layers[0])));
    f.config["architecture"] = json!("arm64");
    f.publish();
    assert!(matches!(f.verify(), Err(OciError::Platform { .. })));
    f.config["architecture"] = json!("amd64");
    f.publish();
    let mut index = f.read_index();
    let distinct = distinct_manifest(&f);
    index["manifests"].as_array_mut().unwrap().push(distinct);
    f.index(index);
    assert!(matches!(f.verify(), Err(OciError::Ambiguous { .. })));
    let mut index = f.read_index();
    index["manifests"].as_array_mut().unwrap().pop();
    index["manifests"][0]["platform"]["os"] = json!("windows");
    f.index(index);
    assert!(matches!(f.verify(), Err(OciError::Platform { .. })));
    fs::write(f.path.join("index.json"), b"{").unwrap();
    assert!(matches!(f.verify(), Err(OciError::Malformed { .. })));
}

#[test]
fn enforces_budgets_and_rejects_symlinked_blob() {
    let f = Fixture::new();
    let limits = OciLimits {
        index_bytes: 1,
        ..OciLimits::default()
    };
    assert!(matches!(
        verify_oci_layout(&f.path, GuestArch::Amd64, limits),
        Err(OciError::Limit { .. })
    ));
    let limits = OciLimits {
        layers: 1,
        ..OciLimits::default()
    };
    assert!(matches!(
        verify_oci_layout(&f.path, GuestArch::Amd64, limits),
        Err(OciError::Limit { .. })
    ));
    let limits = OciLimits {
        total_blob_bytes: 1,
        ..OciLimits::default()
    };
    assert!(matches!(
        verify_oci_layout(&f.path, GuestArch::Amd64, limits),
        Err(OciError::Limit { .. })
    ));
    let limits = OciLimits {
        manifest_bytes: 1,
        ..OciLimits::default()
    };
    assert!(matches!(
        verify_oci_layout(&f.path, GuestArch::Amd64, limits),
        Err(OciError::Limit { .. })
    ));
    let limits = OciLimits {
        config_bytes: 1,
        ..OciLimits::default()
    };
    assert!(matches!(
        verify_oci_layout(&f.path, GuestArch::Amd64, limits),
        Err(OciError::Limit { .. })
    ));
    let limits = OciLimits {
        blob_bytes: 1,
        ..OciLimits::default()
    };
    assert!(matches!(
        verify_oci_layout(&f.path, GuestArch::Amd64, limits),
        Err(OciError::Limit { .. })
    ));
    let layer = f.blob_path(f.manifest["layers"][0]["digest"].as_str().unwrap());
    fs::remove_file(&layer).unwrap();
    std::os::unix::fs::symlink(f.path.join("index.json"), &layer).unwrap();
    assert!(matches!(f.verify(), Err(OciError::Io { .. })));
}

#[test]
fn selects_verified_implicit_platform_and_counts_discarded_candidates() {
    let mut f = materialization_fixture(
        vec![layer(&[("selected", b"ok", tar::EntryType::Regular)])],
        false,
    );
    let mut index = f.read_index();
    let amd = &mut index["manifests"][0];
    amd.as_object_mut().unwrap().remove("platform");
    let digest = amd["digest"].clone();
    let selected_bytes = amd["size"].as_u64().unwrap()
        + f.manifest["config"]["size"].as_u64().unwrap()
        + f.manifest["layers"][0]["size"].as_u64().unwrap();
    f.config["architecture"] = json!("arm64");
    f.publish();
    let mut arm = f.read_index()["manifests"][0].take();
    arm.as_object_mut().unwrap().remove("platform");
    let other_bytes =
        arm["size"].as_u64().unwrap() + f.manifest["config"]["size"].as_u64().unwrap();
    index["manifests"].as_array_mut().unwrap().insert(0, arm);
    f.index(index);
    let output = f.path.join("output");
    let limits = OciLimits {
        total_blob_bytes: selected_bytes + other_bytes,
        ..Default::default()
    };
    let result = materialize_oci_layout(
        &f.path,
        &output,
        GuestArch::Amd64,
        limits,
        MaterializeLimits::default(),
    )
    .unwrap();
    assert_eq!(result.manifest_digest, digest.as_str().unwrap());
    assert_eq!(fs::read(output.join("selected")).unwrap(), b"ok");
    fs::remove_dir_all(&output).unwrap();
    for total_blob_bytes in [other_bytes - 1, selected_bytes + other_bytes - 1] {
        let limits = OciLimits {
            total_blob_bytes,
            ..limits
        };
        assert!(matches!(
            verify_oci_layout(&f.path, GuestArch::Amd64, limits),
            Err(OciError::Limit { .. })
        ));
        assert!(matches!(
            materialize_oci_layout(
                &f.path,
                &output,
                GuestArch::Amd64,
                limits,
                MaterializeLimits::default()
            ),
            Err(OciError::Limit { .. })
        ));
        assert_no_staging(&f, &output);
    }
}

#[test]
fn implicit_platform_still_requires_unique_match_and_verified_configuration() {
    let mut f = Fixture::new();
    let mut index = f.read_index();
    let explicit = distinct_manifest(&f);
    let mut inferred = explicit.clone();
    inferred.as_object_mut().unwrap().remove("platform");
    index["manifests"][0]
        .as_object_mut()
        .unwrap()
        .remove("platform");
    for other in [explicit, inferred] {
        let mut duplicate = index.clone();
        duplicate["manifests"].as_array_mut().unwrap().push(other);
        f.index(duplicate);
        assert!(matches!(f.verify(), Err(OciError::Ambiguous { .. })));
    }
    f.config["architecture"] = json!("arm64");
    f.publish();
    let mut index = f.read_index();
    index["manifests"][0]
        .as_object_mut()
        .unwrap()
        .remove("platform");
    f.index(index);
    assert!(matches!(f.verify(), Err(OciError::Platform { .. })));
    let config = f.blob_path(f.manifest["config"]["digest"].as_str().unwrap());
    let mut bytes = fs::read(&config).unwrap();
    bytes[0] ^= 1;
    fs::write(&config, &bytes).unwrap();
    assert!(matches!(f.verify(), Err(OciError::Digest { .. })));
    fs::write(&config, &bytes[..bytes.len() - 1]).unwrap();
    assert!(matches!(f.verify(), Err(OciError::Size { .. })));
}

fn layer(entries: &[(&str, &[u8], tar::EntryType)]) -> Vec<u8> {
    use std::os::unix::fs::MetadataExt;
    let identity = tempfile::tempdir().unwrap();
    let metadata = fs::metadata(identity.path()).unwrap();
    let mut builder = tar::Builder::new(Vec::new());
    for (name, data, kind) in entries {
        let mut header = tar::Header::new_ustar();
        header.set_entry_type(*kind);
        header.set_size(data.len() as u64);
        header.set_mode(if kind.is_dir() { 0o750 } else { 0o640 });
        header.set_uid(metadata.uid() as u64);
        header.set_gid(metadata.gid() as u64);
        header.set_cksum();
        builder.append_data(&mut header, name, *data).unwrap();
    }
    builder.into_inner().unwrap()
}

fn link_layer(entries: &[(&str, tar::EntryType, &str, &[u8])]) -> Vec<u8> {
    use std::os::unix::fs::MetadataExt;
    let identity = tempfile::tempdir().unwrap();
    let metadata = fs::metadata(identity.path()).unwrap();
    let mut builder = tar::Builder::new(Vec::new());
    for (name, kind, target, data) in entries {
        let mut header = tar::Header::new_ustar();
        header.set_entry_type(*kind);
        header.set_size(data.len() as u64);
        header.set_mode(if kind.is_symlink() { 0o777 } else { 0o640 });
        header.set_uid(metadata.uid() as u64);
        header.set_gid(metadata.gid() as u64);
        if kind.is_symlink() || kind.is_hard_link() {
            header.set_link_name(target).unwrap();
        }
        header.set_cksum();
        builder.append_data(&mut header, name, *data).unwrap();
    }
    builder.into_inner().unwrap()
}

fn gnu_layer(records: &[(tar::EntryType, &str, &[u8])]) -> Vec<u8> {
    use std::os::unix::fs::MetadataExt;
    let identity = tempfile::tempdir().unwrap();
    let metadata = fs::metadata(identity.path()).unwrap();
    let mut builder = tar::Builder::new(Vec::new());
    for (kind, name, data) in records {
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(*kind);
        header.set_size(data.len() as u64);
        header.set_mode(if kind.is_symlink() { 0o777 } else { 0o640 });
        header.set_uid(metadata.uid() as u64);
        header.set_gid(metadata.gid() as u64);
        if kind.is_symlink() || kind.is_hard_link() {
            header.set_link_name("placeholder").unwrap();
        }
        header.set_cksum();
        builder.append_data(&mut header, name, *data).unwrap();
    }
    builder.into_inner().unwrap()
}

#[test]
fn maximum_depth_paths_and_whiteouts_are_applied() {
    let dir = "d/".repeat(255);
    let path = format!("{dir}file");
    let whiteout = format!("{dir}.wh.file");
    let kept = format!("{dir}kept");
    let nul = |s: &str| [s.as_bytes(), b"\0"].concat();
    let lower = gnu_layer(&[
        (tar::EntryType::GNULongName, "long", &nul(&path)),
        (tar::EntryType::Regular, "placeholder", b"content"),
        (tar::EntryType::GNULongName, "long", &nul(&kept)),
        (tar::EntryType::Regular, "placeholder", b"kept"),
    ]);
    let upper = gnu_layer(&[
        (tar::EntryType::GNULongName, "long", &nul(&whiteout)),
        (tar::EntryType::Regular, "placeholder", b""),
    ]);
    let f = materialization_fixture(vec![lower, upper], true);
    let output = f.path.join("output");
    materialize(&f, &output, MaterializeLimits::default()).unwrap();
    assert!(!output.join(path).exists());
    assert_eq!(fs::read(output.join(kept)).unwrap(), b"kept");
}

#[test]
fn long_paths_within_depth_limit_are_materialized() {
    use rustix::fs::{Mode, OFlags, openat};

    let component = "d".repeat(17);
    let dir = format!("{component}/").repeat(255);
    let path = format!("{dir}file");
    let whiteout = format!("{dir}.wh.file");
    let kept = format!("{dir}kept");
    let nul = |s: &str| [s.as_bytes(), b"\0"].concat();
    let lower = gnu_layer(&[
        (tar::EntryType::GNULongName, "long", &nul(&path)),
        (tar::EntryType::Regular, "placeholder", b"content"),
        (tar::EntryType::GNULongName, "long", &nul(&kept)),
        (tar::EntryType::Regular, "placeholder", b"kept"),
    ]);
    let upper = gnu_layer(&[
        (tar::EntryType::GNULongName, "long", &nul(&whiteout)),
        (tar::EntryType::Regular, "placeholder", b""),
    ]);
    let f = materialization_fixture(vec![lower, upper], true);
    let output = f.path.join("output");
    materialize(&f, &output, MaterializeLimits::default()).unwrap();
    let mut parent = fs::File::open(output).unwrap();
    for _ in 0..255 {
        parent = openat(
            &parent,
            component.as_str(),
            OFlags::RDONLY | OFlags::DIRECTORY,
            Mode::empty(),
        )
        .unwrap()
        .into();
    }
    assert!(matches!(
        openat(&parent, "file", OFlags::RDONLY, Mode::empty()),
        Err(rustix::io::Errno::NOENT)
    ));
    let kept: fs::File = openat(&parent, "kept", OFlags::RDONLY, Mode::empty())
        .unwrap()
        .into();
    let mut content = String::new();
    std::io::Read::read_to_string(&mut &kept, &mut content).unwrap();
    assert_eq!(content, "kept");
}

#[test]
fn deep_layer_paths_report_a_depth_limit() {
    let path = format!("{}file", "dir/".repeat(256));
    let whiteout = format!("{}.wh.file", "dir/".repeat(256));
    let nul = |s: &str| [s.as_bytes(), b"\0"].concat();
    let lower = gnu_layer(&[
        (tar::EntryType::GNULongName, "long", &nul(&path)),
        (tar::EntryType::Regular, "placeholder", b"content"),
    ]);
    let upper = gnu_layer(&[
        (tar::EntryType::GNULongName, "long", &nul(&whiteout)),
        (tar::EntryType::Regular, "placeholder", b""),
    ]);
    let f = materialization_fixture(vec![lower, upper], true);
    let output = f.path.join("output");
    assert!(matches!(
        materialize(&f, &output, MaterializeLimits::default()),
        Err(OciError::Limit { ref context, limit: 256 }) if context.contains("depth")
    ));
}

#[test]
fn gnu_long_names_links_whiteouts_and_budgets() {
    use std::os::unix::fs::MetadataExt;
    let name = format!("{}/file", "a".repeat(110));
    let whiteout = format!("{}/.wh.file", "a".repeat(110));
    let nul = |s: &str| [s.as_bytes(), b"\0"].concat();
    let lower = gnu_layer(&[
        (tar::EntryType::GNULongName, "long", &nul(&name)),
        (tar::EntryType::Regular, "placeholder", b"content"),
        (tar::EntryType::GNULongLink, "long", &nul(&name)),
        (tar::EntryType::Link, "hard", b""),
        (tar::EntryType::GNULongLink, "long", &nul(&name)),
        (tar::EntryType::Symlink, "sym", b""),
    ]);
    let upper = gnu_layer(&[
        (tar::EntryType::GNULongName, "long", &nul(&whiteout)),
        (tar::EntryType::Regular, "placeholder", b""),
        (tar::EntryType::GNULongLink, "long", b"hard\0"),
        (tar::EntryType::Link, "second", b""),
    ]);
    let f = materialization_fixture(vec![lower.clone(), upper.clone()], true);
    let output = f.path.join("output");
    let limit = whiteout.len() as u64 + 1;
    let exact = MaterializeLimits {
        tar_metadata_bytes: limit,
        entries: 10,
        expanded_bytes: (lower.len() + upper.len()) as u64,
        compressed_bytes: f.manifest["layers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d["size"].as_u64().unwrap())
            .sum(),
        ..Default::default()
    };
    materialize(&f, &output, exact).unwrap();
    assert!(!output.join(&name).exists());
    assert_eq!(fs::read(output.join("hard")).unwrap(), b"content");
    assert_eq!(fs::read_link(output.join("sym")).unwrap(), Path::new(&name));
    assert_eq!(
        fs::metadata(output.join("hard")).unwrap().ino(),
        fs::metadata(output.join("second")).unwrap().ino()
    );
    fs::remove_dir_all(&output).unwrap();
    for limits in [
        MaterializeLimits {
            tar_metadata_bytes: limit - 1,
            ..exact
        },
        MaterializeLimits {
            entries: exact.entries - 1,
            ..exact
        },
        MaterializeLimits {
            expanded_bytes: exact.expanded_bytes - 1,
            ..exact
        },
        MaterializeLimits {
            compressed_bytes: exact.compressed_bytes - 1,
            ..exact
        },
    ] {
        assert!(matches!(
            materialize(&f, &output, limits),
            Err(OciError::Limit { .. })
        ));
        assert_no_staging(&f, &output);
    }
}

fn pax_record(key: &str, value: impl AsRef<[u8]>) -> Vec<u8> {
    let body = [format!(" {key}=").as_bytes(), value.as_ref(), b"\n"].concat();
    let mut length = body.len() + 1;
    loop {
        let next = body.len() + length.to_string().len();
        if next == length {
            return [length.to_string().into_bytes(), body].concat();
        }
        length = next;
    }
}

const CAPABILITY: &str = "SCHILY.xattr.security.capability";

/// `vfs_cap_data` granting CAP_SETUID, effective; revision 3 takes a root id.
fn capability(revision: u32, root_id: Option<u32>) -> Vec<u8> {
    let mut value: Vec<u8> = [(revision << 24) | 1, 1 << 7, 0, 0, 0]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    value.extend(root_id.into_iter().flat_map(u32::to_le_bytes));
    value
}

/// The capability of `path`, which the kernel reports as revision 2 inside the
/// user namespace whose root set it.
fn stored_capability(path: &Path) -> Option<Vec<u8>> {
    let mut value = [0; 64];
    match rustix::fs::getxattr(path, "security.capability", &mut value) {
        Ok(length) => Some(value[..length].to_vec()),
        Err(rustix::io::Errno::NODATA) => None,
        Err(error) => panic!("{}: {error}", path.display()),
    }
}

#[test]
fn file_capabilities_are_kept() {
    use std::os::unix::fs::MetadataExt;
    let pax = tar::EntryType::XHeader;
    let file = tar::EntryType::Regular;
    let hard = tar::EntryType::Link;
    let value = capability(2, None);
    let record = pax_record(CAPABILITY, &value);
    let link = |target: &str| pax_record("linkpath", target);
    let repeated = [link("a"), record.clone()].concat();
    let lower = gnu_layer(&[
        (pax, "pax", &record),
        (file, "a", b"a"),
        (pax, "pax", &repeated),
        (hard, "repeats", b""),
        (pax, "pax", &link("a")),
        (hard, "omits", b""),
        (pax, "pax", &pax_record(CAPABILITY, capability(3, Some(0)))),
        (file, "rooted", b"rooted"),
        (pax, "pax", &record),
        (file, "replaced", b"old"),
        (pax, "pax", &record),
        (file, "removed", b"removed"),
        (pax, "pax", &link("removed")),
        (hard, "survives", b""),
    ]);
    let upper = gnu_layer(&[(file, "replaced", b"new"), (file, ".wh.removed", b"")]);
    let f = materialization_fixture(vec![lower, upper], false);
    let output = f.path.join("output");

    // Setting the attribute takes CAP_SETFCAP, which the root of a user namespace has.
    if fs::metadata("/proc/self").unwrap().uid() != 0 {
        let error = materialize(&f, &output, MaterializeLimits::default()).unwrap_err();
        assert!(
            error.to_string().contains("set file capability of "),
            "{error}"
        );
        assert_no_staging(&f, &output);
        let child = std::process::Command::new("unshare")
            .args(["--user", "--map-root-user"])
            .arg(std::env::current_exe().unwrap())
            .args(["--exact", "file_capabilities_are_kept"])
            .output()
            .expect("run unshare");
        let report = String::from_utf8_lossy(&child.stdout);
        assert!(
            child.status.success() && report.contains("1 passed"),
            "in a user namespace, which must be allowed: {report}{}",
            String::from_utf8_lossy(&child.stderr)
        );
        return;
    }
    materialize(&f, &output, MaterializeLimits::default()).unwrap();
    for name in ["a", "repeats", "omits", "rooted", "survives"] {
        assert_eq!(
            stored_capability(&output.join(name)),
            Some(value.clone()),
            "{name}"
        );
    }
    assert_eq!(fs::read(output.join("replaced")).unwrap(), b"new");
    assert_eq!(stored_capability(&output.join("replaced")), None);
}

#[test]
fn rejects_malformed_capabilities_and_other_attributes() {
    let pax = tar::EntryType::XHeader;
    let file = tar::EntryType::Regular;
    let value = capability(2, None);
    let record = pax_record(CAPABILITY, &value);
    let duplicate = [record.clone(), record.clone()].concat();
    let mut flagged = value.clone();
    flagged[0] = 2;
    let malformed = [
        pax_record(CAPABILITY, b"x"),
        pax_record(CAPABILITY, &value[..19]),
        pax_record(CAPABILITY, capability(1, None)),
        pax_record(CAPABILITY, capability(2, Some(0))),
        pax_record(CAPABILITY, capability(3, None)),
        pax_record(CAPABILITY, capability(3, Some(u32::MAX))),
        pax_record(CAPABILITY, flagged),
        duplicate,
    ];
    let linked = [pax_record("linkpath", "file"), record.clone()].concat();
    let mut layers: Vec<Vec<u8>> = malformed
        .iter()
        .map(|record| gnu_layer(&[(pax, "pax", record), (file, "file", b"")]))
        .collect();
    layers.extend(
        [
            (tar::EntryType::Directory, "dir"),
            (tar::EntryType::Symlink, "link"),
            (tar::EntryType::Char, "dev/null"),
            (file, ".wh.file"),
        ]
        .map(|(kind, name)| gnu_layer(&[(pax, "pax", &record), (kind, name, b"")])),
    );
    // A link cannot give its target a capability.
    layers.push(gnu_layer(&[
        (file, "file", b""),
        (pax, "pax", &linked),
        (tar::EntryType::Link, "hard", b""),
    ]));
    for layer in layers {
        let f = materialization_fixture(vec![layer], false);
        let output = f.path.join("output");
        assert!(matches!(
            materialize(&f, &output, MaterializeLimits::default()),
            Err(OciError::Malformed { .. })
        ));
        assert_no_staging(&f, &output);
    }
    // Binary values that are not paths are reported as the attribute they belong to.
    for key in [
        "SCHILY.xattr.user.origin",
        "LIBARCHIVE.xattr.security.capability",
    ] {
        let record = pax_record(key, b"\0\xff");
        let f = materialization_fixture(
            vec![gnu_layer(&[(pax, "pax", &record), (file, "file", b"")])],
            false,
        );
        let output = f.path.join("output");
        let error = materialize(&f, &output, MaterializeLimits::default()).unwrap_err();
        assert!(
            matches!(&error, OciError::Unsupported { detail, .. } if detail == key),
            "{error}"
        );
        assert_no_staging(&f, &output);
    }
}

#[test]
fn pax_paths_links_whiteouts_and_limits() {
    let name = format!("{}/file", "p".repeat(110));
    let whiteout = format!("{}/.wh.file", "p".repeat(110));
    let link_name = format!("{}/sym", "q".repeat(110));
    let path_record = pax_record("path", &name);
    let mut link_record = pax_record("path", &link_name);
    link_record.extend(pax_record("linkpath", &name));
    let whiteout_record = pax_record("path", &whiteout);
    let limit = link_record
        .len()
        .max(path_record.len())
        .max(whiteout_record.len()) as u64;
    let lower = gnu_layer(&[
        (tar::EntryType::XHeader, "pax", &path_record),
        (tar::EntryType::Regular, "placeholder", b"data"),
        (tar::EntryType::XHeader, "pax", &link_record),
        (tar::EntryType::Symlink, "placeholder", b""),
        (
            tar::EntryType::XHeader,
            "pax",
            &pax_record("linkpath", &name),
        ),
        (tar::EntryType::Link, "hard", b""),
    ]);
    let upper = gnu_layer(&[
        (tar::EntryType::XHeader, "pax", &whiteout_record),
        (tar::EntryType::Regular, "placeholder", b""),
    ]);
    let f = materialization_fixture(vec![lower.clone(), upper.clone()], true);
    let output = f.path.join("output");
    let limits = MaterializeLimits {
        tar_metadata_bytes: limit,
        entries: 8,
        expanded_bytes: (lower.len() + upper.len()) as u64,
        compressed_bytes: f.manifest["layers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d["size"].as_u64().unwrap())
            .sum(),
        ..Default::default()
    };
    materialize(&f, &output, limits).unwrap();
    assert!(!output.join(&name).exists());
    assert_eq!(fs::read(output.join("hard")).unwrap(), b"data");
    assert_eq!(
        fs::read_link(output.join(link_name)).unwrap(),
        Path::new(&name)
    );
    fs::remove_dir_all(&output).unwrap();
    for limited in [
        MaterializeLimits {
            tar_metadata_bytes: limit - 1,
            ..limits
        },
        MaterializeLimits {
            entries: limits.entries - 1,
            ..limits
        },
        MaterializeLimits {
            compressed_bytes: limits.compressed_bytes - 1,
            ..limits
        },
        MaterializeLimits {
            expanded_bytes: limits.expanded_bytes - 1,
            ..limits
        },
    ] {
        assert!(matches!(
            materialize(&f, &output, limited),
            Err(OciError::Limit { .. })
        ));
        assert_no_staging(&f, &output);
    }
}

#[test]
fn times_and_device_nodes_of_distribution_images_are_skipped() {
    // Ubuntu's layers carry a PAX mtime on every entry; Amazon Linux's and MySQL's have /dev nodes.
    let mut long = pax_record("mtime", "1765756800.123456789");
    long.extend(pax_record("path", "etc/named"));
    long.extend(pax_record("atime", "1"));
    let f = materialization_fixture(
        vec![gnu_layer(&[
            (tar::EntryType::Char, "dev/null", b""),
            (tar::EntryType::Fifo, "dev/initctl", b""),
            (tar::EntryType::XHeader, "pax", &pax_record("mtime", "1.5")),
            (tar::EntryType::Regular, "file", b"data"),
            (tar::EntryType::XHeader, "pax", &long),
            (tar::EntryType::Regular, "placeholder", b"named"),
        ])],
        false,
    );
    let scan = |f: &Fixture| {
        nestlet_images::scan_oci_layers(
            &f.path,
            nestlet_images::GuestArch::Amd64,
            OciLimits::default(),
            MaterializeLimits::default(),
        )
    };
    scan(&f).unwrap();
    let output = f.path.join("output");
    materialize(&f, &output, MaterializeLimits::default()).unwrap();
    assert_eq!(fs::read(output.join("file")).unwrap(), b"data");
    assert_eq!(fs::read(output.join("etc/named")).unwrap(), b"named");
    assert!(!output.join("dev/null").exists());
    assert!(!output.join("dev/initctl").exists());
    for name in ["null", "etc/null", "device/null"] {
        let f =
            materialization_fixture(vec![gnu_layer(&[(tar::EntryType::Char, name, b"")])], false);
        let output = f.path.join("output");
        assert!(scan(&f).is_err());
        assert!(matches!(
            materialize(&f, &output, MaterializeLimits::default()),
            Err(OciError::Unsupported { .. })
        ));
        assert_no_staging(&f, &output);
    }
}

#[test]
fn rejects_unsafe_or_inconsistent_pax_metadata() {
    let pax = tar::EntryType::XHeader;
    let file = tar::EntryType::Regular;
    let sym = tar::EntryType::Symlink;
    let mut duplicate = pax_record("path", "a");
    duplicate.extend(pax_record("path", "b"));
    let bad: Vec<(Vec<u8>, tar::EntryType)> = vec![
        (b"99 path=a\n".to_vec(), file),
        (b"10 path=aX".to_vec(), file),
        (b"010 path=a\n".to_vec(), file),
        (b"10 path=\0\n".to_vec(), file),
        (Vec::new(), file),
        (duplicate, file),
        (pax_record("path", "../outside"), file),
        (pax_record("linkpath", "../outside"), sym),
        (pax_record("linkpath", "file"), file),
        (pax_record("size", "1"), file),
        (pax_record("uid", "1"), file),
        (pax_record("gid", "1"), file),
        (pax_record("GNU.sparse.map", "0,1"), file),
    ];
    for (record, kind) in bad {
        let f = materialization_fixture(
            vec![gnu_layer(&[
                (pax, "pax", &record),
                (kind, "placeholder", b""),
            ])],
            false,
        );
        let output = f.path.join("output");
        let outside = f.path.join("outside");
        fs::write(&outside, b"safe").unwrap();
        assert!(materialize(&f, &output, MaterializeLimits::default()).is_err());
        assert_eq!(fs::read(outside).unwrap(), b"safe");
        assert_no_staging(&f, &output);
    }
    let record = pax_record("path", "safe");
    for records in [
        vec![(pax, "pax", record.as_slice())],
        vec![
            (pax, "pax", record.as_slice()),
            (pax, "pax", record.as_slice()),
            (file, "x", b""),
        ],
        vec![
            (pax, "pax", record.as_slice()),
            (tar::EntryType::GNULongName, "x", b"a\0"),
            (file, "x", b""),
        ],
        vec![
            (tar::EntryType::GNULongName, "x", b"a\0"),
            (pax, "pax", record.as_slice()),
            (file, "x", b""),
        ],
        vec![
            (tar::EntryType::XGlobalHeader, "pax", record.as_slice()),
            (file, "x", b""),
        ],
    ] {
        let f = materialization_fixture(vec![gnu_layer(&records)], false);
        let output = f.path.join("output");
        assert!(materialize(&f, &output, MaterializeLimits::default()).is_err());
        assert_no_staging(&f, &output);
    }
}

#[test]
fn rejects_invalid_gnu_extensions_without_publication() {
    let long = tar::EntryType::GNULongName;
    let link = tar::EntryType::GNULongLink;
    let file = tar::EntryType::Regular;
    let sym = tar::EntryType::Symlink;
    let cases: Vec<Vec<(tar::EntryType, &str, &[u8])>> = vec![
        vec![(long, "x", b"unterminated"), (file, "x", b"")],
        vec![(long, "x", b"a\0b\0"), (file, "x", b"")],
        vec![(long, "x", b"a\0"), (long, "x", b"b\0"), (file, "x", b"")],
        vec![(long, "x", b"a\0")],
        vec![(link, "x", b"a\0"), (file, "x", b"")],
        vec![(long, "x", b"../outside\0"), (file, "x", b"bad")],
        vec![(link, "x", b"../outside\0"), (sym, "x", b"")],
        vec![
            (tar::EntryType::XHeader, "x", b"12 path=x\n"),
            (file, "x", b""),
        ],
    ];
    for records in cases {
        let f = materialization_fixture(vec![gnu_layer(&records)], false);
        let output = f.path.join("output");
        let outside = f.path.join("outside");
        fs::write(&outside, b"safe").unwrap();
        assert!(materialize(&f, &output, MaterializeLimits::default()).is_err());
        assert_eq!(fs::read(outside).unwrap(), b"safe");
        assert_no_staging(&f, &output);
    }
}

fn materialization_fixture(layers: Vec<Vec<u8>>, gzip: bool) -> Fixture {
    use std::io::Write;
    let mut f = Fixture::new();
    let mut desc = Vec::new();
    let mut diff = Vec::new();
    for data in &layers {
        diff.push(format!("sha256:{:x}", Sha256::digest(data)));
        let bytes = if gzip {
            let mut encoder =
                flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
            encoder.write_all(data).unwrap();
            encoder.finish().unwrap()
        } else {
            data.clone()
        };
        desc.push(descriptor(
            &f.path,
            if gzip {
                "application/vnd.oci.image.layer.v1.tar+gzip"
            } else {
                "application/vnd.oci.image.layer.v1.tar"
            },
            &bytes,
        ));
    }
    f.manifest["layers"] = json!(desc);
    f.config["rootfs"]["diff_ids"] = json!(diff);
    f.publish();
    f.layers = layers;
    f
}
#[test]
fn open_layout_remains_pinned_and_rejects_replaced_blob_directories() {
    use std::os::unix::fs::symlink;

    let fixture = materialization_fixture(
        vec![layer(&[("safe", b"data", tar::EntryType::Regular)])],
        false,
    );
    let root = fs::File::open(&fixture.path).unwrap();
    let moved = fixture.path.with_extension("pinned");
    fs::rename(&fixture.path, &moved).unwrap();
    symlink("/tmp", &fixture.path).unwrap();

    let described =
        nestlet_images::describe_oci_layout_at(&root, GuestArch::Amd64, OciLimits::default());
    let scanned = nestlet_images::scan_oci_layers_at(
        &root,
        GuestArch::Amd64,
        OciLimits::default(),
        MaterializeLimits::default(),
    );
    let replaced =
        nestlet_images::describe_oci_layout(&fixture.path, GuestArch::Amd64, OciLimits::default());
    fs::remove_file(&fixture.path).unwrap();
    fs::rename(&moved, &fixture.path).unwrap();

    assert!(described.is_ok());
    assert!(scanned.is_ok());
    assert!(replaced.is_err());

    let blobs = fixture.path.join("blobs/sha256");
    let held = fixture.path.join("blobs/sha256-held");
    fs::rename(&blobs, &held).unwrap();
    symlink("/tmp", &blobs).unwrap();
    let replaced =
        nestlet_images::describe_oci_layout_at(&root, GuestArch::Amd64, OciLimits::default());
    fs::remove_file(&blobs).unwrap();
    fs::rename(&held, &blobs).unwrap();
    assert!(replaced.is_err());
}

#[test]
fn pinned_layout_scan_rejects_escaping_symlinks() {
    let fixture = materialization_fixture(
        vec![link_layer(&[(
            "link",
            tar::EntryType::Symlink,
            "../../outside",
            b"",
        )])],
        false,
    );
    let root = fs::File::open(&fixture.path).unwrap();
    assert!(
        nestlet_images::describe_oci_layout_at(&root, GuestArch::Amd64, OciLimits::default())
            .is_ok()
    );
    assert!(
        nestlet_images::scan_oci_layers_at(
            &root,
            GuestArch::Amd64,
            OciLimits::default(),
            MaterializeLimits::default(),
        )
        .is_err()
    );
}

fn zstd_fixture(layers: Vec<Vec<u8>>) -> Fixture {
    let mut f = materialization_fixture(layers.clone(), false);
    for (i, data) in layers.iter().enumerate() {
        let mut encoder = zstd::stream::Encoder::new(Vec::new(), 3).unwrap();
        encoder.include_checksum(true).unwrap();
        std::io::copy(&mut data.as_slice(), &mut encoder).unwrap();
        let compressed = encoder.finish().unwrap();
        f.manifest["layers"][i] = descriptor(
            &f.path,
            "application/vnd.oci.image.layer.v1.tar+zstd",
            &compressed,
        );
    }
    f.publish();
    f
}

#[test]
fn materializes_zstd_layers_and_checks_aggregate_limits_and_integrity() {
    let lower = layer(&[
        ("old", b"old", tar::EntryType::Regular),
        ("keep", b"keep", tar::EntryType::Regular),
    ]);
    let upper = layer(&[
        (".wh.old", b"", tar::EntryType::Regular),
        ("new", b"new", tar::EntryType::Regular),
    ]);
    let mut f = zstd_fixture(vec![lower.clone(), upper.clone()]);
    let output = f.path.join("output");
    let compressed: u64 = f.manifest["layers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["size"].as_u64().unwrap())
        .sum();
    let exact = MaterializeLimits {
        compressed_bytes: compressed,
        expanded_bytes: (lower.len() + upper.len()) as u64,
        file_bytes: 4,
        entries: 4,
        ..Default::default()
    };
    materialize(&f, &output, exact).unwrap();
    assert!(!output.join("old").exists());
    assert_eq!(fs::read(output.join("keep")).unwrap(), b"keep");
    assert_eq!(fs::read(output.join("new")).unwrap(), b"new");
    fs::remove_dir_all(&output).unwrap();
    for limits in [
        MaterializeLimits {
            compressed_bytes: compressed - 1,
            ..exact
        },
        MaterializeLimits {
            expanded_bytes: exact.expanded_bytes - 1,
            ..exact
        },
        MaterializeLimits {
            file_bytes: 3,
            ..exact
        },
        MaterializeLimits {
            entries: 3,
            ..exact
        },
    ] {
        assert!(matches!(
            materialize(&f, &output, limits),
            Err(OciError::Limit { .. })
        ));
        assert_no_staging(&f, &output);
    }
    f.config["rootfs"]["diff_ids"][1] = json!(format!("sha256:{}", "0".repeat(64)));
    f.publish();
    assert!(matches!(
        materialize(&f, &output, exact),
        Err(OciError::Digest { .. })
    ));
    assert_no_staging(&f, &output);
    f.config["rootfs"]["diff_ids"][1] = json!(format!("sha256:{:x}", Sha256::digest(&upper)));
    f.manifest["layers"][1]["size"] = json!(f.manifest["layers"][1]["size"].as_u64().unwrap() + 1);
    f.publish();
    assert!(matches!(
        materialize(&f, &output, exact),
        Err(OciError::Size { .. })
    ));
    assert_no_staging(&f, &output);
    f.manifest["layers"][1]["size"] = json!(f.manifest["layers"][1]["size"].as_u64().unwrap() - 1);
    f.publish();
    let blob = f.blob_path(f.manifest["layers"][1]["digest"].as_str().unwrap());
    let original = fs::read(&blob).unwrap();
    let wrong = format!("sha256:{}", "0".repeat(64));
    fs::write(f.blob_path(&wrong), original).unwrap();
    f.manifest["layers"][1]["digest"] = json!(wrong);
    f.publish();
    assert!(matches!(
        materialize(&f, &output, exact),
        Err(OciError::Digest { .. })
    ));
    assert_no_staging(&f, &output);
}

#[test]
fn rejects_bad_zstd_frames_without_publication() {
    let data = layer(&[("file", b"hello", tar::EntryType::Regular)]);
    let mut f = zstd_fixture(vec![data]);
    let output = f.path.join("output");
    let original =
        fs::read(f.blob_path(f.manifest["layers"][0]["digest"].as_str().unwrap())).unwrap();
    let mut corrupt = original.clone();
    *corrupt.last_mut().unwrap() ^= 1;
    let mut trailing = original.clone();
    trailing.extend_from_slice(b"not a frame");
    let mut truncated_next = original.clone();
    truncated_next.extend_from_slice(&original[..original.len() - 1]);
    let mut truncated_skippable = original.clone();
    truncated_skippable.extend_from_slice(&[0x50, 0x2a, 0x4d, 0x18, 4, 0, 0, 0, 1]);
    for bytes in [
        original[..original.len() - 1].to_vec(),
        corrupt,
        trailing,
        truncated_next,
        truncated_skippable,
    ] {
        f.manifest["layers"][0] = descriptor(
            &f.path,
            "application/vnd.oci.image.layer.v1.tar+zstd",
            &bytes,
        );
        f.publish();
        assert!(materialize(&f, &output, MaterializeLimits::default()).is_err());
        assert_no_staging(&f, &output);
    }
}

#[test]
fn zstd_concatenated_and_skippable_frames_are_fully_metered() {
    let data = layer(&[("file", b"hello", tar::EntryType::Regular)]);
    let mut f = zstd_fixture(vec![data.clone()]);
    let output = f.path.join("output");
    let mut bytes = vec![0x50, 0x2a, 0x4d, 0x18, 3, 0, 0, 0, 1, 2, 3];
    bytes.extend(zstd::stream::encode_all(&data[..512], 3).unwrap());
    bytes.extend_from_slice(&[0x51, 0x2a, 0x4d, 0x18, 2, 0, 0, 0, 4, 5]);
    bytes.extend(zstd::stream::encode_all(&data[512..], 3).unwrap());
    bytes.extend_from_slice(&[0x5f, 0x2a, 0x4d, 0x18, 1, 0, 0, 0, 6]);
    f.manifest["layers"][0] = descriptor(
        &f.path,
        "application/vnd.oci.image.layer.v1.tar+zstd",
        &bytes,
    );
    f.publish();
    let limits = MaterializeLimits {
        compressed_bytes: bytes.len() as u64,
        expanded_bytes: data.len() as u64,
        ..Default::default()
    };
    materialize(&f, &output, limits).unwrap();
    assert_eq!(fs::read(output.join("file")).unwrap(), b"hello");
    fs::remove_dir_all(&output).unwrap();
    for limits in [
        MaterializeLimits {
            compressed_bytes: limits.compressed_bytes - 1,
            ..limits
        },
        MaterializeLimits {
            expanded_bytes: limits.expanded_bytes - 1,
            ..limits
        },
    ] {
        assert!(matches!(
            materialize(&f, &output, limits),
            Err(OciError::Limit { .. })
        ));
        assert_no_staging(&f, &output);
    }
    let blob = f.blob_path(f.manifest["layers"][0]["digest"].as_str().unwrap());
    bytes[8] ^= 1;
    fs::write(blob, bytes).unwrap();
    assert!(matches!(
        materialize(&f, &output, limits),
        Err(OciError::Digest { .. })
    ));
    assert_no_staging(&f, &output);
}

#[test]
fn zstd_window_limit_is_configurable() {
    let data = layer(&[("file", b"hello", tar::EntryType::Regular)]);
    let mut f = zstd_fixture(vec![data.clone()]);
    let output = f.path.join("output");
    // A valid frame with a 16 MiB window and one final raw block.
    let mut bytes = vec![0x28, 0xb5, 0x2f, 0xfd, 0x00, 0x70];
    let header = ((data.len() as u32) << 3) | 1;
    bytes.extend_from_slice(&header.to_le_bytes()[..3]);
    bytes.extend_from_slice(&data);
    f.manifest["layers"][0] = descriptor(
        &f.path,
        "application/vnd.oci.image.layer.v1.tar+zstd",
        &bytes,
    );
    f.publish();
    let error = materialize(&f, &output, MaterializeLimits::default()).unwrap_err();
    assert!(error.to_string().contains("too much memory"), "{error}");
    assert_no_staging(&f, &output);
    materialize(
        &f,
        &output,
        MaterializeLimits {
            zstd_window_log_max: 24,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(fs::read(output.join("file")).unwrap(), b"hello");
    fs::remove_dir_all(&output).unwrap();
    for log in [0, 9, 23, 32] {
        assert!(
            materialize(
                &f,
                &output,
                MaterializeLimits {
                    zstd_window_log_max: log,
                    ..Default::default()
                }
            )
            .is_err()
        );
        assert_no_staging(&f, &output);
    }
}

fn materialize(
    f: &Fixture,
    output: &Path,
    limits: MaterializeLimits,
) -> Result<nestlet_images::VerifiedOci, OciError> {
    materialize_oci_layout(
        &f.path,
        output,
        GuestArch::Amd64,
        OciLimits::default(),
        limits,
    )
}
fn assert_no_staging(f: &Fixture, output: &Path) {
    assert!(!output.exists());
    assert!(!fs::read_dir(&f.path).unwrap().any(|e| {
        e.unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".nestlet-oci-")
    }));
}

#[test]
fn materializes_layers_whiteouts_and_opaque_independent_of_order() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let regular = tar::EntryType::Regular;
    let lower = layer(&[
        ("d", b"", tar::EntryType::Directory),
        ("d/old", b"old", regular),
        ("d/gone", b"gone", regular),
        ("keep", b"keep", regular),
        ("untouched", b"safe", regular),
        ("delete", b"gone", regular),
    ]);
    let upper = layer(&[
        ("d/new", b"new", regular),
        ("d/.wh..wh..opq", b"", regular),
        (".wh.keep", b"", regular),
        ("keep", b"replacement", regular),
        (".wh.delete", b"", regular),
    ]);
    for gzip in [false, true] {
        let f = materialization_fixture(vec![lower.clone(), upper.clone()], gzip);
        let output = f.path.join("output");
        let result = materialize(&f, &output, MaterializeLimits::default()).unwrap();
        assert_eq!(result.layer_count, 2);
        assert_eq!(fs::read(output.join("d/new")).unwrap(), b"new");
        assert_eq!(
            fs::metadata(output.join("d")).unwrap().permissions().mode() & 0o777,
            0o750
        );
        assert!(!output.join("d/old").exists());
        assert!(!output.join("d/gone").exists());
        assert_eq!(fs::read(output.join("keep")).unwrap(), b"replacement");
        assert_eq!(fs::read(output.join("untouched")).unwrap(), b"safe");
        assert!(!output.join("delete").exists());
        let m = fs::metadata(output.join("keep")).unwrap();
        assert_eq!(m.permissions().mode() & 0o777, 0o640);
        assert_eq!(m.uid(), fs::metadata(&f.path).unwrap().uid());
        assert_eq!(m.gid(), fs::metadata(&f.path).unwrap().gid());
        assert!(materialize(&f, &output, MaterializeLimits::default()).is_err());
        assert_eq!(fs::read(output.join("keep")).unwrap(), b"replacement");
    }
}

#[test]
fn materializes_relative_link_chains_and_cross_layer_hardlinks() {
    use std::os::unix::fs::MetadataExt;
    let regular = tar::EntryType::Regular;
    let sym = tar::EntryType::Symlink;
    let hard = tar::EntryType::Link;
    let lower = link_layer(&[
        ("real/original", regular, "", b"contents"),
        ("real/obsolete", regular, "", b"old"),
        ("alias", sym, "real", b""),
        ("chain", sym, "alias", b""),
    ]);
    let upper = link_layer(&[
        ("chain/new", regular, "", b"new"),
        ("chain/.wh.obsolete", regular, "", b""),
        ("second", hard, "chain/../real/original", b""),
        ("real/up", sym, "../chain/new", b""),
    ]);
    let f = materialization_fixture(vec![lower, upper], true);
    let output = f.path.join("output");
    materialize(&f, &output, MaterializeLimits::default()).unwrap();
    assert_eq!(fs::read(output.join("chain/new")).unwrap(), b"new");
    assert_eq!(fs::read(output.join("real/up")).unwrap(), b"new");
    assert!(!output.join("real/obsolete").exists());
    let original = fs::metadata(output.join("real/original")).unwrap();
    let second = fs::metadata(output.join("second")).unwrap();
    assert_eq!(
        (original.dev(), original.ino()),
        (second.dev(), second.ino())
    );
    assert_eq!(
        fs::read_link(output.join("chain")).unwrap(),
        Path::new("alias")
    );
}

#[test]
fn materializes_guest_absolute_links_from_resolved_parent() {
    let regular = tar::EntryType::Regular;
    let sym = tar::EntryType::Symlink;
    let input = link_layer(&[
        ("target/file", regular, "", b"inside"),
        ("redirect", sym, "deep/actual", b""),
        ("nested/absolute", sym, "/target/file", b""),
        ("nested/root", sym, "/", b""),
        ("root", sym, "/", b""),
        ("redirect/link", sym, "/target/file", b""),
        ("redirect/root", sym, "/", b""),
    ]);
    let f = materialization_fixture(vec![input], false);
    let output = f.path.join("output");
    materialize(&f, &output, MaterializeLimits::default()).unwrap();
    for (name, target) in [
        ("nested/absolute", "../target/file"),
        ("nested/root", ".."),
        ("root", "."),
        ("deep/actual/link", "../../target/file"),
        ("deep/actual/root", "../.."),
    ] {
        assert_eq!(fs::read_link(output.join(name)).unwrap(), Path::new(target));
    }
    assert_eq!(fs::read(output.join("nested/absolute")).unwrap(), b"inside");
    assert_eq!(fs::read(output.join("redirect/link")).unwrap(), b"inside");
    assert_eq!(
        fs::read(output.join("redirect/root/target/file")).unwrap(),
        b"inside"
    );
}

#[test]
fn materializes_normalized_modes_and_rejects_unsupported_modes() {
    use std::os::unix::fs::MetadataExt;

    fn set_field(bytes: &mut [u8], offset: usize, field: usize, value: u32) {
        bytes[offset + field..offset + field + 8]
            .copy_from_slice(format!("{value:07o}\0").as_bytes());
        bytes[offset + 148..offset + 156].fill(b' ');
        let sum: u32 = bytes[offset..offset + 512].iter().map(|b| *b as u32).sum();
        bytes[offset + 148..offset + 156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    }

    for (name, mode) in [
        (".", 0o3775),
        ("entry", 0o1777),
        ("entry", 0o2755),
        ("entry", 0o3775),
    ] {
        let mut bytes = layer(&[(name, b"", tar::EntryType::Directory)]);
        set_field(&mut bytes, 0, 100, mode);
        let f = materialization_fixture(vec![bytes], false);
        let output = f.path.join("output");
        materialize(&f, &output, MaterializeLimits::default()).unwrap();
        let actual = fs::metadata(output.join(name)).unwrap();
        let owner = fs::metadata(&f.path).unwrap();
        assert_eq!(actual.mode() & 0o7777, mode);
        assert_eq!((actual.uid(), actual.gid()), (owner.uid(), owner.gid()));
    }

    for mode in [0o4755, 0o2755, 0o6755] {
        let mut bytes = layer(&[("entry", b"x", tar::EntryType::Regular)]);
        set_field(&mut bytes, 0, 100, mode);
        let f = materialization_fixture(vec![bytes], false);
        let output = f.path.join("output");
        materialize(&f, &output, MaterializeLimits::default()).unwrap();
        let actual = fs::metadata(output.join("entry")).unwrap();
        let owner = fs::metadata(&f.path).unwrap();
        assert_eq!(actual.mode() & 0o7777, 0o755);
        assert_eq!((actual.uid(), actual.gid()), (owner.uid(), owner.gid()));
    }

    for (kind, mode) in [
        (tar::EntryType::Regular, 0o1644),
        (tar::EntryType::Directory, 0o4777),
        (tar::EntryType::Directory, 0o7777),
        (tar::EntryType::Directory, 0o10000),
        (tar::EntryType::Regular, 0o10000),
        (tar::EntryType::Link, 0o1644),
        (tar::EntryType::Symlink, 0o1777),
        (tar::EntryType::Symlink, 0o4777),
        (tar::EntryType::Symlink, 0o7776),
    ] {
        let mut bytes = link_layer(&[("entry", kind, "target", b"")]);
        set_field(&mut bytes, 0, 100, mode);
        let f = materialization_fixture(vec![bytes], false);
        let output = f.path.join("output");
        assert!(materialize(&f, &output, MaterializeLimits::default()).is_err());
        assert_no_staging(&f, &output);
    }

    for (file_mode, link_mode, different_owner, succeeds) in [
        (0o4755, 0o2755, false, true),
        (0o6755, 0o755, false, true),
        (0o4755, 0o2754, false, false),
        (0o4755, 0o2755, true, false),
    ] {
        let mut bytes = link_layer(&[
            ("file", tar::EntryType::Regular, "", b"x"),
            ("link", tar::EntryType::Link, "file", b""),
        ]);
        set_field(&mut bytes, 0, 100, file_mode);
        set_field(&mut bytes, 1024, 100, link_mode);
        if different_owner {
            let uid = tar::Header::from_byte_slice(&bytes[..512]).uid().unwrap();
            set_field(&mut bytes, 1024, 108, if uid == 0 { 1 } else { 0 });
        }
        let f = materialization_fixture(vec![bytes], false);
        let output = f.path.join("output");
        let result = materialize(&f, &output, MaterializeLimits::default());
        if succeeds {
            result.unwrap();
            let file = fs::metadata(output.join("file")).unwrap();
            let link = fs::metadata(output.join("link")).unwrap();
            let owner = fs::metadata(&f.path).unwrap();
            assert_eq!(file.mode() & 0o7777, 0o755);
            assert_eq!((file.uid(), file.gid()), (owner.uid(), owner.gid()));
            assert_eq!((file.dev(), file.ino()), (link.dev(), link.ino()));
        } else {
            assert!(result.is_err());
            assert_no_staging(&f, &output);
        }
    }
}

#[test]
fn opaque_whiteout_through_symlink_removes_only_lower_children() {
    let regular = tar::EntryType::Regular;
    let sym = tar::EntryType::Symlink;
    let lower = link_layer(&[
        ("real/old", regular, "", b"old"),
        ("other", regular, "", b"keep"),
        ("alias", sym, "real", b""),
    ]);
    let upper = link_layer(&[
        ("alias/new", regular, "", b"new"),
        ("alias/.wh..wh..opq", regular, "", b""),
    ]);
    let f = materialization_fixture(vec![lower, upper], false);
    let output = f.path.join("output");
    materialize(&f, &output, MaterializeLimits::default()).unwrap();
    assert_eq!(fs::read(output.join("real/new")).unwrap(), b"new");
    assert!(!output.join("real/old").exists());
    assert_eq!(fs::read(output.join("other")).unwrap(), b"keep");
}

#[test]
fn preserves_hardlinks_with_non_readable_mode() {
    use std::os::unix::fs::MetadataExt;
    let mut bytes = link_layer(&[
        ("file", tar::EntryType::Regular, "", b"x"),
        ("link", tar::EntryType::Link, "file", b""),
    ]);
    for offset in [0, 1024] {
        bytes[offset + 100..offset + 108].copy_from_slice(b"0000000\0");
        bytes[offset + 148..offset + 156].fill(b' ');
        let sum: u32 = bytes[offset..offset + 512].iter().map(|b| *b as u32).sum();
        bytes[offset + 148..offset + 156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    }
    let f = materialization_fixture(vec![bytes], false);
    let output = f.path.join("output");
    materialize(&f, &output, MaterializeLimits::default()).unwrap();
    let a = fs::metadata(output.join("file")).unwrap();
    let b = fs::metadata(output.join("link")).unwrap();
    assert_eq!(a.mode() & 0o777, 0);
    assert_eq!((a.dev(), a.ino()), (b.dev(), b.ino()));
}

#[test]
fn rejects_escaping_link_chains_and_preserves_outside_files() {
    let regular = tar::EntryType::Regular;
    let sym = tar::EntryType::Symlink;
    let hard = tar::EntryType::Link;
    let cases = [
        link_layer(&[("bad", sym, "../outside", b"")]),
        link_layer(&[("bad", sym, "/../outside", b"")]),
        link_layer(&[("bad", hard, "/etc/passwd", b"")]),
        link_layer(&[("a", sym, "/b", b""), ("b", sym, "/a", b"")]),
        link_layer(&[("a", sym, "/b/../../outside", b""), ("b", sym, "dir", b"")]),
        link_layer(&[("dir/link", sym, "../../outside", b"")]),
        link_layer(&[("bad", hard, "../outside", b"")]),
        link_layer(&[("a", sym, "b", b""), ("b", sym, "a", b"")]),
        link_layer(&[("a", sym, "missing/../../outside", b"")]),
        link_layer(&[("dir/a", sym, "x/..", b""), ("dir/x", sym, "..", b"")]),
    ];
    for input in cases {
        let f = materialization_fixture(vec![input], false);
        let outside = f.path.join("outside");
        fs::write(&outside, b"untouched").unwrap();
        let output = f.path.join("output");
        assert!(materialize(&f, &output, MaterializeLimits::default()).is_err());
        assert_eq!(fs::read(outside).unwrap(), b"untouched");
        assert_no_staging(&f, &output);
    }
    let lower = link_layer(&[
        ("alias", sym, "safe", b""),
        ("safe/file", regular, "", b"inside"),
    ]);
    let upper = link_layer(&[
        ("safe", sym, "../outside", b""),
        ("alias/file", regular, "", b"bad"),
    ]);
    let f = materialization_fixture(vec![lower, upper], false);
    let outside = f.path.join("outside");
    fs::write(&outside, b"untouched").unwrap();
    let output = f.path.join("output");
    assert!(materialize(&f, &output, MaterializeLimits::default()).is_err());
    assert_eq!(fs::read(outside).unwrap(), b"untouched");
    assert_no_staging(&f, &output);
}

#[test]
fn materialization_enforces_limits_and_integrity_without_publication() {
    let data = layer(&[("file", b"hello", tar::EntryType::Regular)]);
    let mut f = materialization_fixture(vec![data.clone()], true);
    let output = f.path.join("output");
    let compressed = f.manifest["layers"][0]["size"].as_u64().unwrap();
    let exact = MaterializeLimits {
        compressed_bytes: compressed,
        expanded_bytes: data.len() as u64,
        file_bytes: 5,
        entries: 1,
        ..Default::default()
    };
    materialize(&f, &output, exact).unwrap();
    fs::remove_dir_all(&output).unwrap();
    for limits in [
        MaterializeLimits {
            compressed_bytes: compressed - 1,
            ..exact
        },
        MaterializeLimits {
            expanded_bytes: data.len() as u64 - 1,
            ..exact
        },
        MaterializeLimits {
            compressed_bytes: 1,
            ..Default::default()
        },
        MaterializeLimits {
            expanded_bytes: 1,
            ..Default::default()
        },
        MaterializeLimits {
            file_bytes: 4,
            ..Default::default()
        },
        MaterializeLimits {
            entries: 0,
            ..Default::default()
        },
    ] {
        assert!(matches!(
            materialize(&f, &output, limits),
            Err(OciError::Limit { .. })
        ));
        assert_no_staging(&f, &output);
    }
    f.config["rootfs"]["diff_ids"][0] = json!(format!("sha256:{}", "0".repeat(64)));
    f.publish();
    assert!(matches!(
        materialize(&f, &output, MaterializeLimits::default()),
        Err(OciError::Digest { .. })
    ));
    assert_no_staging(&f, &output);
    f.config["rootfs"]["diff_ids"][0] = json!(format!("sha256:{:x}", Sha256::digest(&data)));
    f.publish();
    let blob = f.blob_path(f.manifest["layers"][0]["digest"].as_str().unwrap());
    let mut bytes = fs::read(&blob).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    fs::write(blob, bytes).unwrap();
    assert!(materialize(&f, &output, MaterializeLimits::default()).is_err());
    assert_no_staging(&f, &output);
}

#[test]
fn materialization_rejects_unsafe_records_and_paths() {
    let regular = tar::EntryType::Regular;
    let mut unsafe_path = layer(&[("good", b"x", regular)]);
    unsafe_path[..100].fill(0);
    unsafe_path[..9].copy_from_slice(b"../escape");
    unsafe_path[148..156].fill(b' ');
    let sum: u32 = unsafe_path[..512].iter().map(|b| *b as u32).sum();
    let checksum = format!("{sum:06o}\0 ");
    unsafe_path[148..156].copy_from_slice(checksum.as_bytes());
    let mut absolute_path = layer(&[("good", b"x", regular)]);
    absolute_path[..100].fill(0);
    absolute_path[..7].copy_from_slice(b"/escape");
    absolute_path[148..156].fill(b' ');
    let sum: u32 = absolute_path[..512].iter().map(|b| *b as u32).sum();
    absolute_path[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    let link = layer(&[("link", b"", tar::EntryType::Symlink)]);
    let hardlink = layer(&[("link", b"", tar::EntryType::Link)]);
    let fifo = layer(&[("pipe", b"", tar::EntryType::Fifo)]);
    let pax = layer(&[("pax", b"", tar::EntryType::XHeader)]);
    for input in [unsafe_path, absolute_path, link, hardlink, fifo, pax] {
        let f = materialization_fixture(vec![input], false);
        let output = f.path.join("output");
        assert!(materialize(&f, &output, MaterializeLimits::default()).is_err());
        assert_no_staging(&f, &output);
        assert!(!f.path.join("escape").exists());
    }
}

#[test]
fn materialization_limits_are_aggregate_and_metadata_failures_leave_nothing() {
    let a = layer(&[("a", b"a", tar::EntryType::Regular)]);
    let b = layer(&[("b", b"b", tar::EntryType::Regular)]);
    let mut f = materialization_fixture(vec![a.clone(), b.clone()], false);
    let output = f.path.join("output");
    for limits in [
        MaterializeLimits {
            compressed_bytes: (a.len() + b.len() - 1) as u64,
            ..Default::default()
        },
        MaterializeLimits {
            expanded_bytes: (a.len() + b.len() - 1) as u64,
            ..Default::default()
        },
        MaterializeLimits {
            entries: 1,
            ..Default::default()
        },
    ] {
        assert!(materialize(&f, &output, limits).is_err());
        assert_no_staging(&f, &output);
    }
    f.config["architecture"] = json!("arm64");
    f.publish();
    assert!(matches!(
        materialize(&f, &output, MaterializeLimits::default()),
        Err(OciError::Platform { .. })
    ));
    assert_no_staging(&f, &output);
    f.config["architecture"] = json!("amd64");
    f.publish();
    fs::remove_file(f.blob_path(f.manifest["layers"][1]["digest"].as_str().unwrap())).unwrap();
    assert!(materialize(&f, &output, MaterializeLimits::default()).is_err());
    assert_no_staging(&f, &output);
}

#[test]
fn concurrent_materialization_does_not_replace_published_result() {
    let f = materialization_fixture(
        vec![layer(&[("file", b"complete", tar::EntryType::Regular)])],
        false,
    );
    let output = f.path.join("output");
    let results = std::thread::scope(|scope| {
        let first = scope.spawn(|| materialize(&f, &output, MaterializeLimits::default()));
        let second = scope.spawn(|| materialize(&f, &output, MaterializeLimits::default()));
        (first.join().unwrap(), second.join().unwrap())
    });
    assert_ne!(results.0.is_ok(), results.1.is_ok());
    assert_eq!(fs::read(output.join("file")).unwrap(), b"complete");
    assert!(!fs::read_dir(&f.path).unwrap().any(|e| {
        e.unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".nestlet-oci-")
    }));
}

#[test]
fn materialization_checks_digest_of_extracted_tar_and_rejects_trailing_data() {
    let data = layer(&[("file", b"hello", tar::EntryType::Regular)]);
    let f = materialization_fixture(vec![data.clone()], false);
    let output = f.path.join("output");
    let blob = f.blob_path(f.manifest["layers"][0]["digest"].as_str().unwrap());
    let mut changed = data;
    changed[512] ^= 1;
    fs::write(&blob, changed).unwrap();
    assert!(matches!(
        materialize(&f, &output, MaterializeLimits::default()),
        Err(OciError::Digest { .. })
    ));
    assert_no_staging(&f, &output);

    let mut truncated = layer(&[("file", b"hello", tar::EntryType::Regular)]);
    truncated.truncate(truncated.len() - 1024);
    let f = materialization_fixture(vec![truncated], false);
    let output = f.path.join("output");
    assert!(materialize(&f, &output, MaterializeLimits::default()).is_err());
    assert_no_staging(&f, &output);

    let mut trailing = layer(&[("file", b"hello", tar::EntryType::Regular)]);
    trailing.extend_from_slice(&[1; 512]);
    trailing.extend_from_slice(&[0; 1024]);
    let f = materialization_fixture(vec![trailing], false);
    let output = f.path.join("output");
    assert!(materialize(&f, &output, MaterializeLimits::default()).is_err());
    assert_no_staging(&f, &output);
}

#[test]
#[ignore = "requires a generated OCI fixture and privileges to preserve uid/gid 0"]
fn materializes_real_offline_fixture() {
    let path = std::env::var_os("NESTLET_OCI_FIXTURE").expect("NESTLET_OCI_FIXTURE is required");
    let parent = tempfile::tempdir().unwrap();
    let output = parent.path().join("root");
    let result = materialize_oci_layout(
        path,
        &output,
        GuestArch::Amd64,
        OciLimits::default(),
        MaterializeLimits::default(),
    )
    .unwrap();
    assert_eq!(result.layer_count, 2);
    assert_eq!(
        fs::read(output.join("preserved.txt")).unwrap(),
        b"preserved lower file\n"
    );
    assert!(!output.join("removed.txt").exists());
    assert!(output.join("workload").is_file());
    assert!(!output.join("oci-entrypoint-ran").exists());
}

#[test]
#[ignore = "requires a previously generated local OCI fixture"]
fn verifies_real_offline_fixture() {
    let path = std::env::var_os("NESTLET_OCI_FIXTURE").expect("NESTLET_OCI_FIXTURE is required");
    let result = verify_oci_layout(path, GuestArch::Amd64, OciLimits::default()).unwrap();
    assert_eq!(result.layer_count, 2);
    assert_eq!(result.config["config"]["Cmd"][0], "sentinel");
}

#[test]
fn documented_default_limits_are_stable() {
    const GIB: u64 = 1024 * 1024 * 1024;
    let input = InputLimits::default();
    assert_eq!((input.bytes, input.blobs), (16 * GIB, 1024));
    let oci = OciLimits::default();
    assert_eq!(
        (
            oci.index_bytes,
            oci.manifest_bytes,
            oci.config_bytes,
            oci.layers,
            oci.blob_bytes,
            oci.total_blob_bytes
        ),
        (1 << 20, 4 << 20, 16 << 20, 128, 4 * GIB, 16 * GIB)
    );
    let materialize = MaterializeLimits::default();
    assert_eq!(
        (
            materialize.compressed_bytes,
            materialize.expanded_bytes,
            materialize.file_bytes,
            materialize.tar_metadata_bytes,
            materialize.zstd_window_log_max,
            materialize.entries,
            materialize.path_bytes
        ),
        (
            16 * GIB,
            32 * GIB,
            4 * GIB,
            64 * 1024,
            23,
            1_000_000,
            256 << 20
        )
    );
}

#[test]
fn many_long_paths_hit_the_path_memory_budget_before_publication() {
    let regular = tar::EntryType::Regular;
    let names: Vec<String> = (0..64)
        .map(|i| format!("{i:04}{}", "n".repeat(196)))
        .collect();
    let entries: Vec<_> = names
        .iter()
        .map(|n| (n.as_str(), &b""[..], regular))
        .collect();
    let f = materialization_fixture(vec![layer(&entries)], true);
    let output = f.path.join("output");
    let per_entry = 200 + 128;
    let at = |n: u64| MaterializeLimits {
        path_bytes: n * per_entry,
        ..Default::default()
    };
    materialize(&f, &output, at(64)).unwrap();
    let fresh = f.path.join("output2");
    let error = materialize(&f, &fresh, at(63)).unwrap_err();
    assert!(
        matches!(error, OciError::Limit { ref context, .. } if context == "entry path memory"),
        "{error}"
    );
    assert!(!fresh.exists());
    assert_no_staging(&f, &fresh);
}

#[test]
fn layer_directory_replacing_a_symlink_is_not_cleared_through_the_old_link() {
    let regular = tar::EntryType::Regular;
    let sym = tar::EntryType::Symlink;
    let lower = link_layer(&[
        ("usr/lib/libc.so", regular, "", b"libc"),
        ("usr/lib/libm.so", regular, "", b"libm"),
        ("lib", sym, "usr/lib", b""),
    ]);
    let upper = layer(&[
        ("lib", b"", tar::EntryType::Directory),
        ("lib/.wh..wh..opq", b"", regular),
        ("lib/.wh.libm.so", b"", regular),
        ("lib/x", b"x", regular),
    ]);
    let f = materialization_fixture(vec![lower, upper], false);
    let output = f.path.join("output");
    materialize(&f, &output, MaterializeLimits::default()).unwrap();
    // The replaced symlink's old target keeps its contents.
    assert_eq!(fs::read(output.join("usr/lib/libc.so")).unwrap(), b"libc");
    assert_eq!(fs::read(output.join("usr/lib/libm.so")).unwrap(), b"libm");
    // `lib` is now a real directory holding only this layer's entries.
    assert!(fs::symlink_metadata(output.join("lib")).unwrap().is_dir());
    let mut names: Vec<_> = fs::read_dir(output.join("lib"))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    names.sort();
    assert_eq!(names, ["x"]);
}

#[test]
fn whiteout_under_an_unreplaced_symlink_still_follows_it() {
    let regular = tar::EntryType::Regular;
    let sym = tar::EntryType::Symlink;
    let lower = link_layer(&[
        ("usr/lib/old", regular, "", b"old"),
        ("usr/lib/keep", regular, "", b"keep"),
        ("lib", sym, "usr/lib", b""),
    ]);
    let upper = layer(&[("lib/.wh.old", b"", regular)]);
    let f = materialization_fixture(vec![lower, upper], false);
    let output = f.path.join("output");
    materialize(&f, &output, MaterializeLimits::default()).unwrap();
    assert!(!output.join("usr/lib/old").exists());
    assert_eq!(fs::read(output.join("usr/lib/keep")).unwrap(), b"keep");
    assert_eq!(
        fs::read_link(output.join("lib")).unwrap(),
        Path::new("usr/lib")
    );
}

#[test]
fn duplicate_index_entries_for_one_manifest_are_one_candidate() {
    let f = materialization_fixture(
        vec![layer(&[("selected", b"ok", tar::EntryType::Regular)])],
        false,
    );
    let mut index = f.read_index();
    let mut tagged = index["manifests"][0].clone();
    tagged["annotations"] = json!({"org.opencontainers.image.ref.name": "latest"});
    index["manifests"].as_array_mut().unwrap().push(tagged);
    f.index(index);
    let output = f.path.join("output");
    let result = materialize(&f, &output, MaterializeLimits::default()).unwrap();
    assert_eq!(result.layer_count, 1);
    assert_eq!(fs::read(output.join("selected")).unwrap(), b"ok");
    // Two different compatible manifests are still ambiguous.
    let mut index = f.read_index();
    index["manifests"]
        .as_array_mut()
        .unwrap()
        .push(distinct_manifest(&f));
    f.index(index);
    assert!(matches!(f.verify(), Err(OciError::Ambiguous { .. })));
}
