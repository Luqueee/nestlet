//! SHA-256 of the files in a directory, by file name: what `hello` announces and `sync` installs.

use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io;
use std::path::Path;

pub fn file(path: &Path) -> io::Result<String> {
    let mut hasher = Sha256::new();
    io::copy(&mut std::fs::File::open(path)?, &mut hasher)?;
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// Regular files directly in `dir`; a missing directory has none.
pub fn directory(dir: &Path) -> BTreeMap<String, String> {
    let mut found = BTreeMap::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if entry.file_type().is_ok_and(|t| t.is_file())
            && let (Some(name), Ok(digest)) = (
                entry.file_name().to_str().map(str::to_owned),
                file(&entry.path()),
            )
        {
            found.insert(name, digest);
        }
    }
    found
}
