use crate::host_grpc::reason::{self, ErrorReason};
use std::{
    fs::{self, File},
    io::{self, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::Path,
    time::Duration,
};

use hyper::Uri;
use nestlet_images::GuestArch;
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::{
    Reference,
    http::{get, next_chunk, read_limited, unavailable},
    policy::{Registries, Registry},
    reference::Target,
};

const INDEX: &str = "application/vnd.oci.image.index.v1+json";
const MANIFEST: &str = "application/vnd.oci.image.manifest.v1+json";
const CONFIG: &str = "application/vnd.oci.image.config.v1+json";
const LAYERS: [&str; 3] = [
    "application/vnd.oci.image.layer.v1.tar",
    "application/vnd.oci.image.layer.v1.tar+gzip",
    "application/vnd.oci.image.layer.v1.tar+zstd",
];
const MANIFEST_BYTES: usize = 4 << 20;
const TOKEN_BYTES: usize = 64 << 10;
const MAX_LAYERS: usize = 256;
const DEADLINE: Duration = Duration::from_secs(30 * 60);

#[derive(Clone, Copy, Debug)]
pub struct PullLimits {
    /// Most bytes of config and layers one pull may download.
    pub max_bytes: u64,
}

fn failed(text: impl AsRef<str>) -> io::Error {
    reason::io_error(
        io::ErrorKind::InvalidInput,
        ErrorReason::ImageVerificationFailed,
        format!("image verification failed: {}", text.as_ref()),
        &[],
    )
}

fn denied(text: &str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, text.to_owned())
}

fn sha256_text(bytes: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(bytes))
}

fn digest_hex(digest: &str) -> io::Result<&str> {
    digest
        .strip_prefix("sha256:")
        .filter(|hex| {
            hex.len() == 64 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        })
        .ok_or_else(|| failed("a descriptor has a malformed digest"))
}

fn percent(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// The `key="value"` pairs of a `WWW-Authenticate` challenge.
fn challenge(value: &str) -> (String, Vec<(String, String)>) {
    let (scheme, rest) = value.trim().split_once(' ').unwrap_or((value.trim(), ""));
    let mut pairs = Vec::new();
    let mut rest = rest.trim();
    while let Some((key, after)) = rest.split_once('=') {
        let after = after.trim_start();
        let (text, remaining) = match after.strip_prefix('"') {
            Some(quoted) => quoted.split_once('"').unwrap_or((quoted, "")),
            None => after.split_once(',').unwrap_or((after, "")),
        };
        pairs.push((
            key.trim()
                .trim_start_matches(',')
                .trim()
                .to_ascii_lowercase(),
            text.to_owned(),
        ));
        rest = remaining.trim_start_matches(',').trim();
    }
    (scheme.to_ascii_lowercase(), pairs)
}

/// Registries answer the same for a private image and for one that does not exist.
const REFUSED: &str = "the image does not exist or this host has no access to it";

struct Session<'a> {
    registries: &'a Registries,
    registry: &'a Registry,
    repository: &'a str,
    authorization: Option<String>,
}

impl Session<'_> {
    fn uri(&self, path: &str) -> io::Result<Uri> {
        let scheme = if self.registry.https { "https" } else { "http" };
        format!(
            "{scheme}://{}/v2/{}/{path}",
            self.registry.endpoint, self.repository
        )
        .parse()
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid registry URL"))
    }

    /// A successful response; the registry's refusals become typed errors.
    async fn get(
        &mut self,
        path: &str,
        accept: Option<&str>,
    ) -> io::Result<hyper::Response<hyper::body::Incoming>> {
        let uri = self.uri(path)?;
        for attempt in 0..2 {
            let response = get(
                self.registries,
                self.registry,
                uri.clone(),
                accept,
                self.authorization.as_deref(),
            )
            .await?;
            let status = response.status().as_u16();
            if status == 401 && attempt == 0 {
                let header = response
                    .headers()
                    .get(hyper::header::WWW_AUTHENTICATE)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or_default()
                    .to_owned();
                self.authorization = Some(self.authenticate(&header).await?);
                continue;
            }
            return match status {
                200..=299 => Ok(response),
                401 | 403 => Err(denied(REFUSED)),
                404 => Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    "the registry has no such image",
                )),
                _ => Err(unavailable(format!("the registry answered {status}"))),
            };
        }
        Err(denied(REFUSED))
    }

    /// An `Authorization` value for the registry's challenge. Credentials are sent only to the
    /// registry or to a token host the policy names.
    async fn authenticate(&self, header: &str) -> io::Result<String> {
        let credentials = self.registry.credentials()?;
        let basic = credentials.as_ref().map(|(user, password)| {
            format!("Basic {}", base64(format!("{user}:{password}").as_bytes()))
        });
        let (scheme, pairs) = challenge(header);
        let field = |name: &str| {
            pairs
                .iter()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.clone())
        };
        match scheme.as_str() {
            "basic" => {
                basic.ok_or_else(|| denied("the registry needs credentials this host lacks"))
            }
            "bearer" => {
                let realm = field("realm")
                    .ok_or_else(|| unavailable("a token challenge without a realm"))?;
                let mut url = realm.clone();
                url.push(if realm.contains('?') { '&' } else { '?' });
                if let Some(service) = field("service") {
                    url.push_str(&format!("service={}&", percent(&service)));
                }
                url.push_str(&format!(
                    "scope={}",
                    percent(&format!("repository:{}:pull", self.repository))
                ));
                let uri: Uri = url
                    .parse()
                    .map_err(|_| unavailable("a malformed token realm"))?;
                let approved = super::http::origin(&uri).is_some_and(|o| self.registry.names(&o));
                if !approved {
                    return Err(denied("the registry's token service is not approved"));
                }
                let mut response = get(
                    self.registries,
                    self.registry,
                    uri,
                    Some("application/json"),
                    basic.as_deref(),
                )
                .await?;
                if !response.status().is_success() {
                    return Err(denied(if basic.is_some() {
                        "the token service refused this host's credentials"
                    } else {
                        REFUSED
                    }));
                }
                let body = read_limited(response.body_mut(), TOKEN_BYTES).await?;
                let json: Value =
                    serde_json::from_slice(&body).map_err(|_| unavailable("a malformed token"))?;
                let token = json["token"]
                    .as_str()
                    .or_else(|| json["access_token"].as_str())
                    .filter(|t| !t.is_empty() && t.bytes().all(|b| b.is_ascii_graphic()))
                    .ok_or_else(|| unavailable("the token service sent no token"))?;
                Ok(format!("Bearer {token}"))
            }
            _ => Err(unavailable("an unsupported authentication scheme")),
        }
    }

    /// A manifest document, verified against `expected` when it is known.
    async fn manifest(
        &mut self,
        target: &str,
        expected: Option<&str>,
    ) -> io::Result<(Vec<u8>, String)> {
        let mut response = self
            .get(
                &format!("manifests/{target}"),
                Some(&format!("{INDEX}, {MANIFEST}")),
            )
            .await?;
        let bytes = read_limited(response.body_mut(), MANIFEST_BYTES).await?;
        let digest = sha256_text(&bytes);
        if expected.is_some_and(|expected| expected != digest) {
            return Err(failed("a manifest does not match its digest"));
        }
        Ok((bytes, digest))
    }

    /// Download a blob into `blobs/sha256/`, checking its exact size and digest.
    async fn blob(&mut self, descriptor: &Value, blobs: &Path, budget: &mut u64) -> io::Result<()> {
        let digest = descriptor["digest"].as_str().unwrap_or_default();
        let hex = digest_hex(digest)?;
        let size = descriptor["size"]
            .as_u64()
            .ok_or_else(|| failed("a descriptor has no size"))?;
        *budget = budget.checked_sub(size).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::StorageFull,
                "the image is larger than the host accepts",
            )
        })?;
        let part = blobs.join(format!("{hex}.part"));
        let mut file = File::options()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&part)?;
        let mut response = self.get(&format!("blobs/{digest}"), None).await?;
        let (mut hasher, mut seen) = (Sha256::new(), 0u64);
        while let Some(chunk) = next_chunk(response.body_mut()).await? {
            seen += chunk.len() as u64;
            if seen > size {
                return Err(failed("a blob is larger than its descriptor says"));
            }
            hasher.update(&chunk);
            // shortcut: blocking writes of network-sized chunks on the runtime thread; move to
            // spawn_blocking if pulls ever run next to latency-sensitive work.
            file.write_all(&chunk)?;
        }
        if seen != size || format!("sha256:{:x}", hasher.finalize()) != digest {
            return Err(failed("a blob does not match its digest"));
        }
        file.sync_all()?;
        fs::rename(&part, blobs.join(hex))
    }
}

fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().fold(0u32, |n, b| n << 8 | u32::from(*b)) << (8 * (3 - chunk.len()));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(TABLE[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn select_platform(requested: Option<&str>) -> io::Result<&'static str> {
    let arch = GuestArch::native().oci_name();
    if let Some(requested) = requested {
        let mut parts = requested.split('/');
        let ok =
            parts.next() == Some("linux") && parts.next() == Some(arch) && parts.next().is_none();
        if !ok {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("this host runs only linux/{arch} guests"),
            ));
        }
    }
    Ok(arch)
}

fn media_check(manifest: &Value) -> io::Result<()> {
    let unsupported = |kind: &str, found: &str| {
        failed(format!(
            "unsupported {kind} media type {found:?}; only OCI images can be pulled"
        ))
    };
    if let Some(found) = manifest["mediaType"].as_str().filter(|m| *m != MANIFEST) {
        return Err(unsupported("manifest", found));
    }
    let config = manifest["config"]["mediaType"].as_str().unwrap_or_default();
    if config != CONFIG {
        return Err(unsupported("config", config));
    }
    for layer in manifest["layers"].as_array().into_iter().flatten() {
        let found = layer["mediaType"].as_str().unwrap_or_default();
        if !LAYERS.contains(&found) {
            return Err(unsupported("layer", found));
        }
    }
    Ok(())
}

/// Download `reference` into `staging` as an OCI layout holding the manifest chosen for this
/// host's platform. Nothing is trusted until the catalog verifies the layout.
pub async fn pull_layout(
    registries: &Registries,
    reference: &Reference,
    platform: Option<&str>,
    staging: &Path,
    limits: PullLimits,
) -> io::Result<()> {
    let arch = select_platform(platform)?;
    let registry = registries.find(&reference.registry).ok_or_else(|| {
        reason::io_error(
            io::ErrorKind::PermissionDenied,
            ErrorReason::RegistryNotPermitted,
            "this host does not permit pulling from that registry",
            &[("registry", &reference.registry)],
        )
    })?;
    tokio::time::timeout(DEADLINE, async {
        let mut session = Session {
            registries,
            registry,
            repository: &reference.repository,
            authorization: None,
        };
        let expected = match &reference.target {
            Target::Digest(digest) => Some(digest.as_str()),
            Target::Tag(_) => None,
        };
        let (mut bytes, mut digest) = session.manifest(reference.target_text(), expected).await?;
        let mut document: Value =
            serde_json::from_slice(&bytes).map_err(|_| failed("a manifest is not JSON"))?;
        if document["manifests"].is_array() {
            let entry = document["manifests"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|m| {
                    m["platform"]["os"] == "linux"
                        && m["platform"]["architecture"] == arch
                        && m["platform"]["variant"].as_str().is_none_or(str::is_empty)
                })
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidInput,
                        format!("the image has no linux/{arch} manifest"),
                    )
                })?
                .clone();
            let chosen = entry["digest"].as_str().unwrap_or_default();
            digest_hex(chosen)?;
            if entry["mediaType"] != MANIFEST {
                return Err(failed("the platform manifest is not an OCI manifest"));
            }
            (bytes, digest) = session.manifest(chosen, Some(chosen)).await?;
            if entry["size"].as_u64() != Some(bytes.len() as u64) {
                return Err(failed("a manifest does not match its descriptor size"));
            }
            document =
                serde_json::from_slice(&bytes).map_err(|_| failed("a manifest is not JSON"))?;
            if document["manifests"].is_array() {
                return Err(failed("nested indexes are not supported"));
            }
        }
        media_check(&document)?;
        let layers = document["layers"].as_array().cloned().unwrap_or_default();
        if layers.is_empty() || layers.len() > MAX_LAYERS {
            return Err(failed("an image needs between 1 and 256 layers"));
        }
        let mut directory = fs::DirBuilder::new();
        directory.recursive(true).mode(0o700);
        let blobs = staging.join("blobs/sha256");
        directory.create(&blobs)?;
        let mut budget = limits.max_bytes;
        for descriptor in std::iter::once(&document["config"]).chain(&layers) {
            session.blob(descriptor, &blobs, &mut budget).await?;
        }
        fs::write(blobs.join(digest_hex(&digest)?), &bytes)?;
        fs::write(
            staging.join("oci-layout"),
            br#"{"imageLayoutVersion":"1.0.0"}"#,
        )?;
        let index = serde_json::json!({
            "schemaVersion": 2,
            "mediaType": INDEX,
            "manifests": [{
                "mediaType": MANIFEST,
                "digest": digest,
                "size": bytes.len(),
                "platform": {"architecture": arch, "os": "linux"},
            }],
        });
        fs::write(staging.join("index.json"), index.to_string())
    })
    .await
    .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "the pull took too long"))?
}
