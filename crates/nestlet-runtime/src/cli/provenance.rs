//! Fetch and authenticate the exact release archive before handing it to the installer.

use std::{
    error::Error,
    fs::File,
    io::{self, Seek, SeekFrom, Write},
};

use hyper::Uri;
use rustix::fs::{MemfdFlags, SealFlags, fcntl_add_seals, memfd_create};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use sigstore_trust_root::{SIGSTORE_PRODUCTION_TRUSTED_ROOT, TrustedRoot};
use sigstore_types::{Bundle, SignatureContent};
use sigstore_verify::{IdentityMatcher, VerificationPolicy, Verifier};

use crate::registry;

const API: &str = "https://api.github.com/repos/Luqueee/nestlet";
const ISSUER: &str = "https://token.actions.githubusercontent.com";
const WORKFLOW: &str = "https://github.com/Luqueee/nestlet/.github/workflows/guest-assets.yml";
const ARCHIVE_LIMIT: usize = 256 * 1024 * 1024;
const DOCUMENT_LIMIT: usize = 4 * 1024 * 1024;

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

async fn document(url: &str) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    registry::download(url, |chunk| {
        if chunk.len() > DOCUMENT_LIMIT - bytes.len() {
            return Err(invalid("GitHub response exceeds the 4 MiB limit"));
        }
        bytes.extend_from_slice(chunk);
        Ok(())
    })
    .await
    .map_err(|e| {
        let mut message = format!("could not download GitHub metadata: {e}");
        if message.contains("HTTP status 403") || message.contains("HTTP status 429") {
            message.push_str(
                "; GitHub allows 60 anonymous requests per hour from one address, so try again later",
            );
        }
        io::Error::new(e.kind(), message)
    })?;
    Ok(bytes)
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    assets: Vec<ReleaseAsset>,
}

impl Release {
    /// Whether it is published and its archive of `version` has finished uploading.
    fn offers(&self, version: &str) -> bool {
        let name = archive_name(version);
        self.tag_name == format!("v{version}")
            && !self.draft
            && self
                .assets
                .iter()
                .filter(|asset| asset.name == name && asset.state == "uploaded")
                .count()
                == 1
    }
}

fn archive_name(version: &str) -> String {
    format!("nestlet-{version}-x86_64-linux-musl.tar.gz")
}

/// A directory with `releases.json` and unsigned archives that stands in for GitHub in tests of a
/// debug build; release builds ignore the variable.
fn test_releases() -> Option<std::path::PathBuf> {
    #[cfg(debug_assertions)]
    return std::env::var_os("NESTLET_TEST_RELEASES").map(Into::into);
    #[cfg(not(debug_assertions))]
    None
}

/// The versions of the published host releases that can be installed.
pub(super) async fn releases() -> io::Result<Vec<String>> {
    // A release with its files is about 25 KB here, so a page stays below `DOCUMENT_LIMIT`.
    const PAGE: usize = 50;
    let mut versions = Vec::new();
    for page in 1.. {
        let bytes = match test_releases() {
            Some(dir) => std::fs::read(dir.join("releases.json"))?,
            None => document(&format!("{API}/releases?per_page={PAGE}&page={page}")).await?,
        };
        let found: Vec<Release> = serde_json::from_slice(&bytes)
            .map_err(|e| invalid(format!("invalid release list: {e}")))?;
        versions.extend(found.iter().filter_map(|release| {
            let version = release.tag_name.strip_prefix('v')?;
            release.offers(version).then(|| version.to_owned())
        }));
        if found.len() < PAGE {
            break;
        }
    }
    Ok(versions)
}

#[derive(Deserialize)]
struct ReleaseAsset {
    name: String,
    state: String,
}

#[derive(Deserialize)]
struct Attestations {
    attestations: Vec<Attestation>,
}

#[derive(Deserialize)]
struct Attestation {
    bundle: Option<serde_json::Value>,
    bundle_url: Option<String>,
}

fn policy(version: &str) -> VerificationPolicy {
    VerificationPolicy::new(
        IdentityMatcher::Uri(format!("{WORKFLOW}@refs/tags/v{version}")),
        ISSUER,
    )
}

// Only GitHub's attestation storage is accepted as an initial external URL. The downloader
// independently requires public HTTPS destinations on every redirect.
fn bundle_url(url: &str) -> io::Result<&str> {
    let uri: Uri = url
        .parse()
        .map_err(|_| invalid("invalid attestation bundle URL"))?;
    if uri.scheme_str() != Some("https")
        || uri.authority().map(|a| a.as_str()) != Some("tmaproduction.blob.core.windows.net")
    {
        return Err(invalid(
            "attestation bundle URL is not GitHub's HTTPS storage",
        ));
    }
    Ok(url)
}

fn check_statement(bundle: &Bundle, name: &str, digest: &str, version: &str) -> io::Result<()> {
    let SignatureContent::DsseEnvelope(envelope) = &bundle.content else {
        return Err(invalid("attestation is not a DSSE envelope"));
    };
    if envelope.payload_type != "application/vnd.in-toto+json" {
        return Err(invalid("attestation has an unexpected DSSE payload type"));
    }
    check_payload(envelope.payload.as_bytes(), name, digest, version)
}

fn check_payload(payload: &[u8], name: &str, digest: &str, version: &str) -> io::Result<()> {
    let statement: serde_json::Value = serde_json::from_slice(payload)
        .map_err(|e| invalid(format!("invalid attestation statement: {e}")))?;
    if statement.get("_type").and_then(|v| v.as_str()) != Some("https://in-toto.io/Statement/v1")
        || statement.get("predicateType").and_then(|v| v.as_str())
            != Some("https://slsa.dev/provenance/v1")
        || statement
            .pointer("/predicate/buildDefinition/buildType")
            .and_then(|v| v.as_str())
            != Some("https://actions.github.io/buildtypes/workflow/v1")
        || statement
            .pointer("/predicate/buildDefinition/externalParameters/workflow/repository")
            .and_then(|v| v.as_str())
            != Some("https://github.com/Luqueee/nestlet")
        || statement
            .pointer("/predicate/buildDefinition/externalParameters/workflow/path")
            .and_then(|v| v.as_str())
            != Some(".github/workflows/guest-assets.yml")
        || statement
            .pointer("/predicate/buildDefinition/externalParameters/workflow/ref")
            .and_then(|v| v.as_str())
            != Some(format!("refs/tags/v{version}").as_str())
        || statement
            .pointer("/predicate/runDetails/builder/id")
            .and_then(|v| v.as_str())
            != Some(format!("{WORKFLOW}@refs/tags/v{version}").as_str())
    {
        return Err(invalid("attestation is not SLSA provenance v1"));
    }
    let subject_matches = statement
        .get("subject")
        .and_then(|v| v.as_array())
        .is_some_and(|subjects| {
            subjects.iter().any(|subject| {
                subject.get("name").and_then(|v| v.as_str()) == Some(name)
                    && subject
                        .get("digest")
                        .and_then(|v| v.get("sha256"))
                        .and_then(|v| v.as_str())
                        == Some(digest)
            })
        });
    if !subject_matches {
        return Err(invalid(
            "attestation does not name this archive and SHA-256 digest",
        ));
    }
    Ok(())
}

/// Returns a rewound, sealed memfd; the caller must explicitly arrange descriptor inheritance.
pub(super) async fn verified_release(version: &str) -> Result<File, Box<dyn Error>> {
    if version.is_empty()
        || version.len() > 128
        || !version
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'+'))
    {
        return Err(invalid("invalid release version").into());
    }
    let tag = format!("v{version}");
    let name = archive_name(version);
    if let Some(dir) = test_releases() {
        return Ok(File::open(dir.join(name))?);
    }
    let release: Release =
        serde_json::from_slice(&document(&format!("{API}/releases/tags/{tag}")).await?)
            .map_err(|e| invalid(format!("invalid release metadata: {e}")))?;
    if !release.offers(version) {
        return Err(invalid(
            "the requested release does not contain exactly one published archive",
        )
        .into());
    }

    let fd = memfd_create(
        "nestlet-release",
        MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING,
    )?;
    let mut file = File::from(fd);
    let mut size = 0usize;
    let mut hash = Sha256::new();
    let url = format!("https://github.com/Luqueee/nestlet/releases/download/{tag}/{name}");
    registry::download(&url, |chunk| {
        if chunk.len() > ARCHIVE_LIMIT - size {
            return Err(invalid("release archive exceeds the 256 MiB limit"));
        }
        size += chunk.len();
        hash.update(chunk);
        file.write_all(chunk)
    })
    .await
    .map_err(|e| io::Error::new(e.kind(), format!("could not download release archive: {e}")))?;
    if size == 0 {
        return Err(invalid("release archive is empty").into());
    }
    fcntl_add_seals(
        &file,
        SealFlags::WRITE | SealFlags::GROW | SealFlags::SHRINK | SealFlags::SEAL,
    )?;
    let digest = format!("{:x}", hash.finalize());
    let response: Attestations =
        serde_json::from_slice(&document(&format!("{API}/attestations/sha256:{digest}")).await?)
            .map_err(|e| invalid(format!("invalid attestation response: {e}")))?;
    if response.attestations.len() > 30 {
        return Err(invalid("GitHub returned more than 30 attestations").into());
    }
    let root = TrustedRoot::from_json(SIGSTORE_PRODUCTION_TRUSTED_ROOT)?;
    let verifier = Verifier::new(&root)?;
    let policy = policy(version);
    let mut failure = String::from("no attestation was returned");
    for attestation in response.attestations {
        let bytes = if let Some(bundle) = attestation.bundle {
            serde_json::to_vec(&bundle)?
        } else if let Some(url) = attestation.bundle_url {
            match bundle_url(&url) {
                Ok(url) => match document(url).await {
                    Ok(bytes) => bytes,
                    Err(e) => {
                        failure = e.to_string();
                        continue;
                    }
                },
                Err(e) => {
                    failure = e.to_string();
                    continue;
                }
            }
        } else {
            failure = "attestation has no bundle".into();
            continue;
        };
        let result = (|| -> Result<(), Box<dyn Error>> {
            let bundle = Bundle::from_json(std::str::from_utf8(&bytes)?)?;
            file.seek(SeekFrom::Start(0))?;
            verifier.verify_reader(&mut file, &bundle, &policy)?;
            check_statement(&bundle, &name, &digest, version)?;
            Ok(())
        })();
        match result {
            Ok(()) => {
                file.seek(SeekFrom::Start(0))?;
                return Ok(file);
            }
            Err(e) => failure = e.to_string(),
        }
    }
    Err(invalid(format!("release provenance verification failed: {failure}")).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "requires network access to the published release and its attestation"]
    async fn verifies_published_release_without_github_cli() {
        use std::io::Read;
        assert!(verified_release("0.0.0").await.is_err());
        let mut file = verified_release("0.5.0").await.unwrap();
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).unwrap();
        let digest = format!("{:x}", Sha256::digest(&bytes));
        let response: Attestations = serde_json::from_slice(
            &document(&format!("{API}/attestations/sha256:{digest}"))
                .await
                .unwrap(),
        )
        .unwrap();
        let entry = response.attestations.into_iter().next().unwrap();
        let bundle = match entry.bundle {
            Some(bundle) => serde_json::to_vec(&bundle).unwrap(),
            None => document(bundle_url(entry.bundle_url.as_deref().unwrap()).unwrap())
                .await
                .unwrap(),
        };
        let bundle = Bundle::from_json(std::str::from_utf8(&bundle).unwrap()).unwrap();
        let root = TrustedRoot::from_json(SIGSTORE_PRODUCTION_TRUSTED_ROOT).unwrap();
        let verifier = Verifier::new(&root).unwrap();
        assert!(
            verifier
                .verify(bytes.as_slice(), &bundle, &policy("0.5.1"))
                .is_err()
        );
        bytes[0] ^= 1;
        assert!(
            verifier
                .verify(bytes.as_slice(), &bundle, &policy("0.5.0"))
                .is_err()
        );
    }

    #[test]
    fn sealed_archive_cannot_be_modified() {
        let fd = memfd_create("nestlet-test", MemfdFlags::ALLOW_SEALING).unwrap();
        let mut file = File::from(fd);
        file.write_all(b"archive").unwrap();
        fcntl_add_seals(
            &file,
            SealFlags::WRITE | SealFlags::GROW | SealFlags::SHRINK | SealFlags::SEAL,
        )
        .unwrap();
        file.seek(SeekFrom::Start(0)).unwrap();
        assert!(file.write_all(b"x").is_err());
        assert!(file.set_len(0).is_err());
        assert!(file.set_len(100).is_err());
    }

    #[test]
    fn rejects_forged_statement_claims() {
        let digest = "a".repeat(64);
        let mut statement = serde_json::json!({
            "_type": "https://in-toto.io/Statement/v1",
            "predicateType": "https://slsa.dev/provenance/v1",
            "predicate": {
                "buildDefinition": {
                    "buildType": "https://actions.github.io/buildtypes/workflow/v1",
                    "externalParameters": {"workflow": {
                        "repository": "https://github.com/Luqueee/nestlet",
                        "path": ".github/workflows/guest-assets.yml",
                        "ref": "refs/tags/v1.2.3"
                    }}
                },
                "runDetails": {"builder": {"id": format!("{WORKFLOW}@refs/tags/v1.2.3")}}
            },
            "subject": [{"name": "archive.tar.gz", "digest": {"sha256": digest}}]
        });
        let check = |value: &serde_json::Value, name: &str, hash: &str| {
            check_payload(&serde_json::to_vec(value).unwrap(), name, hash, "1.2.3").is_ok()
        };
        assert!(check(&statement, "archive.tar.gz", &digest));
        assert!(!check(&statement, "other.tar.gz", &digest));
        assert!(!check(&statement, "archive.tar.gz", &"b".repeat(64)));
        statement["predicate"]["buildDefinition"]["externalParameters"]["workflow"]["ref"] =
            "refs/tags/v1.2.4".into();
        assert!(!check(&statement, "archive.tar.gz", &digest));
        statement["predicate"]["buildDefinition"]["externalParameters"]["workflow"]["ref"] =
            "refs/tags/v1.2.3".into();
        statement["predicateType"] = "https://example.com/forged".into();
        assert!(!check(&statement, "archive.tar.gz", &digest));
        statement["predicateType"] = "https://slsa.dev/provenance/v1".into();
        statement["_type"] = "https://example.com/statement".into();
        assert!(!check(&statement, "archive.tar.gz", &digest));
    }

    #[test]
    fn identity_is_exact_and_bundle_urls_are_restricted() {
        let p = policy("1.2.3");
        assert_eq!(
            p.identity(),
            Some(&IdentityMatcher::Uri(format!(
                "{WORKFLOW}@refs/tags/v1.2.3"
            )))
        );
        assert_eq!(p.issuer(), Some(ISSUER));
        assert_ne!(p.identity(), policy("1.2.4").identity());
        let identity = p.identity().unwrap();
        assert!(
            identity.matches(&sigstore_verify::SubjectAltName::Uri(format!(
                "{WORKFLOW}@refs/tags/v1.2.3"
            )))
        );
        assert!(
            !identity.matches(&sigstore_verify::SubjectAltName::Uri(format!(
                "{WORKFLOW}@refs/tags/v1.2.4"
            )))
        );
        assert!(!identity.matches(&sigstore_verify::SubjectAltName::Uri("https://github.com/attacker/nestlet/.github/workflows/guest-assets.yml@refs/tags/v1.2.3".to_owned())));
        assert!(p.verifies_tlog());
        assert!(
            bundle_url("https://tmaproduction.blob.core.windows.net/attestation?sig=x").is_ok()
        );
        assert!(bundle_url("http://tmaproduction.blob.core.windows.net/a").is_err());
        assert!(bundle_url("https://tmaproduction.blob.core.windows.net.evil.example/a").is_err());
        assert!(bundle_url("https://127.0.0.1/a").is_err());
    }
}
