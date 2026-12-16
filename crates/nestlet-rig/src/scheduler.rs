//! A shared queue of units, longest expected first, handed to whichever node has a free slot.

use crate::config::{Node, Runner};
use crate::history::History;

/// A lost node's unit may run again this many times.
pub const MAX_RETRIES: u32 = 2;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unit {
    pub sdk: Runner,
    pub scenario: String,
    /// How many times it was put back after losing its node.
    pub retries: u32,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Lost {
    /// Back in the queue.
    Requeued,
    /// Lost too many times; the caller reports it as failed.
    GaveUp(Unit),
}

struct Slot {
    runners: Vec<Runner>,
    slots: u32,
    busy: u32,
    up: bool,
}

pub struct Scheduler {
    queue: Vec<(Option<u64>, Unit)>,
    nodes: Vec<Slot>,
}

fn sdk_name(runner: Runner) -> &'static str {
    match runner {
        Runner::Go => "go",
        Runner::Ts => "ts",
    }
}

impl Scheduler {
    /// `units` are `(sdk, scenario)`; the order of `nodes` is the index `assign` returns.
    pub fn new(
        units: impl IntoIterator<Item = (Runner, String)>,
        nodes: &[Node],
        history: &History,
    ) -> Self {
        let mut queue: Vec<_> = units
            .into_iter()
            .map(|(sdk, scenario)| {
                (
                    history.get(sdk_name(sdk), &scenario),
                    Unit {
                        sdk,
                        scenario,
                        retries: 0,
                    },
                )
            })
            .collect();
        // Unknown durations first (they could be the longest), then the longest known.
        queue.sort_by(|a, b| match (a.0, b.0) {
            (None, None) => std::cmp::Ordering::Equal,
            (None, Some(_)) => std::cmp::Ordering::Less,
            (Some(_), None) => std::cmp::Ordering::Greater,
            (Some(x), Some(y)) => y.cmp(&x),
        });
        let nodes = nodes
            .iter()
            .map(|n| Slot {
                runners: n.runners.clone(),
                slots: n.slots(),
                busy: 0,
                up: true,
            })
            .collect();
        Self { queue, nodes }
    }

    pub fn pending(&self) -> usize {
        self.queue.len()
    }

    pub fn busy(&self, node: usize) -> u32 {
        self.nodes[node].busy
    }

    /// Every unit that can start now, with its node: the queue front goes to the node with the
    /// lowest share of its slots in use, so a bigger node takes proportionally more.
    pub fn assign(&mut self) -> Vec<(usize, Unit)> {
        let mut started = Vec::new();
        let mut index = 0;
        while index < self.queue.len() {
            let sdk = self.queue[index].1.sdk;
            let best = (0..self.nodes.len())
                .filter(|&n| {
                    let node = &self.nodes[n];
                    node.up && node.busy < node.slots && node.runners.contains(&sdk)
                })
                .min_by_key(|&n| {
                    u64::from(self.nodes[n].busy) * 1000 / u64::from(self.nodes[n].slots)
                });
            match best {
                Some(node) => {
                    self.nodes[node].busy += 1;
                    started.push((node, self.queue.remove(index).1));
                }
                None => index += 1,
            }
        }
        started
    }

    /// The unit ended (passed, failed or skipped): its slot is free again.
    pub fn finish(&mut self, node: usize) {
        self.nodes[node].busy = self.nodes[node].busy.saturating_sub(1);
    }

    /// The node went away with `unit` on it: no more work goes there, and the unit is put back
    /// unless it has been lost too often. Call once per unit that was running on the node.
    pub fn lost(&mut self, node: usize, mut unit: Unit) -> Lost {
        let slot = &mut self.nodes[node];
        slot.up = false;
        slot.busy = slot.busy.saturating_sub(1);
        if unit.retries >= MAX_RETRIES {
            return Lost::GaveUp(unit);
        }
        unit.retries += 1;
        self.queue.insert(0, (None, unit));
        Lost::Requeued
    }

    /// The node went away with nothing running on it.
    pub fn lost_idle(&mut self, node: usize) {
        self.nodes[node].up = false;
    }

    /// Takes every queued unit out (what is left when no node can run it).
    pub fn drain(&mut self) -> Vec<(Runner, String)> {
        self.queue
            .drain(..)
            .map(|(_, unit)| (unit.sdk, unit.scenario))
            .collect()
    }

    /// Whether any queued unit has a node that could ever run it.
    pub fn stuck(&self) -> bool {
        self.queue.iter().any(|(_, unit)| {
            !self
                .nodes
                .iter()
                .any(|n| n.up && n.runners.contains(&unit.sdk))
        })
    }
}
