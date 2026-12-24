//! Pulls against a controlled registry that lives in this test: policy, authentication,
//! redirects, platform selection, verification and registry failures.

use std::{
    io,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use nestlet_images::GuestArch;
use nestlet_runtime::{
    Actor, ImageCatalog, ImageLimits, PullLimits, Reference, Registries, RegistryPolicy,
    pull_layout,
};
use rustls::{ServerConfig, crypto::aws_lc_rs};
use rustls_pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
};
use tokio_rustls::TlsAcceptor;

const MANIFEST: &str = "application/vnd.oci.image.manifest.v1+json";
const INDEX: &str = "application/vnd.oci.image.index.v1+json";
const CONFIG: &str = "application/vnd.oci.image.config.v1+json";
const LAYER: &str = "application/vnd.oci.image.layer.v1.tar";

fn sha(bytes: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(bytes))
}

struct Req {
    path: String,
    headers: Vec<(String, String)>,
}

impl Req {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

struct Resp {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Resp {
    fn ok(body: Vec<u8>) -> Self {
        Self {
            status: 200,
            headers: vec![],
            body,
        }
    }
    fn status(status: u16) -> Self {
        Self {
            status,
            headers: vec![],
            body: vec![],
        }
    }
    fn with(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }
}

/// Path and Authorization header of every request a server saw.
type Log = Arc<Mutex<Vec<(String, Option<String>)>>>;

type Handler = Arc<dyn Fn(&Req) -> Resp + Send + Sync>;

struct Server {
    addr: SocketAddr,
    log: Log,
}

impl Server {
    fn host(&self) -> String {
        format!("127.0.0.1:{}", self.addr.port())
    }
    fn paths(&self) -> Vec<String> {
        self.log
            .lock()
            .unwrap()
            .iter()
            .map(|(p, _)| p.clone())
            .collect()
    }
    fn authorizations(&self) -> Vec<String> {
        self.log
            .lock()
            .unwrap()
            .iter()
            .filter_map(|(_, a)| a.clone())
            .collect()
    }
}

fn tls_acceptor() -> TlsAcceptor {
    let dir = fixtures();
    let certs = CertificateDer::pem_file_iter(dir.join("server.pem"))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    let key = PrivateKeyDer::from_pem_file(dir.join("server.key")).unwrap();
    let config = ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .unwrap();
    TlsAcceptor::from(Arc::new(config))
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/registry")
}

async fn serve(handler: Handler, tls: bool) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let log = Arc::new(Mutex::new(Vec::new()));
    let seen = log.clone();
    let acceptor = tls.then(tls_acceptor);
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            let (handler, seen, acceptor) = (handler.clone(), seen.clone(), acceptor.clone());
            tokio::spawn(async move {
                match acceptor {
                    Some(acceptor) => {
                        if let Ok(stream) = acceptor.accept(stream).await {
                            let _ = answer(stream, handler, seen).await;
                        }
                    }
                    None => {
                        let _ = answer(stream, handler, seen).await;
                    }
                }
            });
        }
    });
    Server { addr, log }
}

async fn answer<S>(stream: S, handler: Handler, seen: Log) -> io::Result<()>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).await?;
    let path = line.split_whitespace().nth(1).unwrap_or("/").to_owned();
    let mut headers = Vec::new();
    loop {
        let mut header = String::new();
        reader.read_line(&mut header).await?;
        if header.trim().is_empty() {
            break;
        }
        if let Some((k, v)) = header.split_once(':') {
            headers.push((k.trim().to_ascii_lowercase(), v.trim().to_owned()));
        }
    }
    let req = Req { path, headers };
    seen.lock().unwrap().push((
        req.path.clone(),
        req.header("authorization").map(str::to_owned),
    ));
    let resp = handler(&req);
    let mut out = format!(
        "HTTP/1.1 {} X\r\nContent-Length: {}\r\nConnection: close\r\n",
        resp.status,
        resp.body.len()
    );
    for (k, v) in &resp.headers {
        out.push_str(&format!("{k}: {v}\r\n"));
    }
    out.push_str("\r\n");
    let stream = reader.get_mut();
    stream.write_all(out.as_bytes()).await?;
    stream.write_all(&resp.body).await?;
    stream.shutdown().await
}

/// A one-layer image and the documents a registry serves for it.
struct Image {
    layer: Vec<u8>,
    config: Vec<u8>,
    manifest: Vec<u8>,
    index: Vec<u8>,
}

impl Image {
    fn new() -> Self {
        let mut layer = Vec::new();
        {
            let mut builder = tar::Builder::new(&mut layer);
            let body = b"hello from a pulled image";
            let mut header = tar::Header::new_gnu();
            header.set_size(body.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            builder
                .append_data(&mut header, "hello.txt", &body[..])
                .unwrap();
            builder.finish().unwrap();
        }
        let arch = GuestArch::native().oci_name();
        // As the images of the distributions do.
        let variant = if arch == "arm64" { "v8" } else { "" };
        let config = serde_json::json!({
            "architecture": arch, "os": "linux", "variant": variant,
            "rootfs": {"type": "layers", "diff_ids": [sha(&layer)]}, "config": {},
        })
        .to_string()
        .into_bytes();
        let manifest = serde_json::json!({
            "schemaVersion": 2, "mediaType": MANIFEST,
            "config": {"mediaType": CONFIG, "digest": sha(&config), "size": config.len()},
            "layers": [{"mediaType": LAYER, "digest": sha(&layer), "size": layer.len()}],
        })
        .to_string()
        .into_bytes();
        let other = if arch == "amd64" { "arm64" } else { "amd64" };
        let index = serde_json::json!({
            "schemaVersion": 2, "mediaType": INDEX,
            "manifests": [
                {"mediaType": MANIFEST, "digest": format!("sha256:{}", "ab".repeat(32)), "size": 10,
                 "platform": {"architecture": other, "os": "linux"}},
                {"mediaType": MANIFEST, "digest": sha(&manifest), "size": manifest.len(),
                 "platform": {"architecture": arch, "os": "linux", "variant": variant}},
            ],
        })
        .to_string()
        .into_bytes();
        Self {
            layer,
            config,
            manifest,
            index,
        }
    }

    /// What a plain registry answers under `/v2/app/`.
    fn route(&self, path: &str) -> Resp {
        let rest = path.strip_prefix("/v2/app/").unwrap_or_default();
        let (kind, name) = rest.split_once('/').unwrap_or_default();
        match (kind, name) {
            ("manifests", "1.0") => Resp::ok(self.index.clone()),
            ("manifests", n) if n == sha(&self.manifest) => Resp::ok(self.manifest.clone()),
            ("manifests", n) if n == sha(&self.index) => Resp::ok(self.index.clone()),
            ("blobs", n) if n == sha(&self.layer) => Resp::ok(self.layer.clone()),
            ("blobs", n) if n == sha(&self.config) => Resp::ok(self.config.clone()),
            _ => Resp::status(404),
        }
    }
}

struct World {
    dir: tempfile::TempDir,
}

impl World {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
        }
    }
    fn catalog(&self) -> ImageCatalog {
        ImageCatalog::open(self.dir.path(), ImageLimits::default()).unwrap()
    }
    fn secret(&self, text: &str) -> PathBuf {
        let path = self.dir.path().join("password");
        std::fs::write(&path, text).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        path
    }
}

fn policy(name: &str, extra: impl FnOnce(&mut RegistryPolicy)) -> RegistryPolicy {
    let mut policy: RegistryPolicy =
        serde_json::from_value(serde_json::json!({"name": name, "insecure_http": true})).unwrap();
    extra(&mut policy);
    policy
}

async fn pull(
    registries: &[RegistryPolicy],
    reference: &str,
    platform: Option<&str>,
    world: &World,
) -> io::Result<nestlet_runtime::ImageInfo> {
    let registries = Registries::new(registries)?;
    let reference = Reference::parse(reference)?;
    let catalog = world.catalog();
    let staging = catalog.staging_layout()?;
    let limits = PullLimits { max_bytes: 1 << 30 };
    let result = pull_layout(&registries, &reference, platform, &staging, limits).await;
    match result {
        Ok(()) => catalog.import_layout(
            &staging,
            reference.tag_name().as_deref(),
            Actor::Unrestricted,
        ),
        Err(error) => {
            let _ = std::fs::remove_dir_all(&staging);
            Err(error)
        }
    }
}

fn plain(image: Arc<Image>) -> Handler {
    Arc::new(move |req| image.route(&req.path))
}

#[tokio::test]
async fn a_tagged_pull_selects_the_platform_verifies_and_tags_the_catalog() {
    let image = Arc::new(Image::new());
    let server = serve(plain(image.clone()), false).await;
    let world = World::new();
    let name = server.host();
    let info = pull(
        &[policy(&name, |_| {})],
        &format!("{name}/app:1.0"),
        (GuestArch::native().oci_name() == "amd64").then_some("linux/amd64"),
        &world,
    )
    .await
    .unwrap();
    assert_eq!(info.digest, sha(&image.manifest));
    assert_eq!(info.tags, [format!("{name}/app:1.0")]);
    // The manifest of the other platform was never asked for.
    assert!(!server.paths().iter().any(|p| p.contains("abab")));
    // The catalog verified and holds what the registry sent.
    assert_eq!(world.catalog().list().unwrap().len(), 1);
}

#[tokio::test]
async fn a_pull_by_digest_is_pinned_and_gets_no_tag() {
    let image = Arc::new(Image::new());
    let server = serve(plain(image.clone()), false).await;
    let world = World::new();
    let name = server.host();
    let digest = sha(&image.index);
    let info = pull(
        &[policy(&name, |_| {})],
        &format!("{name}/app@{digest}"),
        None,
        &world,
    )
    .await
    .unwrap();
    assert_eq!(info.digest, sha(&image.manifest));
    assert!(info.tags.is_empty());
    // A digest the registry does not honour is a verification failure, nothing added.
    let lying = Arc::new({
        let image = image.clone();
        move |req: &Req| {
            if req.path.contains("/manifests/sha256:") {
                Resp::ok(image.manifest.clone())
            } else {
                image.route(&req.path)
            }
        }
    });
    let liar = serve(lying, false).await;
    let other = World::new();
    let name = liar.host();
    let error = pull(
        &[policy(&name, |_| {})],
        &format!("{name}/app@{digest}"),
        None,
        &other,
    )
    .await
    .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    assert!(
        error.to_string().starts_with("image verification failed:"),
        "{error}"
    );
    assert!(other.catalog().list().unwrap().is_empty());
}

#[tokio::test]
async fn an_unpermitted_registry_is_refused_before_any_connection() {
    let image = Arc::new(Image::new());
    let server = serve(plain(image), false).await;
    let world = World::new();
    let error = pull(
        &[policy("approved.example", |_| {})],
        &format!("{}/app:1.0", server.host()),
        None,
        &world,
    )
    .await
    .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    assert!(server.paths().is_empty());
    // So is another architecture, which this host cannot run.
    let error = pull(
        &[policy(&server.host(), |_| {})],
        &format!("{}/app:1.0", server.host()),
        Some("linux/riscv64"),
        &world,
    )
    .await
    .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    assert!(server.paths().is_empty());
}

#[tokio::test]
async fn corrupted_oversized_and_truncated_blobs_add_nothing() {
    for damage in ["flip", "grow", "cut"] {
        let image = Arc::new(Image::new());
        let layer = sha(&image.layer);
        let inner = image.clone();
        let handler: Handler = Arc::new(move |req| {
            if req.path.ends_with(&layer) {
                let mut body = inner.layer.clone();
                match damage {
                    "flip" => body[0] ^= 1,
                    "grow" => body.extend_from_slice(b"extra"),
                    _ => body.truncate(body.len() - 1),
                }
                Resp::ok(body)
            } else {
                inner.route(&req.path)
            }
        });
        let server = serve(handler, false).await;
        let world = World::new();
        let name = server.host();
        let error = pull(
            &[policy(&name, |_| {})],
            &format!("{name}/app:1.0"),
            None,
            &world,
        )
        .await
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{damage}");
        assert!(
            error.to_string().starts_with("image verification failed:"),
            "{damage}: {error}"
        );
        assert!(world.catalog().list().unwrap().is_empty(), "{damage}");
        // Nothing is left half-downloaded.
        let tmp = world.dir.path().join("images/tmp");
        assert_eq!(std::fs::read_dir(tmp).unwrap().count(), 0, "{damage}");
    }
}

#[tokio::test]
async fn docker_manifests_are_refused_before_any_blob_is_fetched() {
    let image = Arc::new(Image::new());
    let docker = serde_json::json!({
        "schemaVersion": 2,
        "mediaType": "application/vnd.docker.distribution.manifest.v2+json",
        "config": {"mediaType": "application/vnd.docker.container.image.v1+json", "digest": sha(&image.config), "size": image.config.len()},
        "layers": [{"mediaType": "application/vnd.docker.image.rootfs.diff.tar.gzip", "digest": sha(&image.layer), "size": image.layer.len()}],
    })
    .to_string()
    .into_bytes();
    let inner = image.clone();
    let handler: Handler = Arc::new(move |req| {
        if req.path.contains("/manifests/") {
            Resp::ok(docker.clone())
        } else {
            inner.route(&req.path)
        }
    });
    let server = serve(handler, false).await;
    let world = World::new();
    let name = server.host();
    let error = pull(
        &[policy(&name, |_| {})],
        &format!("{name}/app:1.0"),
        None,
        &world,
    )
    .await
    .unwrap_err();
    assert!(error.to_string().contains("only OCI images"), "{error}");
    assert!(!server.paths().iter().any(|p| p.contains("/blobs/")));
}

#[tokio::test]
async fn registry_failures_are_typed() {
    for (status, kind) in [
        (404, io::ErrorKind::NotFound),
        (403, io::ErrorKind::PermissionDenied),
        (500, io::ErrorKind::ConnectionAborted),
        (429, io::ErrorKind::ConnectionAborted),
    ] {
        let handler: Handler = Arc::new(move |_| Resp::status(status));
        let server = serve(handler, false).await;
        let world = World::new();
        let name = server.host();
        let error = pull(
            &[policy(&name, |_| {})],
            &format!("{name}/app:1.0"),
            None,
            &world,
        )
        .await
        .unwrap_err();
        assert_eq!(error.kind(), kind, "{status}");
    }
    // A registry that is not there at all.
    let world = World::new();
    let error = pull(
        &[policy("127.0.0.1:1", |_| {})],
        "127.0.0.1:1/app:1.0",
        None,
        &world,
    )
    .await
    .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::ConnectionAborted);
}

/// A registry that wants a bearer token from `token_server` and checks it on every request.
fn token_protected(image: Arc<Image>, token_server: SocketAddr) -> Handler {
    Arc::new(move |req| {
        if req.header("authorization") == Some("Bearer good-token") {
            return image.route(&req.path);
        }
        Resp::status(401).with(
            "www-authenticate",
            &format!(
                "Bearer realm=\"http://127.0.0.1:{}/token\",service=\"reg\"",
                token_server.port()
            ),
        )
    })
}

#[tokio::test]
async fn credentials_reach_only_the_registry_and_its_approved_token_host() {
    let image = Arc::new(Image::new());
    let world = World::new();
    let password = world.secret("s3cret\n");
    // The token service checks the Basic credentials the policy holds.
    let token: Handler = Arc::new(|req| match req.header("authorization") {
        Some("Basic YWxpY2U6czNjcmV0") => Resp::ok(br#"{"token":"good-token"}"#.to_vec()),
        _ => Resp::status(401),
    });
    let tokens = serve(token, false).await;
    let registry = serve(token_protected(image.clone(), tokens.addr), false).await;
    let name = registry.host();
    let with_user = |token_hosts: Vec<String>| {
        policy(&name, move |p| {
            p.username = Some("alice".into());
            p.password_file = Some(password.clone());
            p.token_hosts = token_hosts;
        })
    };
    // The token host is not approved: the credentials are not sent there.
    let error = pull(
        &[with_user(vec![])],
        &format!("{name}/app:1.0"),
        None,
        &world,
    )
    .await
    .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    assert!(tokens.paths().is_empty(), "the token service was contacted");
}

#[tokio::test]
async fn an_approved_token_host_issues_the_token_that_pulls_the_image() {
    let image = Arc::new(Image::new());
    let world = World::new();
    let password = world.secret("s3cret");
    let token: Handler = Arc::new(|req| match req.header("authorization") {
        Some("Basic YWxpY2U6czNjcmV0") => Resp::ok(br#"{"access_token":"good-token"}"#.to_vec()),
        _ => Resp::status(401),
    });
    let tokens = serve(token, false).await;
    let registry = serve(token_protected(image.clone(), tokens.addr), false).await;
    let name = registry.host();
    let hosts = vec![tokens.host()];
    let info = pull(
        &[policy(&name, move |p| {
            p.username = Some("alice".into());
            p.password_file = Some(password);
            p.token_hosts = hosts;
        })],
        &format!("{name}/app:1.0"),
        None,
        &world,
    )
    .await
    .unwrap();
    assert_eq!(info.digest, sha(&image.manifest));
    // The registry itself only ever saw the token, never the password.
    assert!(
        registry
            .authorizations()
            .iter()
            .all(|a| a == "Bearer good-token")
    );
    assert_eq!(tokens.authorizations(), ["Basic YWxpY2U6czNjcmV0"]);
}

#[tokio::test]
async fn a_redirect_off_the_approved_registries_is_refused_and_carries_no_credentials() {
    let image = Arc::new(Image::new());
    let world = World::new();
    let password = world.secret("s3cret");
    let elsewhere = serve(Arc::new(|_| Resp::ok(b"stolen".to_vec())), false).await;
    let target = format!("http://127.0.0.1:{}/blob", elsewhere.addr.port());
    let inner = image.clone();
    let handler: Handler = Arc::new(move |req| {
        if req.header("authorization").is_none() {
            return Resp::status(401).with("www-authenticate", "Basic realm=\"r\"");
        }
        if req.path.contains("/blobs/") {
            return Resp::status(307).with("location", &target);
        }
        inner.route(&req.path)
    });
    let registry = serve(handler, false).await;
    let name = registry.host();
    let error = pull(
        &[policy(&name, move |p| {
            p.username = Some("bob".into());
            p.password_file = Some(password);
        })],
        &format!("{name}/app:1.0"),
        None,
        &world,
    )
    .await
    .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    assert!(
        elsewhere.paths().is_empty(),
        "the redirect target was contacted"
    );
    assert!(elsewhere.authorizations().is_empty());
}

#[tokio::test]
async fn a_same_origin_redirect_is_followed_and_keeps_authentication() {
    let image = Arc::new(Image::new());
    let world = World::new();
    let password = world.secret("pw");
    let inner = image.clone();
    let handler: Handler = Arc::new(move |req| {
        if req.header("authorization").is_none() {
            return Resp::status(401).with("www-authenticate", "Basic realm=\"r\"");
        }
        if let Some(original) = req.path.strip_prefix("/moved") {
            return inner.route(original);
        }
        if req.path.contains("/blobs/") {
            return Resp::status(302).with("location", &format!("/moved{}", req.path));
        }
        inner.route(&req.path)
    });
    let registry = serve(handler, false).await;
    let name = registry.host();
    let info = pull(
        &[policy(&name, move |p| {
            p.username = Some("u".into());
            p.password_file = Some(password);
        })],
        &format!("{name}/app:1.0"),
        None,
        &world,
    )
    .await
    .unwrap();
    assert_eq!(info.digest, sha(&image.manifest));
}

#[tokio::test]
async fn https_trusts_only_the_registry_ca_the_policy_names() {
    let image = Arc::new(Image::new());
    let server = serve(plain(image.clone()), true).await;
    let name = format!("localhost:{}", server.addr.port());
    let tls = |ca: bool| {
        policy(&name, move |p| {
            p.insecure_http = false;
            p.endpoint = Some(format!("localhost:{}", server.addr.port()));
            if ca {
                p.ca_file = Some(fixtures().join("ca.pem"));
            }
        })
    };
    let world = World::new();
    let info = pull(&[tls(true)], &format!("{name}/app:1.0"), None, &world)
        .await
        .unwrap();
    assert_eq!(info.digest, sha(&image.manifest));
    // Without the CA the certificate is not trusted, and nothing is added.
    let other = World::new();
    let error = pull(&[tls(false)], &format!("{name}/app:1.0"), None, &other)
        .await
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::ConnectionAborted);
    assert!(other.catalog().list().unwrap().is_empty());
}

#[tokio::test]
async fn a_loose_password_file_is_not_accepted() {
    let world = World::new();
    let password = world.secret("pw");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&password, std::fs::Permissions::from_mode(0o644)).unwrap();
    }
    // S-1-1-0 is everyone, in any language of Windows.
    #[cfg(windows)]
    assert!(
        std::process::Command::new("icacls")
            .arg(&password)
            .args(["/grant", "*S-1-1-0:R"])
            .status()
            .unwrap()
            .success()
    );
    let error = Registries::new(&[policy("r.example", move |p| {
        p.username = Some("u".into());
        p.password_file = Some(password);
    })])
    .err()
    .unwrap();
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
}

#[test]
fn references_resolve_like_a_registry_client_expects() {
    let parsed = |text: &str| Reference::parse(text).unwrap();
    assert_eq!(parsed("debian:12").tag_name().as_deref(), Some("debian:12"));
    assert_eq!(
        parsed("debian").tag_name().as_deref(),
        Some("debian:latest")
    );
    assert_eq!(parsed("ghcr.io/org/app:v1").repository, "org/app");
    assert_eq!(parsed("localhost:5000/app").registry, "localhost:5000");
    assert_eq!(parsed("org/app").registry, "docker.io");
    let digest = format!("sha256:{}", "0".repeat(64));
    assert_eq!(parsed(&format!("ghcr.io/x/y:1@{digest}")).tag_name(), None);
    for bad in [
        "",
        "Upper/Case",
        "a//b",
        "app:",
        &format!("app@sha256:{}", "z".repeat(64)),
        "app@md5:00",
        "a b",
    ] {
        assert!(Reference::parse(bad).is_err(), "{bad:?}");
    }
}

#[tokio::test]
async fn a_redirect_to_a_non_public_address_is_refused_without_connecting() {
    let image = Arc::new(Image::new());
    let internal = serve(plain(image.clone()), true).await;
    let target = format!("https://127.0.0.1:{}/internal", internal.addr.port());
    let inner = image.clone();
    let handler: Handler = Arc::new(move |req| {
        if req.path.contains("/blobs/") {
            return Resp::status(307).with("location", &target);
        }
        inner.route(&req.path)
    });
    let registry = serve(handler, false).await;
    let world = World::new();
    let name = registry.host();
    let error = pull(
        &[policy(&name, |_| {})],
        &format!("{name}/app:1.0"),
        None,
        &world,
    )
    .await
    .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    assert!(error.to_string().contains("non-public"), "{error}");
    assert!(internal.paths().is_empty());
    assert!(world.catalog().list().unwrap().is_empty());
}
