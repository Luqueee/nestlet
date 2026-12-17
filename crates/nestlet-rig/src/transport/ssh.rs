//! An agent on another machine: the system `ssh` running `nestlet-rig agent` there. Keys, host
//! keys and jump hosts stay in the user's SSH configuration; `BatchMode` means it never prompts.

use super::Channel;
use crate::config::Node;
use std::io::{self, BufReader};
use std::process::{Child, Command, Stdio};

pub fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// The command line the node runs; also what `ssh` is given.
pub fn remote_command(node: &Node) -> String {
    let runners: Vec<&str> = node
        .runners
        .iter()
        .map(|r| crate::coordinator::sdk_name(*r))
        .collect();
    let command = format!(
        "{} agent --workdir {} --env-file {} --runners {}",
        quote(&format!("{}/bin/nestlet-rig", node.workdir)),
        quote(&node.workdir),
        quote(&node.env_file),
        runners.join(",")
    );
    match crate::remote_cache::agent_lock(node) {
        Some(lock) => format!("flock -s -- {} {command}", quote(&lock)),
        None => command,
    }
}

/// `ssh` is the process to wait for after the channel is dropped (the remote agent exits on EOF).
pub fn spawn(node: &Node) -> io::Result<(Channel, Child)> {
    let destination = node
        .ssh
        .as_deref()
        .ok_or_else(|| io::Error::other("not an SSH node"))?;
    let mut child = Command::new("ssh")
        .args([
            "-o",
            "BatchMode=yes",
            "-o",
            "ConnectTimeout=10",
            "-o",
            "ServerAliveInterval=15",
            "-o",
            "ServerAliveCountMax=3",
            "--",
        ])
        .arg(destination)
        .arg(remote_command(node))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let channel = Channel {
        to_agent: Box::new(child.stdin.take().expect("piped")),
        from_agent: Box::new(BufReader::new(child.stdout.take().expect("piped"))),
    };
    Ok((channel, child))
}
