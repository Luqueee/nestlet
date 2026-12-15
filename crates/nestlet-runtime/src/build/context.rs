//! The build context: the entries an SDK streams are checked, filtered by the ignore patterns and
//! packed into the one ustar archive that goes into the build VM. Every rule of what may be in a
//! context lives here, and runs before any step of the build does.
//!
//! The archive is deterministic (owner 0:0, mtime 0), so equal contexts give equal archives. No
//! entry is ever extracted on the host: a path is only a name inside the archive.

use std::collections::HashMap;
use std::io::{self, Write};

use super::ignore::Ignore;

const BLOCK: u64 = 512;
/// An archive ends with two zero blocks.
const END: u64 = 2 * BLOCK;
/// More entries than the biggest context a host accepts could hold at one block each.
const MAX_ENTRIES: u64 = 1 << 21;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    File,
    Directory,
    Symlink,
}

#[derive(Debug, Clone)]
pub(crate) struct Entry {
    pub(crate) path: String,
    pub(crate) kind: Kind,
    pub(crate) mode: u32,
    pub(crate) size: u64,
    pub(crate) link: String,
}

#[derive(Debug)]
pub(crate) enum ContextError {
    /// A rule of the context broke; `path` is the offending path and nothing else of the entry.
    Invalid {
        path: String,
        message: String,
    },
    /// The packed context would pass the host's limit.
    TooLarge,
    /// The stream broke the framing: data without a file, a file cut short, an unset kind.
    Malformed(String),
    Io(io::Error),
}

impl From<io::Error> for ContextError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

fn invalid(path: &str, message: impl Into<String>) -> ContextError {
    ContextError::Invalid {
        path: path.to_owned(),
        message: message.into(),
    }
}

fn too_long(path: &str) -> ContextError {
    invalid(path, format!("path is too long: {path}"))
}

/// The ustar `name` and `prefix` fields for `path`, splitting at a `/` when it is over 100 bytes.
fn split(path: &str) -> Option<(&str, &str)> {
    if path.len() <= 100 {
        return Some((path, ""));
    }
    path.match_indices('/')
        .map(|(at, _)| (&path[at + 1..], &path[..at]))
        .find(|(name, prefix)| prefix.len() <= 155 && name.len() <= 100)
}

fn put(block: &mut [u8; 512], at: usize, length: usize, text: &str) -> Option<()> {
    let bytes = text.as_bytes();
    (bytes.len() <= length).then(|| block[at..at + bytes.len()].copy_from_slice(bytes))
}

fn octal(block: &mut [u8; 512], at: usize, length: usize, value: u64) -> Option<()> {
    if value >= 8u64.pow(length as u32 - 1) {
        return None;
    }
    put(
        block,
        at,
        length,
        &format!("{value:0>w$o}\0", w = length - 1),
    )
}

/// One ustar header: owner 0:0, mtime 0.
fn header(entry: &Entry, mode: u32) -> Result<[u8; 512], ContextError> {
    let path = &entry.path;
    let mut block = [0u8; 512];
    let name = match entry.kind {
        Kind::Directory => format!("{path}/"),
        _ => path.clone(),
    };
    let (short, prefix) = split(&name).ok_or_else(|| too_long(path))?;
    let size = if entry.kind == Kind::File {
        entry.size
    } else {
        0
    };
    let kind = match entry.kind {
        Kind::File => b'0',
        Kind::Directory => b'5',
        Kind::Symlink => b'2',
    };
    let fits = put(&mut block, 0, 100, short)
        .and(octal(&mut block, 100, 8, u64::from(mode)))
        .and(octal(&mut block, 108, 8, 0))
        .and(octal(&mut block, 116, 8, 0))
        .and(octal(&mut block, 124, 12, size))
        .and(octal(&mut block, 136, 12, 0));
    if fits.is_none() {
        return Err(invalid(path, format!("a file is too large: {path}")));
    }
    block[148..156].fill(b' ');
    block[156] = kind;
    put(&mut block, 157, 100, &entry.link)
        .ok_or_else(|| invalid(path, format!("link target is too long: {path}")))?;
    block[257..265].copy_from_slice(b"ustar\x0000");
    put(&mut block, 345, 155, prefix).ok_or_else(|| too_long(path))?;
    let sum: u32 = block.iter().map(|byte| u32::from(*byte)).sum();
    put(&mut block, 148, 8, &format!("{sum:0>6o}\0 ")).expect("eight bytes");
    Ok(block)
}

fn padding(size: u64) -> u64 {
    (BLOCK - size % BLOCK) % BLOCK
}

fn valid_path(path: &str) -> Result<(), ContextError> {
    if path.is_empty() || path.contains('\0') {
        return Err(invalid(path, "an entry path must be a non-empty path"));
    }
    if path.starts_with('/') {
        return Err(invalid(
            path,
            "an entry path must be relative to the context",
        ));
    }
    if path.split('/').any(|part| matches!(part, "" | "." | "..")) {
        return Err(invalid(
            path,
            "an entry path must not hold empty, \".\" or \"..\" segments",
        ));
    }
    Ok(())
}

/// What a plan's `copy` needs to know of the entry a source names.
struct Seen {
    directory: bool,
    excluded: bool,
}

struct Open {
    size: u64,
    remaining: u64,
    keep: bool,
    path: String,
}

pub(crate) struct ContextWriter<W: Write> {
    out: W,
    ignore: Ignore,
    limit: u64,
    written: u64,
    entries: u64,
    /// Every entry packed so far: the parent of a later entry must be a directory among them.
    kept: HashMap<String, Kind>,
    /// Whether a directory, as an ancestor, takes what is below it out.
    verdicts: HashMap<String, bool>,
    /// The entries a `copy` source passes through, whether or not they were packed.
    watched: HashMap<String, Seen>,
    sources: Vec<String>,
    file: Option<Open>,
}

impl<W: Write> ContextWriter<W> {
    /// `sources` are the `copy` sources of a plan, checked once the whole context is known.
    pub(crate) fn new(out: W, patterns: &[String], limit: u64, sources: &[&str]) -> Self {
        Self {
            out,
            ignore: Ignore::new(patterns),
            limit,
            written: 0,
            entries: 0,
            kept: HashMap::new(),
            verdicts: HashMap::new(),
            watched: HashMap::new(),
            sources: sources.iter().map(|source| (*source).to_owned()).collect(),
            file: None,
        }
    }

    fn reserve(&mut self, bytes: u64) -> Result<(), ContextError> {
        self.written = self.written.saturating_add(bytes);
        if self.written > self.limit {
            return Err(ContextError::TooLarge);
        }
        Ok(())
    }

    /// Whether a directory above `path` is excluded, which takes `path` out with it.
    fn pruned(&mut self, path: &str) -> bool {
        let mut end = 0;
        while let Some(at) = path[end..].find('/') {
            end += at;
            let ancestor = &path[..end];
            end += 1;
            let excluded = match self.verdicts.get(ancestor) {
                Some(excluded) => *excluded,
                None => {
                    let excluded = self.ignore.excludes(ancestor, true);
                    self.verdicts.insert(ancestor.to_owned(), excluded);
                    excluded
                }
            };
            if excluded {
                return true;
            }
        }
        false
    }

    fn watch(&mut self, entry: &Entry) {
        let on_a_source = self.sources.iter().any(|source| {
            let mut parts = source
                .split('/')
                .filter(|part| !part.is_empty() && *part != ".");
            let mut path = String::new();
            parts.any(|part| {
                if !path.is_empty() {
                    path.push('/');
                }
                path.push_str(part);
                path == entry.path
            })
        });
        if on_a_source {
            let directory = entry.kind == Kind::Directory;
            self.watched.insert(
                entry.path.clone(),
                Seen {
                    directory,
                    excluded: self.ignore.excludes(&entry.path, directory),
                },
            );
        }
    }

    fn skip(&mut self, entry: &Entry) {
        if entry.kind == Kind::File && entry.size > 0 {
            self.file = Some(Open {
                size: entry.size,
                remaining: entry.size,
                keep: false,
                path: entry.path.clone(),
            });
        }
    }

    /// Takes the next entry of the context. A file's bytes follow through `data`.
    pub(crate) fn entry(&mut self, entry: Entry) -> Result<(), ContextError> {
        if let Some(open) = &self.file {
            return Err(ContextError::Malformed(format!(
                "the data of {} ended early",
                open.path
            )));
        }
        valid_path(&entry.path)?;
        if entry.mode > 0o7777 {
            return Err(invalid(&entry.path, "an entry mode is at most 0o7777"));
        }
        if entry.kind == Kind::Symlink && (entry.link.is_empty() || entry.link.contains('\0')) {
            return Err(invalid(&entry.path, "a link must point somewhere"));
        }
        if entry.kind != Kind::File && entry.size != 0 {
            return Err(invalid(&entry.path, "only a file has a size"));
        }
        if entry.kind != Kind::Symlink && !entry.link.is_empty() {
            return Err(invalid(&entry.path, "only a link has a target"));
        }
        self.entries += 1;
        if self.entries > MAX_ENTRIES {
            return Err(ContextError::TooLarge);
        }
        self.watch(&entry);
        if self
            .ignore
            .excludes(&entry.path, entry.kind == Kind::Directory)
            || self.pruned(&entry.path)
        {
            self.skip(&entry);
            return Ok(());
        }
        if let Some((parent, _)) = entry.path.rsplit_once('/')
            && self.kept.get(parent) != Some(&Kind::Directory)
        {
            return Err(invalid(
                &entry.path,
                "the directory that holds an entry must be sent before it",
            ));
        }
        if self.kept.contains_key(&entry.path) {
            return Err(invalid(&entry.path, "an entry was sent twice"));
        }
        let size = if entry.kind == Kind::File {
            entry.size
        } else {
            0
        };
        self.reserve(BLOCK + size + padding(size))?;
        let mode = if entry.kind == Kind::Symlink {
            0o777
        } else {
            entry.mode
        };
        self.out.write_all(&header(&entry, mode)?)?;
        if size > 0 {
            self.file = Some(Open {
                size,
                remaining: size,
                keep: true,
                path: entry.path.clone(),
            });
        }
        self.kept.insert(entry.path, entry.kind);
        Ok(())
    }

    /// Takes bytes of the file the last entry started.
    pub(crate) fn data(&mut self, bytes: &[u8]) -> Result<(), ContextError> {
        let Some(open) = &mut self.file else {
            return Err(ContextError::Malformed(
                "data must follow the entry of a file".into(),
            ));
        };
        if bytes.len() as u64 > open.remaining {
            return Err(ContextError::Malformed(format!(
                "{} has more data than its size",
                open.path
            )));
        }
        open.remaining -= bytes.len() as u64;
        if open.keep {
            self.out.write_all(bytes)?;
        }
        if open.remaining == 0 {
            let keep = open.keep;
            let pad = padding(open.size) as usize;
            self.file = None;
            if keep {
                self.out.write_all(&[0u8; 512][..pad])?;
            }
        }
        Ok(())
    }

    /// Ends the archive and checks the `copy` sources against what the context held.
    pub(crate) fn finish(mut self) -> Result<W, ContextError> {
        if let Some(open) = &self.file {
            return Err(ContextError::Malformed(format!(
                "the data of {} ended early",
                open.path
            )));
        }
        self.reserve(END)?;
        self.out.write_all(&[0u8; END as usize])?;
        for source in &self.sources {
            let parts: Vec<&str> = source
                .split('/')
                .filter(|part| !part.is_empty() && *part != ".")
                .collect();
            let mut path = String::new();
            for (index, part) in parts.iter().enumerate() {
                if !path.is_empty() {
                    path.push('/');
                }
                path.push_str(part);
                let reason = match self.watched.get(&path) {
                    None => "does not exist in the build context",
                    Some(seen) if index < parts.len() - 1 && !seen.directory => {
                        "must not pass through a link or a file"
                    }
                    Some(seen) if seen.excluded => "is excluded by an ignore pattern",
                    Some(_) => continue,
                };
                return Err(invalid(source, format!("copy source {source} {reason}")));
            }
        }
        self.out.flush()?;
        Ok(self.out)
    }
}

#[cfg(test)]
#[path = "../../tests/unit/build_context.rs"]
mod tests;
