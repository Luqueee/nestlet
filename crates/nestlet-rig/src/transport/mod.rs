//! How the coordinator talks to an agent: a pair of byte streams, whatever carries them.

pub mod local;
pub mod ssh;

use std::io::{BufRead, Write};

pub struct Channel {
    pub to_agent: Box<dyn Write + Send>,
    pub from_agent: Box<dyn BufRead + Send>,
}
