use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::Arc,
};

use rustls::{ClientConfig, RootCertStore, crypto::aws_lc_rs};
use rustls_pki_types::{CertificateDer, pem::PemObject};
use serde::Deserialize;

use super::reference::valid_registry;

/// One registry a pull may contact. Anything not listed is refused before network access.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegistryPolicy {
    /// How references name it: `docker.io`, `ghcr.io`, `localhost:5000`.
    pub name: String,
    /// `host[:port]` actually contacted when it differs from `name` (`registry-1.docker.io`).
    pub endpoint: Option<String>,
    /// Allow plain HTTP to this registry. For controlled or local registries only.
    #[serde(default)]
    pub insecure_http: bool,
    /// The only roots trusted for this registry; the public roots otherwise.
    pub ca_file: Option<PathBuf>,
    pub username: Option<String>,
    /// File holding the password or token; readable by its owner only.
    pub password_file: Option<PathBuf>,
    /// Hosts, besides the registry itself, whose token service may receive its credentials.
    #[serde(default)]
    pub token_hosts: Vec<String>,
}

impl RegistryPolicy {
    /// The registry a host permits when its configuration names none: Docker Hub, anonymously.
    pub fn docker_hub() -> Self {
        Self {
            name: "docker.io".to_owned(),
            endpoint: Some("registry-1.docker.io".to_owned()),
            insecure_http: false,
            ca_file: None,
            username: None,
            password_file: None,
            token_hosts: vec!["auth.docker.io".to_owned()],
        }
    }
}

pub(super) struct Registry {
    pub(super) name: String,
    pub(super) endpoint: String,
    pub(super) https: bool,
    pub(super) tls: Arc<ClientConfig>,
    pub(super) username: Option<String>,
    password_file: Option<PathBuf>,
    pub(super) token_hosts: Vec<String>,
}

impl Registry {
    /// Whether `origin` is the registry itself or one of its token hosts, over the registry's own scheme: the
    /// only destinations that may receive its credentials or be trusted with its roots.
    pub(super) fn names(&self, origin: &(bool, String, u16)) -> bool {
        let matches = |entry: &str, https: bool| {
            let (host, port) = entry
                .split_once(':')
                .map_or((entry, None), |(h, p)| (h, p.parse::<u16>().ok()));
            host == origin.1 && port.unwrap_or(if https { 443 } else { 80 }) == origin.2
        };
        origin.0 == self.https
            && (matches(&self.endpoint, self.https)
                || self
                    .token_hosts
                    .iter()
                    .any(|host| matches(host, self.https)))
    }

    /// The credentials, read when needed so a rotated file takes effect.
    pub(super) fn credentials(&self) -> io::Result<Option<(String, String)>> {
        let (Some(user), Some(path)) = (&self.username, &self.password_file) else {
            return Ok(None);
        };
        let text = fs::read_to_string(path)?;
        Ok(Some((
            user.clone(),
            text.trim_end_matches(['\n', '\r']).to_owned(),
        )))
    }
}

/// The approved registries and the trust they were configured with.
pub struct Registries {
    entries: Vec<Registry>,
    pub(super) public_tls: Arc<ClientConfig>,
}

fn invalid(text: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, text.into())
}

fn tls(roots: RootCertStore) -> io::Result<Arc<ClientConfig>> {
    let config = ClientConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(io::Error::other)?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(Arc::new(config))
}

fn public_roots() -> RootCertStore {
    RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    }
}

fn pinned_roots(path: &Path) -> io::Result<RootCertStore> {
    let mut roots = RootCertStore::empty();
    for certificate in CertificateDer::pem_file_iter(path).map_err(io::Error::other)? {
        roots
            .add(certificate.map_err(io::Error::other)?)
            .map_err(io::Error::other)?;
    }
    if roots.is_empty() {
        return Err(invalid("a registry ca_file holds no certificate"));
    }
    Ok(roots)
}

fn private_file(path: &Path, what: &str) -> io::Result<()> {
    let metadata = fs::metadata(path)?;
    if !path.is_absolute() || !metadata.is_file() {
        return Err(invalid(format!(
            "{what} must be an absolute path to a file"
        )));
    }
    #[cfg(unix)]
    if std::os::unix::fs::PermissionsExt::mode(&metadata.permissions()) & 0o077 != 0 {
        return Err(invalid(format!(
            "{what} must not be accessible to group or others"
        )));
    }
    #[cfg(windows)]
    if nestlet_vmm::sys::open_to_others(path, nestlet_vmm::sys::READ_OR_CHANGE)? {
        return Err(invalid(format!(
            "{what} must not be accessible to other users"
        )));
    }
    Ok(())
}

impl Registries {
    pub fn new(policies: &[RegistryPolicy]) -> io::Result<Self> {
        let mut entries = Vec::new();
        for policy in policies {
            let endpoint = policy
                .endpoint
                .clone()
                .unwrap_or_else(|| policy.name.clone());
            if !valid_registry(&policy.name)
                || !valid_registry(&endpoint)
                || !policy.token_hosts.iter().all(|host| valid_registry(host))
                || entries
                    .iter()
                    .any(|known: &Registry| known.name == policy.name)
            {
                return Err(invalid("registries need unique, valid host names"));
            }
            if policy.username.is_some() != policy.password_file.is_some() {
                return Err(invalid(
                    "a registry needs both username and password_file or neither",
                ));
            }
            if let Some(path) = &policy.password_file {
                private_file(path, "a registry password_file")?;
            }
            let roots = match &policy.ca_file {
                Some(path) => pinned_roots(path)?,
                None => public_roots(),
            };
            entries.push(Registry {
                name: policy.name.clone(),
                endpoint,
                https: !policy.insecure_http,
                tls: tls(roots)?,
                username: policy.username.clone(),
                password_file: policy.password_file.clone(),
                token_hosts: policy.token_hosts.clone(),
            });
        }
        Ok(Self {
            entries,
            public_tls: tls(public_roots())?,
        })
    }

    pub fn names(&self) -> Vec<String> {
        self.entries
            .iter()
            .map(|entry| entry.name.clone())
            .collect()
    }

    pub(super) fn find(&self, name: &str) -> Option<&Registry> {
        self.entries.iter().find(|entry| entry.name == name)
    }
}
