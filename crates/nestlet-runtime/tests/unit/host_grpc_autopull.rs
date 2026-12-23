//! Machine starts from an image the catalog lacks, against a registry that lives in the test.

use super::*;
use crate::RegistryPolicy;
use nestlet_images::GuestArch;
use sha2::{Digest, Sha256};
use std::net::SocketAddr;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

fn sha(bytes: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(bytes))
}

/// A one-layer image under `/v2/app/` of a plain-HTTP registry that counts what it serves.
struct Registry {
    addr: SocketAddr,
    manifest_digest: String,
    /// Requests for a manifest by tag or digest.
    manifests: Arc<AtomicUsize>,
}

impl Registry {
    /// `slow` holds every manifest answer back so concurrent callers overlap; `lying` answers any
    /// manifest request with this image, as a compromised registry would.
    async fn start(slow: bool, lying: bool) -> Self {
        let layer = crate::images::tests::rootfs();
        let config = serde_json::json!({
            "architecture": GuestArch::native().oci_name(), "os": "linux",
            "rootfs": {"type": "layers", "diff_ids": [sha(&layer)]}, "config": {},
        })
        .to_string()
        .into_bytes();
        let manifest = serde_json::json!({
            "schemaVersion": 2, "mediaType": "application/vnd.oci.image.manifest.v1+json",
            "config": {"mediaType": "application/vnd.oci.image.config.v1+json", "digest": sha(&config), "size": config.len()},
            "layers": [{"mediaType": "application/vnd.oci.image.layer.v1.tar", "digest": sha(&layer), "size": layer.len()}],
        })
        .to_string()
        .into_bytes();
        let manifest_digest = sha(&manifest);
        let manifests = Arc::new(AtomicUsize::new(0));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (served, digest, count) = (manifest, manifest_digest.clone(), manifests.clone());
        tokio::spawn(async move {
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                let (served, digest, count) = (served.clone(), digest.clone(), count.clone());
                let (layer, config) = (layer.clone(), config.clone());
                tokio::spawn(async move {
                    let mut reader = BufReader::new(stream);
                    let mut line = String::new();
                    reader.read_line(&mut line).await.unwrap();
                    let path = line.split_whitespace().nth(1).unwrap_or("/").to_owned();
                    let rest = path.strip_prefix("/v2/app/").unwrap_or_default();
                    let body = match rest.split_once('/').unwrap_or_default() {
                        ("manifests", name) if lying || name == "1.0" || name == digest => {
                            count.fetch_add(1, Ordering::SeqCst);
                            if slow {
                                tokio::time::sleep(Duration::from_millis(200)).await;
                            }
                            Some(served)
                        }
                        ("blobs", name) if name == sha(&layer) => Some(layer),
                        ("blobs", name) if name == sha(&config) => Some(config),
                        _ => None,
                    };
                    let (status, body) = body.map_or((404, vec![]), |body| (200, body));
                    let head = format!(
                        "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let stream = reader.get_mut();
                    let _ = stream.write_all(head.as_bytes()).await;
                    let _ = stream.write_all(&body).await;
                    let _ = stream.shutdown().await;
                });
            }
        });
        Self {
            addr,
            manifest_digest,
            manifests,
        }
    }

    fn name(&self) -> String {
        format!("127.0.0.1:{}", self.addr.port())
    }

    fn pulls(&self) -> usize {
        self.manifests.load(Ordering::SeqCst)
    }
}

/// A host that permits only `registry`, or none.
fn host(registry: Option<&Registry>) -> Fixture {
    let mut f = fixture(&[], 4);
    let policies: Vec<RegistryPolicy> = registry
        .map(|registry| {
            serde_json::from_value(
                serde_json::json!({"name": registry.name(), "insecure_http": true}),
            )
            .unwrap()
        })
        .into_iter()
        .collect();
    f.service = f
        .service
        .with_registries(Registries::new(&policies).unwrap());
    f
}

impl Fixture {
    fn start_image(
        &self,
        request_id: &str,
        reference: &str,
    ) -> impl Future<Output = Result<wire::Machine, Status>> {
        self.start_with(wire::CreateMachineRequest {
            request_id: request_id.into(),
            name: request_id.into(),
            disk_id: String::new(),
            image: Some(wire::ImageRef {
                host_id: String::new(),
                reference: reference.into(),
            }),
            ..request()
        })
    }

    fn catalog(&self) -> ImageCatalog {
        ImageCatalog::open(&self.store, crate::ImageLimits::default()).unwrap()
    }

    /// Nothing booted and nothing entered the catalog.
    fn assert_untouched(&self) {
        assert!(self.probe.image_boots.lock().unwrap().is_empty());
        assert!(self.catalog().list().unwrap().is_empty());
    }
}

#[tokio::test]
async fn a_missing_tag_is_pulled_on_start_and_a_cached_one_is_not() {
    let registry = Registry::start(false, false).await;
    let f = host(Some(&registry));
    let reference = format!("{}/app:1.0", registry.name());
    let first = f.start_image("a", &reference).await.unwrap();
    assert_eq!(first.image_digest, registry.manifest_digest);
    assert_eq!(registry.pulls(), 1);
    assert_eq!(
        f.catalog().inspect(&reference).unwrap().info.tags,
        std::slice::from_ref(&reference)
    );
    // Cached: no registry contact, by tag and by the digest the pull pinned.
    let second = f.start_image("b", &reference).await.unwrap();
    f.start_image("c", &first.image_digest).await.unwrap();
    assert_eq!(second.image_digest, first.image_digest);
    assert_eq!(registry.pulls(), 1);
}

#[tokio::test]
async fn concurrent_first_starts_share_one_pull() {
    let registry = Registry::start(true, false).await;
    let f = host(Some(&registry));
    let reference = format!("{}/app:1.0", registry.name());
    let (one, two, three) = tokio::join!(
        f.start_image("a", &reference),
        f.start_image("b", &reference),
        f.start_image("c", &reference),
    );
    let digests = [one, two, three].map(|machine| machine.unwrap().image_digest);
    assert!(
        digests
            .iter()
            .all(|digest| *digest == registry.manifest_digest)
    );
    assert_eq!(registry.pulls(), 1);
    assert!(
        f.service
            .inner()
            .unwrap()
            .pull_turns
            .lock()
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn a_refused_or_failed_pull_fails_the_start_and_leaves_nothing() {
    let registry = Registry::start(false, false).await;
    // Pulling off: the catalog is all there is.
    let off = host(None);
    let error = off.start_image("a", "app").await.unwrap_err();
    assert_eq!(error.code(), Code::NotFound);
    off.assert_untouched();
    // A registry the policy does not list is refused before any connection.
    let f = host(Some(&registry));
    let error = f
        .start_image("b", "registry.invalid/app:1")
        .await
        .unwrap_err();
    assert_eq!(error.code(), Code::PermissionDenied);
    assert_reason(
        &error,
        "registry_not_permitted",
        &[("registry", "registry.invalid")],
    );
    // A permitted registry that does not have the tag: its reason, not a catalog miss.
    let missing = format!("{}/app:absent", registry.name());
    let error = f.start_image("c", &missing).await.unwrap_err();
    assert_reason(
        &error,
        "image_not_found_in_registry",
        &[("registry", &registry.name()), ("image", &missing)],
    );
    f.assert_untouched();
    // No manifest was served: the unpermitted reference never connected.
    assert_eq!(registry.pulls(), 0);
}

#[tokio::test]
async fn a_digest_reference_is_pulled_by_digest_and_a_mismatch_is_refused() {
    let honest = Registry::start(false, false).await;
    let f = host(Some(&honest));
    let pinned = format!("{}/app@{}", honest.name(), honest.manifest_digest);
    let machine = f.start_image("a", &pinned).await.unwrap();
    assert_eq!(machine.image_digest, honest.manifest_digest);
    assert!(f.catalog().list().unwrap()[0].tags.is_empty());
    // A registry answering a digest with other content adds nothing.
    let liar = Registry::start(false, true).await;
    let f = host(Some(&liar));
    let wrong = format!("{}/app@sha256:{}", liar.name(), "ab".repeat(32));
    assert!(f.start_image("b", &wrong).await.is_err());
    f.assert_untouched();
    // With pulling off a missing digest is not found.
    let off = host(None);
    let error = off
        .start_image("c", &format!("app@{}", honest.manifest_digest))
        .await
        .unwrap_err();
    assert_eq!(error.code(), Code::NotFound);
}

#[test]
fn the_default_policy_is_docker_hub_anonymous() {
    let registries = Registries::new(&[RegistryPolicy::docker_hub()]).unwrap();
    assert_eq!(registries.names(), ["docker.io"]);
}
