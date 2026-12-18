use std::io;

/// A parsed image reference: `[registry/]repository[:tag][@sha256:digest]`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Reference {
    pub registry: String,
    pub repository: String,
    pub target: Target,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Target {
    Tag(String),
    Digest(String),
}

fn invalid(text: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, text.into())
}

impl Reference {
    /// `docker.io` names the default registry, where a single-component repository lives
    /// under `library/`.
    pub fn parse(text: &str) -> io::Result<Self> {
        if text.is_empty() || text.len() > 255 || text.bytes().any(|b| b.is_ascii_control()) {
            return Err(invalid("invalid image reference"));
        }
        let (rest, digest) = match text.split_once('@') {
            Some((rest, digest)) => (rest, Some(digest)),
            None => (text, None),
        };
        if let Some(digest) = digest {
            let hex = digest.strip_prefix("sha256:").unwrap_or_default();
            if hex.len() != 64 || !hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
                return Err(invalid(
                    "the digest must be sha256 with 64 lowercase hex digits",
                ));
            }
        }
        let last = rest.rfind('/').unwrap_or(0);
        let (name, tag) = match rest[last..].find(':') {
            Some(i) => (&rest[..last + i], Some(&rest[last + i + 1..])),
            None => (rest, None),
        };
        let (registry, repository) = match name.split_once('/') {
            Some((first, path))
                if first.contains('.') || first.contains(':') || first == "localhost" =>
            {
                (first.to_owned(), path.to_owned())
            }
            _ => ("docker.io".to_owned(), name.to_owned()),
        };
        let repository = if registry == "docker.io" && !repository.contains('/') {
            format!("library/{repository}")
        } else {
            repository
        };
        if !valid_registry(&registry) || !valid_repository(&repository) {
            return Err(invalid("invalid image reference"));
        }
        let target = match (digest, tag) {
            (Some(digest), _) => Target::Digest(digest.to_owned()),
            (None, Some(tag)) => {
                let ok = (1..=128).contains(&tag.len())
                    && tag.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
                    && tag
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'));
                if !ok {
                    return Err(invalid("invalid image tag"));
                }
                Target::Tag(tag.to_owned())
            }
            (None, None) => Target::Tag("latest".to_owned()),
        };
        Ok(Self {
            registry,
            repository,
            target,
        })
    }

    /// The catalog tag a reference gets, in Docker's short form (`alpine:latest`, `acme/app:1.2`,
    /// `ghcr.io/acme/app:1`): none when pinned by digest.
    pub fn tag_name(&self) -> Option<String> {
        let Target::Tag(tag) = &self.target else {
            return None;
        };
        let name = match (self.registry.as_str(), self.repository.as_str()) {
            ("docker.io", repository) => repository
                .strip_prefix("library/")
                .filter(|rest| !rest.contains('/'))
                .unwrap_or(repository)
                .to_owned(),
            (registry, repository) => format!("{registry}/{repository}"),
        };
        Some(format!("{name}:{tag}"))
    }

    /// What the registry API takes after `/manifests/`.
    pub fn target_text(&self) -> &str {
        match &self.target {
            Target::Tag(text) | Target::Digest(text) => text,
        }
    }
}

pub(super) fn valid_registry(host: &str) -> bool {
    let (name, port) = host.split_once(':').unwrap_or((host, ""));
    (1..=253).contains(&name.len())
        && name
            .bytes()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'.' | b'-'))
        && !name.starts_with(['.', '-'])
        && (port.is_empty() || (port.len() <= 5 && port.bytes().all(|b| b.is_ascii_digit())))
        && !host.ends_with(':')
}

fn valid_repository(repository: &str) -> bool {
    !repository.is_empty()
        && repository.len() <= 255
        && repository.split('/').all(|part| {
            !part.is_empty()
                && part.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
                && part.ends_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
                && part
                    .bytes()
                    .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'.' | b'_' | b'-'))
        })
}
