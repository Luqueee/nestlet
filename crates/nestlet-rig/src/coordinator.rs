//! Drives the agents: gives units to nodes through the scheduler, collects results, puts back
//! the work of a node that went away, and returns everything that happened.

use crate::config::{Node, Runner};
use crate::history::History;
use crate::protocol::{self, Command, Event, PROTOCOL};
use crate::scheduler::{Lost, Scheduler, Unit};
use crate::transport::Channel;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, Write};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

pub struct NodeLink {
    pub node: Node,
    pub channel: Channel,
    /// Digests the node's binaries must have (`None` for the agent of this process).
    pub expected: Option<BTreeMap<String, String>>,
}

#[derive(Debug)]
pub struct Record {
    pub sdk: Runner,
    pub scenario: String,
    pub node: String,
    /// It was put back at least once after its node went away.
    pub retried: bool,
    pub outcome: Value,
    /// When the runner started, as it wrote it; `None` if it never wrote a report.
    pub started_at: Option<String>,
    /// Output tail of the runner, kept for failures.
    pub log: Option<String>,
}

#[derive(Debug, Default)]
pub struct Summary {
    pub records: Vec<Record>,
    /// Nodes that did not take part, with the reason.
    pub refused: Vec<(String, String)>,
    /// Units that never got a real outcome (no node could run them, or every node they ran on was lost).
    pub incomplete: Vec<(Runner, String, String)>,
    pub wall: Duration,
    /// When `drive` began (the report's `startedAt` when no runner reported one); `None` only
    /// for a summary not made by `drive`.
    pub started_at: Option<std::time::SystemTime>,
}

enum Message {
    Event(usize, Event),
    Closed(usize),
}

/// Reads the first line of a channel and accepts it only if it is a compatible hello.
fn hello(channel: &mut Channel, expected: Option<&BTreeMap<String, String>>) -> Result<(), String> {
    let mut text = String::new();
    match channel.from_agent.read_line(&mut text) {
        Ok(0) | Err(_) => return Err("the agent said nothing".into()),
        Ok(_) => {}
    }
    match serde_json::from_str::<Event>(&text) {
        Ok(Event::Hello {
            protocol, binaries, ..
        }) if protocol == PROTOCOL => match expected {
            None => Ok(()),
            Some(expected) => match expected
                .iter()
                .find(|(name, digest)| binaries.get(*name) != Some(digest))
            {
                None => Ok(()),
                Some((name, _)) if binaries.contains_key(name) => Err(format!(
                    "{name} on the node differs from the one under test"
                )),
                Some((name, _)) => Err(format!(
                    "{name} is missing on the node (run `nestlet-rig sync`)"
                )),
            },
        },
        Ok(Event::Hello { protocol, .. }) => {
            Err(format!("protocol {protocol}, this is {PROTOCOL}"))
        }
        _ => Err(format!("the first line was not a hello: {}", text.trim())),
    }
}

pub fn drive(
    links: Vec<NodeLink>,
    units: Vec<(Runner, String)>,
    timeout_ms: u64,
    history: &mut History,
) -> Summary {
    let started = Instant::now();
    let mut summary = Summary {
        started_at: Some(std::time::SystemTime::now()),
        ..Default::default()
    };
    let mut nodes = Vec::new();
    let mut writers: Vec<Box<dyn Write + Send>> = Vec::new();
    let (tx, rx) = mpsc::channel();
    for mut link in links {
        if let Err(reason) = hello(&mut link.channel, link.expected.as_ref()) {
            summary.refused.push((link.node.name, reason));
            continue;
        }
        let index = nodes.len();
        let (sender, mut reader) = (tx.clone(), link.channel.from_agent);
        thread::spawn(move || {
            let mut text = String::new();
            loop {
                text.clear();
                match reader.read_line(&mut text) {
                    Ok(n) if n > 0 => match serde_json::from_str::<Event>(&text) {
                        Ok(event) => {
                            let _ = sender.send(Message::Event(index, event));
                        }
                        Err(_) => break,
                    },
                    _ => break,
                }
            }
            let _ = sender.send(Message::Closed(index));
        });
        writers.push(link.channel.to_agent);
        nodes.push(link.node);
    }
    drop(tx);

    let mut scheduler = Scheduler::new(units, &nodes, history);
    let mut running: HashMap<String, (usize, Unit, Instant)> = HashMap::new();
    let mut logs: HashMap<String, String> = HashMap::new();
    let mut counter = 0_u64;
    loop {
        for (node, unit) in scheduler.assign() {
            counter += 1;
            let id = format!("u{counter}");
            let command = Command::Run {
                unit: id.clone(),
                sdk: unit.sdk,
                scenario: unit.scenario.clone(),
                timeout_ms,
            };
            // A node that cannot be written to is gone; its Closed message follows.
            let _ = writers[node]
                .write_all(protocol::line(&command).as_bytes())
                .and_then(|()| writers[node].flush());
            running.insert(id, (node, unit, Instant::now()));
        }
        if running.is_empty() {
            break;
        }
        let Ok(message) = rx.recv() else { break };
        match message {
            Message::Event(_, Event::Log { unit, text }) => {
                logs.insert(unit, text);
            }
            Message::Event(
                node,
                Event::Result {
                    unit,
                    outcome,
                    started_at,
                },
            ) => {
                let Some((_, work, began)) = running.remove(&unit) else {
                    continue;
                };
                scheduler.finish(node);
                let ms = outcome["durationMs"]
                    .as_u64()
                    .unwrap_or_else(|| began.elapsed().as_millis() as u64);
                if outcome["status"] != "skipped" {
                    history.record(sdk_name(work.sdk), &work.scenario, ms);
                }
                let log = (outcome["status"] == "failed")
                    .then(|| logs.remove(&unit))
                    .flatten();
                summary.records.push(Record {
                    sdk: work.sdk,
                    scenario: work.scenario.clone(),
                    node: nodes[node].name.clone(),
                    retried: work.retries > 0,
                    outcome,
                    started_at,
                    log,
                });
            }
            Message::Event(..) => {}
            Message::Closed(node) => {
                let lost: Vec<String> = running
                    .iter()
                    .filter(|(_, (n, ..))| *n == node)
                    .map(|(id, _)| id.clone())
                    .collect();
                if lost.is_empty() {
                    scheduler.lost_idle(node);
                }
                for id in lost {
                    let (_, unit, _) = running.remove(&id).expect("listed");
                    if let Lost::GaveUp(unit) = scheduler.lost(node, unit) {
                        summary.incomplete.push((
                            unit.sdk,
                            unit.scenario,
                            format!(
                                "lost {} times with its node",
                                crate::scheduler::MAX_RETRIES + 1
                            ),
                        ));
                    }
                }
            }
        }
    }
    for (sdk, scenario) in scheduler.drain() {
        summary
            .incomplete
            .push((sdk, scenario, "no node could run it".into()));
    }
    for writer in &mut writers {
        let _ = writer.write_all(protocol::line(&Command::Shutdown).as_bytes());
        let _ = writer.flush();
    }
    summary.wall = started.elapsed();
    summary
}

pub fn sdk_name(runner: Runner) -> &'static str {
    match runner {
        Runner::Go => "go",
        Runner::Ts => "ts",
    }
}
