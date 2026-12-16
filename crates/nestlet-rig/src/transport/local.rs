//! The agent of this machine, in a thread of this process, over pipes: the same code and
//! protocol as a remote one, with nothing between.

use super::Channel;
use crate::agent::{AgentConfig, serve};
use std::io::{self, BufReader};
use std::thread::{self, JoinHandle};

pub fn spawn(config: AgentConfig) -> io::Result<(Channel, JoinHandle<io::Result<()>>)> {
    let (commands_in, commands_out) = io::pipe()?;
    let (events_in, events_out) = io::pipe()?;
    let handle = thread::spawn(move || serve(BufReader::new(commands_in), events_out, &config));
    let channel = Channel {
        to_agent: Box::new(commands_out),
        from_agent: Box::new(BufReader::new(events_in)),
    };
    Ok((channel, handle))
}
