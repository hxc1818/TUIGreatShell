//! Shared multi-agent state: registry, names and boards.

use std::{collections::HashMap, sync::Mutex};

use tokio::sync::mpsc;

use super::{
    board::{BoardAccess, BoardMessage, BoardRegistry},
    names::NameAllocator,
    wake::WakeEvent,
    AgentId,
};

/// Lifecycle status of an agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentStatus {
    Running,
    Parked,
    Finished,
    Abnormal,
    Cancelled,
}

impl AgentStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            AgentStatus::Running => "running",
            AgentStatus::Parked => "parked",
            AgentStatus::Finished => "finished",
            AgentStatus::Abnormal => "abnormal",
            AgentStatus::Cancelled => "cancelled",
        }
    }
}

/// Registry record for one agent.
pub struct AgentRecord {
    pub id: AgentId,
    pub name: String,
    pub parent: Option<AgentId>,
    pub depth: usize,
    pub status: AgentStatus,
    pub children: Vec<AgentId>,
    pub wake: mpsc::UnboundedSender<WakeEvent>,
    pub handle: Option<tokio::task::JoinHandle<()>>,
}

impl std::fmt::Debug for AgentRecord {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AgentRecord")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("parent", &self.parent)
            .field("depth", &self.depth)
            .field("status", &self.status)
            .field("children", &self.children)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Default)]
struct NameState {
    allocator: NameAllocator,
    by_name: HashMap<String, AgentId>,
}

/// Shared state for every agent in a session.
#[derive(Debug)]
pub struct Swarm {
    boards: Mutex<BoardRegistry>,
    names: Mutex<NameState>,
    agents: Mutex<HashMap<AgentId, AgentRecord>>,
    next_agent: Mutex<u64>,
    max_depth: usize,
}

/// Result of registering a new agent.
#[derive(Debug, Clone)]
pub struct Registration {
    pub id: AgentId,
    pub name: String,
}

impl Swarm {
    pub fn new(max_depth: usize) -> Self {
        Self {
            boards: Mutex::new(BoardRegistry::default()),
            names: Mutex::new(NameState::default()),
            agents: Mutex::new(HashMap::new()),
            next_agent: Mutex::new(0),
            max_depth,
        }
    }

    pub fn max_depth(&self) -> usize {
        self.max_depth
    }

    /// Register a new agent and give it a unique name.
    pub fn register(
        &self,
        parent: Option<AgentId>,
        wake: mpsc::UnboundedSender<WakeEvent>,
        depth: usize,
    ) -> Registration {
        let id = {
            let mut next = self.next_agent.lock().expect("next_agent");
            let id = AgentId(*next);
            *next += 1;
            id
        };

        let name = {
            let mut names = self.names.lock().expect("names");
            let name = names.allocator.allocate();
            names.by_name.insert(name.clone(), id);
            name
        };

        let mut agents = self.agents.lock().expect("agents");
        if let Some(parent) = parent {
            if let Some(record) = agents.get_mut(&parent) {
                record.children.push(id);
            }
        }
        agents.insert(
            id,
            AgentRecord {
                id,
                name: name.clone(),
                parent,
                depth,
                status: AgentStatus::Running,
                children: Vec::new(),
                wake,
                handle: None,
            },
        );
        Registration { id, name }
    }

    /// Resolve an agent name to its id.
    pub fn resolve_name(&self, name: &str) -> Option<AgentId> {
        self.names.lock().expect("names").by_name.get(name).copied()
    }

    /// Clone of an agent's wake sender.
    pub fn sender(&self, agent: AgentId) -> Option<mpsc::UnboundedSender<WakeEvent>> {
        self.agents
            .lock()
            .expect("agents")
            .get(&agent)
            .map(|record| record.wake.clone())
    }

    /// Send a wake event to an agent.
    pub fn send(&self, agent: AgentId, event: WakeEvent) -> bool {
        self.agents
            .lock()
            .expect("agents")
            .get(&agent)
            .map(|record| record.wake.send(event).is_ok())
            .unwrap_or(false)
    }

    /// Update an agent's lifecycle status.
    pub fn set_status(&self, agent: AgentId, status: AgentStatus) {
        if let Some(record) = self.agents.lock().expect("agents").get_mut(&agent) {
            record.status = status;
        }
    }

    /// Store the join handle used for cancellation.
    pub fn set_handle(&self, agent: AgentId, handle: tokio::task::JoinHandle<()>) {
        if let Some(record) = self.agents.lock().expect("agents").get_mut(&agent) {
            record.handle = Some(handle);
        }
    }

    /// Abort an agent's task.
    pub fn cancel(&self, agent: AgentId) -> bool {
        let mut agents = self.agents.lock().expect("agents");
        match agents.get_mut(&agent) {
            Some(record) => {
                record.status = AgentStatus::Cancelled;
                match record.handle.take() {
                    Some(handle) => {
                        handle.abort();
                        true
                    }
                    None => false,
                }
            }
            None => false,
        }
    }

    /// Number of children still running or parked.
    pub fn running_children(&self, agent: AgentId) -> usize {
        let agents = self.agents.lock().expect("agents");
        let Some(record) = agents.get(&agent) else {
            return 0;
        };
        record
            .children
            .iter()
            .filter(|child| {
                agents
                    .get(child)
                    .map(|child| matches!(child.status, AgentStatus::Running | AgentStatus::Parked))
                    .unwrap_or(false)
            })
            .count()
    }

    /// One-line description of an agent.
    pub fn describe(&self, agent: AgentId) -> Option<String> {
        let agents = self.agents.lock().expect("agents");
        let record = agents.get(&agent)?;
        let children: Vec<String> = record
            .children
            .iter()
            .filter_map(|child| agents.get(child))
            .map(|child| format!("{} ({})", child.name, child.status.as_str()))
            .collect();
        Some(format!(
            "{} · {} · depth {}\nchildren: {}",
            record.name,
            record.status.as_str(),
            record.depth,
            if children.is_empty() {
                "none".to_string()
            } else {
                children.join(", ")
            }
        ))
    }

    /// One line per child of an agent.
    pub fn describe_children(&self, parent: AgentId) -> Vec<String> {
        let agents = self.agents.lock().expect("agents");
        let Some(record) = agents.get(&parent) else {
            return Vec::new();
        };
        record
            .children
            .iter()
            .filter_map(|child| agents.get(child))
            .map(|child| {
                format!(
                    "{} · {} · depth {}",
                    child.name,
                    child.status.as_str(),
                    child.depth
                )
            })
            .collect()
    }

    /// Create a board where the owner has read-write access.
    pub fn create_board(&self, board: &str, owner: AgentId) -> anyhow::Result<()> {
        let mut boards = self.boards.lock().expect("boards");
        boards.create(board);
        boards.set_access(board, owner, BoardAccess::ReadWrite)
    }

    /// Set an agent's access to a board, creating the board if needed.
    pub fn set_board_access(
        &self,
        board: &str,
        agent: AgentId,
        access: BoardAccess,
    ) -> anyhow::Result<()> {
        let mut boards = self.boards.lock().expect("boards");
        boards.create(board);
        boards.set_access(board, agent, access)
    }

    /// Post to a board and return the mentioned agents that can read it.
    pub fn board_post(
        &self,
        board: &str,
        from: AgentId,
        from_name: &str,
        text: &str,
    ) -> anyhow::Result<Vec<AgentId>> {
        let names = { self.names.lock().expect("names").by_name.clone() };
        self.boards
            .lock()
            .expect("boards")
            .post(board, from, from_name, text, |name| {
                names.get(name).copied()
            })
    }

    /// Read board messages after a cursor.
    pub fn board_read(
        &self,
        board: &str,
        agent: AgentId,
        since: u64,
    ) -> anyhow::Result<Vec<BoardMessage>> {
        self.boards
            .lock()
            .expect("boards")
            .read(board, agent, since)
    }

    /// Boards an agent may read.
    pub fn board_visible(&self, agent: AgentId) -> Vec<String> {
        self.boards
            .lock()
            .expect("boards")
            .visible(agent)
            .into_iter()
            .map(str::to_string)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registers_unique_names_and_parent_links() {
        let swarm = Swarm::new(2);
        let (tx0, _rx0) = mpsc::unbounded_channel();
        let main = swarm.register(None, tx0, 0);
        let (tx1, _rx1) = mpsc::unbounded_channel();
        let child = swarm.register(Some(main.id), tx1, 1);
        assert_ne!(main.name, child.name);
        assert_eq!(swarm.resolve_name(&child.name), Some(child.id));
        assert_eq!(swarm.running_children(main.id), 1);
        swarm.set_status(child.id, AgentStatus::Finished);
        assert_eq!(swarm.running_children(main.id), 0);
    }
}
