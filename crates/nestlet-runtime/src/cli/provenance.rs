//! Fetch and authenticate the exact archive of a release or branch build before it is installed.

use std::{
    error::Error,
    fs::File,
    io::{self, Seek, SeekFrom, Write},
};

use hyper::Uri;
#[cfg(target_os = "linux")]
use rustix::fs::{MemfdFlags, SealFlags, fcntl_add_seals, memfd_create};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use sigstore_trust_root::{SIGSTORE_PRODUCTION_TRUSTED_ROOT, TrustedRoot};
use sigstore_types::{Bundle, SignatureContent};
use sigstore_verify::{IdentityMatcher, VerificationPolicy, Verifier};

use crate::registry;

const API: &str = "https://api.github.com/repos/tinfra-dev/nestlet";
const ISSUER: &str = "https://token.actions.githubusercontent.com";
const REPOSITORY: &str = "https://github.com/tinfra-dev/nestlet";
/// The repositories whose signatures are accepted: a signature keeps the owner the repository had
/// when it was made, and releases up to 0.7.9 were made before it moved.
const SIGNERS: [&str; 2] = [REPOSITORY, "https://github.com/Luqueee/nestlet"];
#[cfg(target_os = "linux")]
const BRANCH_WORKFLOW: &str = "branch-build.yml";
/// How the name of the release archive of this system ends.
#[cfg(target_os = "linux")]
const ARCHIVE: &str = "-x86_64-linux-musl.tar.gz";
#[cfg(target_os = "macos")]
const ARCHIVE: &str = "-aarch64-macos.tar.gz";
#[cfg(windows)]
const ARCHIVE: &str = "-x86_64-windows.zip";
const ARCHIVE_LIMIT: usize = 256 * 1024 * 1024;
const DOCUMENT_LIMIT: usize = 4 * 1024 * 1024;

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

/// What a signature must name: the repository, the workflow, its Git reference and, for a branch,
/// the commit.
#[derive(Clone)]
struct Origin {
    repository: &'static str,
    workflow: &'static str,
    reference: String,
    commit: Option<String>,
}

impl Origin {
    fn release(version: &str) -> Self {
        Self {
            repository: REPOSITORY,
            workflow: "guest-assets.yml",
            reference: format!("refs/tags/v{version}"),
            commit: None,
        }
    }

    #[cfg(target_os = "linux")]
    fn branch(branch: &str, commit: &str) -> Self {
        Self {
            repository: REPOSITORY,
            workflow: BRANCH_WORKFLOW,
            reference: format!("refs/heads/{branch}"),
            commit: Some(commit.to_owned()),
        }
    }

    /// The same origin in every repository that may sign it.
    fn signers(&self) -> [Self; SIGNERS.len()] {
        SIGNERS.map(|repository| Self {
            repository,
            ..self.clone()
        })
    }

    fn identity(&self) -> String {
        format!(
            "{}/.github/workflows/{}@{}",
            self.repository, self.workflow, self.reference
        )
    }
}

#[cfg(target_os = "linux")]
/// The GitHub token of the caller: GitHub only lets signed-in users download workflow artifacts.
fn token(
    variable: impl Fn(&str) -> Option<String>,
    gh: impl FnOnce() -> Option<String>,
) -> io::Result<String> {
    ["GH_TOKEN", "GITHUB_TOKEN"]
        .into_iter()
        .find_map(|name| variable(name).filter(|value| !value.is_empty()))
        .or_else(gh)
        .ok_or_else(|| {
            io::Error::other(
                "GitHub only gives branch builds to signed-in users: run `gh auth login`, or set GH_TOKEN",
            )
        })
}

#[cfg(target_os = "linux")]
fn gh_token() -> Option<String> {
    let output = std::process::Command::new("gh")
        .args(["auth", "token", "--hostname", "github.com"])
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    let token = String::from_utf8(output.stdout).ok()?.trim().to_owned();
    (output.status.success() && !token.is_empty()).then_some(token)
}

async fn document(url: &str, authorization: Option<&str>) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    registry::download(url, authorization, |chunk| {
        if chunk.len() > DOCUMENT_LIMIT - bytes.len() {
            return Err(invalid("GitHub response exceeds the 4 MiB limit"));
        }
        bytes.extend_from_slice(chunk);
        Ok(())
    })
    .await
    .map_err(|e| {
        let mut message = format!("could not download GitHub metadata: {e}");
        if message.contains("HTTP status 401") {
            message.push_str("; GitHub does not accept the token: check GH_TOKEN or `gh auth status`");
        } else if message.contains("HTTP status 403") || message.contains("HTTP status 429") {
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
    format!("nestlet-{version}{ARCHIVE}")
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
            None => document(&format!("{API}/releases?per_page={PAGE}&page={page}"), None).await?,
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

fn policy(origin: &Origin) -> VerificationPolicy {
    VerificationPolicy::new(IdentityMatcher::Uri(origin.identity()), ISSUER)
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

fn check_statement(bundle: &Bundle, name: &str, digest: &str, origin: &Origin) -> io::Result<()> {
    let SignatureContent::DsseEnvelope(envelope) = &bundle.content else {
        return Err(invalid("attestation is not a DSSE envelope"));
    };
    if envelope.payload_type != "application/vnd.in-toto+json" {
        return Err(invalid("attestation has an unexpected DSSE payload type"));
    }
    check_payload(envelope.payload.as_bytes(), name, digest, origin)
}

fn check_payload(payload: &[u8], name: &str, digest: &str, origin: &Origin) -> io::Result<()> {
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
            != Some(origin.repository)
        || statement
            .pointer("/predicate/buildDefinition/externalParameters/workflow/path")
            .and_then(|v| v.as_str())
            != Some(format!(".github/workflows/{}", origin.workflow).as_str())
        || statement
            .pointer("/predicate/buildDefinition/externalParameters/workflow/ref")
            .and_then(|v| v.as_str())
            != Some(origin.reference.as_str())
        || statement
            .pointer("/predicate/runDetails/builder/id")
            .and_then(|v| v.as_str())
            != Some(origin.identity().as_str())
    {
        return Err(invalid("attestation is not SLSA provenance v1"));
    }
    if let Some(commit) = &origin.commit
        && !statement
            .pointer("/predicate/buildDefinition/resolvedDependencies")
            .and_then(|v| v.as_array())
            .is_some_and(|sources| {
                sources.iter().any(|source| {
                    source.pointer("/digest/gitCommit").and_then(|v| v.as_str()) == Some(commit)
                })
            })
    {
        return Err(invalid(format!(
            "attestation does not name commit {commit}"
        )));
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

#[cfg(target_os = "linux")]
/// A build of `branch-build.yml` that can be downloaded.
pub(super) struct BranchBuild {
    /// What its programs print for `--version`.
    pub version: String,
    branch: String,
    commit: String,
    artifact: u64,
}

#[cfg(target_os = "linux")]
#[derive(Deserialize)]
struct Runs {
    workflow_runs: Vec<Run>,
}

#[cfg(target_os = "linux")]
#[derive(Deserialize)]
struct Run {
    id: u64,
    event: String,
    head_sha: String,
}

#[cfg(target_os = "linux")]
#[derive(Deserialize)]
struct Artifacts {
    artifacts: Vec<Artifact>,
}

#[cfg(target_os = "linux")]
#[derive(Deserialize)]
struct Artifact {
    id: u64,
    name: String,
    expired: bool,
}

#[cfg(target_os = "linux")]
fn encoded(text: &str) -> String {
    use std::fmt::Write;
    let mut result = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            result.push(byte.into());
        } else {
            write!(result, "%{byte:02X}").expect("writing to a string cannot fail");
        }
    }
    result
}

#[cfg(target_os = "linux")]
/// The version an artifact is named after, when it is the archive of that commit.
fn built_version<'a>(artifact: &'a str, commit: &str) -> Option<&'a str> {
    let version = artifact.strip_prefix("nestlet-")?.strip_suffix(ARCHIVE)?;
    (version.split_once('+')?.1 == commit.get(..8)?).then_some(version)
}

#[cfg(target_os = "linux")]
/// The newest successful build of `branch`, or the one of `commit`.
pub(super) async fn branch_build(branch: &str, commit: Option<&str>) -> io::Result<BranchBuild> {
    if let Some(dir) = test_releases() {
        let builds: std::collections::HashMap<String, String> =
            serde_json::from_slice(&std::fs::read(dir.join("branches.json"))?)?;
        let version = builds.get(branch).ok_or_else(|| invalid("no build"))?;
        return Ok(BranchBuild {
            version: version.clone(),
            branch: branch.to_owned(),
            commit: String::new(),
            artifact: 0,
        });
    }
    let authorization = authorization()?;
    let mut url = format!(
        "{API}/actions/workflows/{BRANCH_WORKFLOW}/runs?status=success&per_page=20&branch={}",
        encoded(branch)
    );
    if let Some(commit) = commit {
        url.push_str("&head_sha=");
        url.push_str(commit);
    }
    let runs: Runs = serde_json::from_slice(&document(&url, Some(&authorization)).await?)
        .map_err(|e| invalid(format!("invalid list of builds: {e}")))?;
    let what = match commit {
        Some(commit) => format!("commit {commit} of branch {branch}"),
        None => format!("branch {branch}"),
    };
    // A pull request of a fork can carry the same branch name; its builds are not signed.
    let run = runs
        .workflow_runs
        .into_iter()
        .find(|run| matches!(run.event.as_str(), "push" | "workflow_dispatch"))
        .ok_or_else(|| {
            io::Error::other(format!(
                "there is no finished build of {what}: check the name, or wait for the branch-build workflow"
            ))
        })?;
    let url = format!("{API}/actions/runs/{}/artifacts", run.id);
    let list: Artifacts = serde_json::from_slice(&document(&url, Some(&authorization)).await?)
        .map_err(|e| invalid(format!("invalid list of build files: {e}")))?;
    list.artifacts
        .iter()
        .filter(|artifact| !artifact.expired)
        .find_map(|artifact| {
            Some(BranchBuild {
                version: built_version(&artifact.name, &run.head_sha)?.to_owned(),
                branch: branch.to_owned(),
                commit: run.head_sha.clone(),
                artifact: artifact.id,
            })
        })
        .ok_or_else(|| {
            io::Error::other(format!(
                "the build of {what} has no programs to download: either it expired (GitHub keeps them 30 days; push again) or the branch changes the guest files, which run {} of branch-build says",
                run.id
            ))
        })
}

#[cfg(target_os = "linux")]
fn authorization() -> io::Result<String> {
    Ok(format!(
        "Bearer {}",
        token(|name| std::env::var(name).ok(), gh_token)?
    ))
}

#[cfg(target_os = "linux")]
/// Like [`verified_release`], signed for the branch and commit of `build`.
pub(super) async fn verified_branch(build: &BranchBuild) -> Result<File, Box<dyn Error>> {
    let name = archive_name(&build.version);
    if let Some(dir) = test_releases() {
        return Ok(File::open(dir.join(name))?);
    }
    let url = format!("{API}/actions/artifacts/{}/zip", build.artifact);
    let origin = Origin::branch(&build.branch, &build.commit);
    verified(memory()?, &url, Some(&authorization()?), &name, &origin).await
}

#[cfg(target_os = "linux")]
pub(super) async fn verified_release(version: &str) -> Result<File, Box<dyn Error>> {
    verified_release_into(version, memory()?).await
}

/// A file in memory that can be sealed once it is written.
#[cfg(target_os = "linux")]
fn memory() -> io::Result<File> {
    let fd = memfd_create(
        "nestlet-release",
        MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING,
    )?;
    Ok(File::from(fd))
}

/// The verified archive of `version`, rewound: downloaded into `file`, which is empty and open to
/// read and write. A test release is opened where it is.
pub(super) async fn verified_release_into(
    version: &str,
    file: File,
) -> Result<File, Box<dyn Error>> {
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
        serde_json::from_slice(&document(&format!("{API}/releases/tags/{tag}"), None).await?)
            .map_err(|e| invalid(format!("invalid release metadata: {e}")))?;
    if !release.offers(version) {
        return Err(invalid(
            "the requested release does not contain exactly one published archive",
        )
        .into());
    }
    let url = format!("{REPOSITORY}/releases/download/{tag}/{name}");
    verified(file, &url, None, &name, &Origin::release(version)).await
}

/// Returns `file` rewound, on Linux sealed; the caller must explicitly arrange its inheritance.
async fn verified(
    mut file: File,
    url: &str,
    authorization: Option<&str>,
    name: &str,
    origin: &Origin,
) -> Result<File, Box<dyn Error>> {
    let mut size = 0usize;
    let mut hash = Sha256::new();
    registry::download(url, authorization, |chunk| {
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
    #[cfg(target_os = "linux")]
    fcntl_add_seals(
        &file,
        SealFlags::WRITE | SealFlags::GROW | SealFlags::SHRINK | SealFlags::SEAL,
    )?;
    let digest = format!("{:x}", hash.finalize());
    let response: Attestations = serde_json::from_slice(
        &document(&format!("{API}/attestations/sha256:{digest}"), None).await?,
    )
    .map_err(|e| invalid(format!("invalid attestation response: {e}")))?;
    if response.attestations.len() > 30 {
        return Err(invalid("GitHub returned more than 30 attestations").into());
    }
    let root = TrustedRoot::from_json(SIGSTORE_PRODUCTION_TRUSTED_ROOT)?;
    let verifier = Verifier::new(&root)?;
    let signers = origin.signers();
    let mut failure = String::from("no attestation was returned");
    for attestation in response.attestations {
        let bytes = if let Some(bundle) = attestation.bundle {
            serde_json::to_vec(&bundle)?
        } else if let Some(url) = attestation.bundle_url {
            match bundle_url(&url) {
                Ok(url) => match document(url, None).await {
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
        for origin in &signers {
            let result = (|| -> Result<(), Box<dyn Error>> {
                let bundle = Bundle::from_json(std::str::from_utf8(&bytes)?)?;
                file.seek(SeekFrom::Start(0))?;
                verifier.verify_reader(&mut file, &bundle, &policy(origin))?;
                check_statement(&bundle, name, &digest, origin)?;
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
    }
    Err(invalid(format!("release provenance verification failed: {failure}")).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_release_is_offered_only_with_the_archive_of_this_system() {
        let system = if cfg!(windows) {
            "x86_64-windows.zip"
        } else if cfg!(target_os = "macos") {
            "aarch64-macos.tar.gz"
        } else {
            "x86_64-linux-musl.tar.gz"
        };
        assert_eq!(archive_name("1.2.3"), format!("nestlet-1.2.3-{system}"));
        let release = |names: &[&str], state: &str| Release {
            tag_name: "v1.2.3".into(),
            draft: false,
            assets: names
                .iter()
                .map(|name| ReleaseAsset {
                    name: format!("nestlet-1.2.3-{name}"),
                    state: state.into(),
                })
                .collect(),
        };
        assert!(release(&[system], "uploaded").offers("1.2.3"));
        assert!(!release(&[system], "starter").offers("1.2.3"));
        let others: Vec<&str> = [
            "x86_64-linux-musl.tar.gz",
            "aarch64-macos.tar.gz",
            "x86_64-windows.zip",
        ]
        .into_iter()
        .filter(|name| *name != system)
        .collect();
        assert!(!release(&others, "uploaded").offers("1.2.3"));
    }

    #[cfg(target_os = "linux")]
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
            &document(&format!("{API}/attestations/sha256:{digest}"), None)
                .await
                .unwrap(),
        )
        .unwrap();
        let entry = response.attestations.into_iter().next().unwrap();
        let bundle = match entry.bundle {
            Some(bundle) => serde_json::to_vec(&bundle).unwrap(),
            None => document(
                bundle_url(entry.bundle_url.as_deref().unwrap()).unwrap(),
                None,
            )
            .await
            .unwrap(),
        };
        let bundle = Bundle::from_json(std::str::from_utf8(&bundle).unwrap()).unwrap();
        let root = TrustedRoot::from_json(SIGSTORE_PRODUCTION_TRUSTED_ROOT).unwrap();
        let verifier = Verifier::new(&root).unwrap();
        assert!(
            verifier
                .verify(
                    bytes.as_slice(),
                    &bundle,
                    &policy(&Origin::release("0.5.1"))
                )
                .is_err()
        );
        bytes[0] ^= 1;
        assert!(
            verifier
                .verify(
                    bytes.as_slice(),
                    &bundle,
                    &policy(&Origin::release("0.5.0"))
                )
                .is_err()
        );
    }

    #[cfg(target_os = "linux")]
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
                        "repository": "https://github.com/tinfra-dev/nestlet",
                        "path": ".github/workflows/guest-assets.yml",
                        "ref": "refs/tags/v1.2.3"
                    }}
                },
                "runDetails": {"builder": {"id": format!("{REPOSITORY}/.github/workflows/guest-assets.yml@refs/tags/v1.2.3")}}
            },
            "subject": [{"name": "archive.tar.gz", "digest": {"sha256": digest}}]
        });
        let check = |value: &serde_json::Value, name: &str, hash: &str| {
            check_payload(
                &serde_json::to_vec(value).unwrap(),
                name,
                hash,
                &Origin::release("1.2.3"),
            )
            .is_ok()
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
        let p = policy(&Origin::release("1.2.3"));
        assert_eq!(
            p.identity(),
            Some(&IdentityMatcher::Uri(format!(
                "{REPOSITORY}/.github/workflows/guest-assets.yml@refs/tags/v1.2.3"
            )))
        );
        assert_eq!(p.issuer(), Some(ISSUER));
        assert_ne!(p.identity(), policy(&Origin::release("1.2.4")).identity());
        let identity = p.identity().unwrap();
        assert!(
            identity.matches(&sigstore_verify::SubjectAltName::Uri(format!(
                "{REPOSITORY}/.github/workflows/guest-assets.yml@refs/tags/v1.2.3"
            )))
        );
        assert!(
            !identity.matches(&sigstore_verify::SubjectAltName::Uri(format!(
                "{REPOSITORY}/.github/workflows/guest-assets.yml@refs/tags/v1.2.4"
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

    #[test]
    fn only_the_current_and_the_former_repository_may_sign() {
        let signers = Origin::release("1.2.3").signers();
        let identities = signers.each_ref().map(Origin::identity);
        let path = "nestlet/.github/workflows/guest-assets.yml@refs/tags/v1.2.3";
        assert_eq!(
            identities,
            ["tinfra-dev", "Luqueee"].map(|owner| format!("https://github.com/{owner}/{path}"))
        );
        // The statement must name the same repository as the certificate.
        let statement = |signer: &Origin| {
            serde_json::to_vec(&serde_json::json!({
                "_type": "https://in-toto.io/Statement/v1",
                "predicateType": "https://slsa.dev/provenance/v1",
                "predicate": {
                    "buildDefinition": {
                        "buildType": "https://actions.github.io/buildtypes/workflow/v1",
                        "externalParameters": {"workflow": {
                            "repository": signer.repository,
                            "path": ".github/workflows/guest-assets.yml",
                            "ref": "refs/tags/v1.2.3"
                        }}
                    },
                    "runDetails": {"builder": {"id": signer.identity()}}
                },
                "subject": [{"name": "a.tar.gz", "digest": {"sha256": "a"}}]
            }))
            .unwrap()
        };
        let [new, old] = &signers;
        for (signed, checked, accepted) in [
            (new, new, true),
            (old, old, true),
            (new, old, false),
            (old, new, false),
        ] {
            assert_eq!(
                check_payload(&statement(signed), "a.tar.gz", "a", checked).is_ok(),
                accepted
            );
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_branch_build_is_signed_for_its_branch_and_commit() {
        let (digest, commit) = ("a".repeat(64), "1a2b3c4d".repeat(5));
        let origin = Origin::branch("feat/x", &commit);
        let payload = serde_json::to_vec(&serde_json::json!({
            "_type": "https://in-toto.io/Statement/v1",
            "predicateType": "https://slsa.dev/provenance/v1",
            "predicate": {
                "buildDefinition": {
                    "buildType": "https://actions.github.io/buildtypes/workflow/v1",
                    "externalParameters": {"workflow": {
                        "repository": REPOSITORY,
                        "path": ".github/workflows/branch-build.yml",
                        "ref": "refs/heads/feat/x"
                    }},
                    "resolvedDependencies": [{"digest": {"gitCommit": commit}}]
                },
                "runDetails": {"builder": {"id": origin.identity()}}
            },
            "subject": [{"name": "a.tar.gz", "digest": {"sha256": digest}}]
        }))
        .unwrap();
        let check = |origin: &Origin| check_payload(&payload, "a.tar.gz", &digest, origin);
        assert!(check(&origin).is_ok());
        assert!(check(&Origin::branch("main", &commit)).is_err());
        assert!(check(&Origin::branch("feat/x", &"b".repeat(40))).is_err());
        assert!(check(&Origin::release("1.2.3")).is_err());
        assert_ne!(
            policy(&origin).identity(),
            policy(&Origin::release("feat/x")).identity()
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_token_comes_from_the_environment_and_then_from_gh() {
        let from = |set: &'static [(&str, &str)], gh: Option<&str>| {
            token(
                |name| Some(set.iter().find(|(key, _)| *key == name)?.1.to_owned()),
                || gh.map(str::to_owned),
            )
        };
        let both: &[_] = &[("GITHUB_TOKEN", "b"), ("GH_TOKEN", "a")];
        assert_eq!(from(both, Some("c")).unwrap(), "a");
        assert_eq!(from(&both[..1], Some("c")).unwrap(), "b");
        assert_eq!(from(&[("GH_TOKEN", "")], Some("c")).unwrap(), "c");
        let failure = from(&[], None).unwrap_err().to_string();
        assert!(failure.contains("gh auth login") && failure.contains("GH_TOKEN"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn only_the_archive_of_the_commit_is_a_build() {
        let commit = "1a2b3c4d".repeat(5);
        let version = |name: &str| built_version(name, &commit).map(str::to_owned);
        let name = archive_name("0.7.0+1a2b3c4d");
        assert_eq!(version(&name).unwrap(), "0.7.0+1a2b3c4d");
        assert_eq!(version(&archive_name("0.7.0+deadbeef")), None);
        assert_eq!(version(&archive_name("0.7.0")), None);
        assert_eq!(version("binaries-0.7.0"), None);
        assert_eq!(encoded("feat/a b&c"), "feat%2Fa%20b%26c");
    }
}
