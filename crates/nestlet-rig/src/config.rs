//! Node configuration, read only from the environment (nothing about a machine lives in the repo).

use std::fmt;

/// Memory and vCPU one scenario VM is budgeted at (2 vCPU, 1 GiB, with headroom).
pub const SLOT_CPUS: u32 = 2;
pub const SLOT_MEMORY_MB: u32 = 1536;

#[derive(Debug, PartialEq, Eq)]
pub struct ConfigError(String);

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ConfigError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Runner {
    Go,
    Ts,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    pub name: String,
    /// The SSH destination; `None` is this machine.
    pub ssh: Option<String>,
    pub cpus: u32,
    pub memory_mb: u32,
    pub runners: Vec<Runner>,
    pub env_file: String,
    pub workdir: String,
}

impl Node {
    /// Scenarios that may run at once: the guaranteed limit of the budget.
    pub fn slots(&self) -> u32 {
        (self.cpus / SLOT_CPUS).min(self.memory_mb / SLOT_MEMORY_MB)
    }
}

/// Reads the nodes through `get`, which looks a variable up (so tests need no real environment).
pub fn load(get: impl Fn(&str) -> Option<String>) -> Result<Vec<Node>, ConfigError> {
    let list = get("NESTLET_RIG_NODES").ok_or_else(|| err("NESTLET_RIG_NODES is not set"))?;
    let mut nodes: Vec<Node> = Vec::new();
    for name in list.split(',').map(str::trim) {
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err(err(format!(
                "NESTLET_RIG_NODES: {name:?} is not a node name (letters, digits and _)"
            )));
        }
        if nodes.iter().any(|node| node.name == name) {
            return Err(err(format!("NESTLET_RIG_NODES: {name} is listed twice")));
        }
        nodes.push(node(name, &get)?);
    }
    Ok(nodes)
}

fn node(name: &str, get: &impl Fn(&str) -> Option<String>) -> Result<Node, ConfigError> {
    let var = |field: &str| format!("NESTLET_RIG_NODE_{}_{field}", name.to_ascii_uppercase());
    let required = |field: &str| {
        let key = var(field);
        get(&key)
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| err(format!("{key} is not set")))
    };
    let number = |field: &str| {
        let key = var(field);
        let value = required(field)?;
        value
            .trim()
            .parse::<u32>()
            .ok()
            .filter(|n| *n > 0)
            .ok_or_else(|| err(format!("{key}: {value:?} is not a positive integer")))
    };
    let ssh = get(&var("SSH")).filter(|value| !value.trim().is_empty());
    if let Some(destination) = &ssh {
        // A leading '-' would be read by ssh as an option.
        if destination.starts_with('-') || destination.contains(char::is_whitespace) {
            return Err(err(format!(
                "{}: {destination:?} is not an SSH destination",
                var("SSH")
            )));
        }
    }
    let runners_text = required("RUNNERS")?;
    let mut runners = Vec::new();
    for item in runners_text.split(',').map(str::trim) {
        let runner = match item {
            "go" => Runner::Go,
            "ts" => Runner::Ts,
            _ => {
                return Err(err(format!(
                    "{}: {item:?} is not a runner (go or ts)",
                    var("RUNNERS")
                )));
            }
        };
        if !runners.contains(&runner) {
            runners.push(runner);
        }
    }
    if ssh.is_some() && runners.contains(&Runner::Ts) {
        return Err(err(format!(
            "{}: a node over SSH runs only go (sync installs no ts runner)",
            var("RUNNERS")
        )));
    }
    let node = Node {
        name: name.to_owned(),
        ssh,
        cpus: number("CPUS")?,
        memory_mb: number("MEMORY_MB")?,
        runners,
        env_file: required("ENV_FILE")?,
        workdir: required("WORKDIR")?,
    };
    if node.slots() == 0 {
        return Err(err(format!(
            "{} and {}: the budget ({} vCPU, {} MiB) is below one scenario ({SLOT_CPUS} vCPU, {SLOT_MEMORY_MB} MiB)",
            var("CPUS"),
            var("MEMORY_MB"),
            node.cpus,
            node.memory_mb
        )));
    }
    Ok(node)
}

fn err(message: impl Into<String>) -> ConfigError {
    ConfigError(message.into())
}

/// Where the duration history and the default reports go: `NESTLET_RIG_STATE`, else the user's
/// state directory.
pub fn state_dir(get: impl Fn(&str) -> Option<String>) -> Result<std::path::PathBuf, ConfigError> {
    let set = |name: &str| {
        get(name)
            .filter(|v| !v.is_empty())
            .map(std::path::PathBuf::from)
    };
    set("NESTLET_RIG_STATE")
        .or_else(|| set("XDG_STATE_HOME").map(|d| d.join("nestlet-rig")))
        .or_else(|| set("HOME").map(|d| d.join(".local/state/nestlet-rig")))
        .ok_or_else(|| err("NESTLET_RIG_STATE is not set and neither are XDG_STATE_HOME or HOME"))
}
