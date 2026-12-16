//! Which scenarios a real host runs: those of `api/conformance/scenarios/*.json` that list `real`.
//! The runner itself still decides to skip one it cannot run (for a missing capability).

use std::io;
use std::path::Path;

pub fn real(dir: &Path) -> io::Result<Vec<String>> {
    let mut files: Vec<_> = std::fs::read_dir(dir)?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    files.sort();
    let mut ids = Vec::new();
    for file in files {
        let bad = |what: &str| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{}: {what}", file.display()),
            )
        };
        let document: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&file)?).map_err(|e| bad(&e.to_string()))?;
        for scenario in document["scenarios"]
            .as_array()
            .ok_or_else(|| bad("no scenarios array"))?
        {
            let id = scenario["id"]
                .as_str()
                .ok_or_else(|| bad("a scenario without an id"))?;
            if scenario["host"]
                .as_array()
                .is_some_and(|hosts| hosts.iter().any(|h| h == "real"))
            {
                ids.push(id.to_owned());
            }
        }
    }
    Ok(ids)
}
