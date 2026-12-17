//! The last duration of each unit, so the next run starts the longest first.

use std::collections::HashMap;
use std::path::Path;

/// `"<sdk>/<scenario>"` to milliseconds.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct History(HashMap<String, u64>);

pub fn key(sdk: &str, scenario: &str) -> String {
    format!("{sdk}/{scenario}")
}

impl History {
    /// A missing or unreadable file is an empty history: it only costs scheduling quality.
    pub fn load(path: &Path) -> Self {
        let map = std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok());
        Self(map.unwrap_or_default())
    }

    pub fn get(&self, sdk: &str, scenario: &str) -> Option<u64> {
        self.0.get(&key(sdk, scenario)).copied()
    }

    pub fn record(&mut self, sdk: &str, scenario: &str, duration_ms: u64) {
        self.0.insert(key(sdk, scenario), duration_ms);
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        // A name of this call: concurrent runs saving at once must not write the same temporary file.
        let temporary = path.with_extension(format!("tmp.{}", crate::rundir::unique()));
        std::fs::write(&temporary, serde_json::to_vec_pretty(&self.0)?)?;
        std::fs::rename(temporary, path)
    }
}
