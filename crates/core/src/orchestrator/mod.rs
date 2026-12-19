//! Multi-agent orchestration: agent ids, names, blackboards, tasks and wake events.

pub mod board;
pub mod names;
pub mod task;
pub mod wake;

use std::fmt;

/// Unique id of an agent in a session (L0 is the main agent).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AgentId(pub u64);

impl fmt::Display for AgentId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "agent:{}", self.0)
    }
}
