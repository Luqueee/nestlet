//! The coordinator/agent protocol: one JSON object per line, tagged by `type`.

use crate::config::Runner;
use serde::{Deserialize, Serialize};

/// Bumped on any change a peer could misread.
pub const PROTOCOL: u32 = 1;

/// Coordinator to agent.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    /// Run one scenario of one SDK; `unit` identifies it in every answer.
    Run {
        unit: String,
        sdk: Runner,
        scenario: String,
        timeout_ms: u64,
    },
    Cancel {
        unit: String,
    },
    /// Cancel everything and exit; end of input does the same.
    Shutdown,
}

/// Agent to coordinator.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Event {
    /// Always the first line.
    Hello {
        protocol: u32,
        rig: String,
    },
    Started {
        unit: String,
    },
    /// The tail of the runner's combined output, sent once before `Result`.
    Log {
        unit: String,
        text: String,
    },
    /// `outcome` is the runner's own per-scenario JSON.
    Result {
        unit: String,
        outcome: serde_json::Value,
    },
}

/// One line, newline included.
pub fn line<T: Serialize>(message: &T) -> String {
    let mut text = serde_json::to_string(message).expect("messages serialize");
    text.push('\n');
    text
}
