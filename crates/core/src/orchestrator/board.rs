//! Shared blackboards for inter-agent messages.

use std::collections::{BTreeMap, HashMap};

use anyhow::{bail, Result};

use super::AgentId;

/// Access level an agent has on a board.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum BoardAccess {
    None,
    Read,
    ReadWrite,
}

/// One posted message.
#[derive(Debug, Clone)]
pub struct BoardMessage {
    pub seq: u64,
    pub from: AgentId,
    pub from_name: String,
    pub text: String,
    pub mentions: Vec<AgentId>,
}

#[derive(Debug, Default)]
struct Board {
    messages: Vec<BoardMessage>,
    access: HashMap<AgentId, BoardAccess>,
}

/// All boards in a session.
#[derive(Debug, Default)]
pub struct BoardRegistry {
    boards: BTreeMap<String, Board>,
}

impl BoardRegistry {
    /// Create a board if it does not exist yet.
    pub fn create(&mut self, name: &str) {
        self.boards.entry(name.to_string()).or_default();
    }

    /// Grant (or revoke) an agent's access to a board.
    pub fn set_access(&mut self, board: &str, agent: AgentId, access: BoardAccess) -> Result<()> {
        let entry = self
            .boards
            .get_mut(board)
            .ok_or_else(|| anyhow::anyhow!("unknown board `{board}`"))?;
        entry.access.insert(agent, access);
        Ok(())
    }

    /// Current access level of an agent on a board.
    pub fn access(&self, board: &str, agent: AgentId) -> BoardAccess {
        self.boards
            .get(board)
            .and_then(|entry| entry.access.get(&agent))
            .copied()
            .unwrap_or(BoardAccess::None)
    }

    /// Post a message. Returns the mentioned agents that may read the board.
    pub fn post(
        &mut self,
        board: &str,
        from: AgentId,
        from_name: &str,
        text: &str,
        resolve: impl Fn(&str) -> Option<AgentId>,
    ) -> Result<Vec<AgentId>> {
        let entry = self
            .boards
            .get_mut(board)
            .ok_or_else(|| anyhow::anyhow!("unknown board `{board}`"))?;
        let access = entry
            .access
            .get(&from)
            .copied()
            .unwrap_or(BoardAccess::None);
        if access < BoardAccess::ReadWrite {
            bail!("agent `{from_name}` cannot write to board `{board}`");
        }

        let mut mentions: Vec<AgentId> = Vec::new();
        for name in parse_mention_names(text) {
            if let Some(agent) = resolve(&name) {
                if !mentions.contains(&agent) {
                    mentions.push(agent);
                }
            }
        }

        let seq = entry.messages.len() as u64 + 1;
        entry.messages.push(BoardMessage {
            seq,
            from,
            from_name: from_name.to_string(),
            text: text.to_string(),
            mentions: mentions.clone(),
        });

        Ok(mentions
            .into_iter()
            .filter(|agent| {
                entry
                    .access
                    .get(agent)
                    .copied()
                    .unwrap_or(BoardAccess::None)
                    >= BoardAccess::Read
            })
            .collect())
    }

    /// Read messages after `since` (exclusive) if the agent may read the board.
    pub fn read(&self, board: &str, agent: AgentId, since: u64) -> Result<Vec<BoardMessage>> {
        let entry = self
            .boards
            .get(board)
            .ok_or_else(|| anyhow::anyhow!("unknown board `{board}`"))?;
        if entry
            .access
            .get(&agent)
            .copied()
            .unwrap_or(BoardAccess::None)
            < BoardAccess::Read
        {
            bail!("agent {agent} cannot read board `{board}`");
        }
        Ok(entry
            .messages
            .iter()
            .filter(|message| message.seq > since)
            .cloned()
            .collect())
    }

    /// Boards an agent may read.
    pub fn visible(&self, agent: AgentId) -> Vec<&str> {
        self.boards
            .iter()
            .filter(|(_, entry)| {
                entry
                    .access
                    .get(&agent)
                    .copied()
                    .unwrap_or(BoardAccess::None)
                    >= BoardAccess::Read
            })
            .map(|(name, _)| name.as_str())
            .collect()
    }
}

/// Extract `@name` tokens. Names may contain letters, digits, `-` and `_`.
pub fn parse_mention_names(text: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut rest = text;
    while let Some(index) = rest.find('@') {
        rest = &rest[index + 1..];
        let name: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        if !name.is_empty() {
            names.push(name.clone());
        }
        rest = &rest[name.len()..];
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registry() -> (BoardRegistry, AgentId, AgentId, AgentId) {
        let mut boards = BoardRegistry::default();
        boards.create("findings");
        let main = AgentId(0);
        let reader = AgentId(1);
        let blind = AgentId(2);
        boards
            .set_access("findings", main, BoardAccess::ReadWrite)
            .unwrap();
        boards
            .set_access("findings", reader, BoardAccess::Read)
            .unwrap();
        (boards, main, reader, blind)
    }

    #[test]
    fn mention_notification_respects_read_access() {
        let (mut boards, main, reader, blind) = registry();
        let names = HashMap::from([
            ("main".to_string(), main),
            ("reader".to_string(), reader),
            ("blind".to_string(), blind),
        ]);
        let notified = boards
            .post(
                "findings",
                main,
                "main",
                "@reader @blind please look",
                |name| names.get(name).copied(),
            )
            .expect("post");
        assert_eq!(notified, vec![reader]);

        let messages = boards.read("findings", reader, 0).expect("read");
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].mentions, vec![reader, blind]);
        assert!(boards.read("findings", blind, 0).is_err());
    }

    #[test]
    fn cursor_reads_only_new_messages() {
        let (mut boards, main, reader, _) = registry();
        boards
            .post("findings", main, "main", "first", |_| None)
            .unwrap();
        boards
            .post("findings", main, "main", "second", |_| None)
            .unwrap();
        let all = boards.read("findings", reader, 0).unwrap();
        assert_eq!(all.len(), 2);
        let new = boards.read("findings", reader, all[0].seq).unwrap();
        assert_eq!(new.len(), 1);
        assert_eq!(new[0].text, "second");
    }

    #[test]
    fn write_requires_readwrite_access() {
        let (mut boards, _, reader, _) = registry();
        assert!(boards
            .post("findings", reader, "reader", "hi", |_| None)
            .is_err());
    }

    #[test]
    fn parses_mentions() {
        assert_eq!(
            parse_mention_names("@amber-fox check @quick_otter2 and email a@b.com"),
            vec!["amber-fox", "quick_otter2", "b"]
        );
    }
}
