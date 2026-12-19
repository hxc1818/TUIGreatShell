//! Context window management: deterministic pruning and in-place restore.

use std::collections::{HashMap, HashSet};

use anyhow::{bail, Result};
use great_protocol::{ContentPart, Message, Role};

/// Prune once the conversation exceeds this many characters (~50k tokens).
pub const DEFAULT_PRUNE_AFTER_CHARS: usize = 200_000;

/// Tool results kept intact at the end of the conversation.
pub const DEFAULT_KEEP_RECENT_TOOL_RESULTS: usize = 8;

/// Fallback context limit when the model window is unknown (~100k tokens).
pub const DEFAULT_CONTEXT_CHARS: usize = 400_000;

/// Start self-compaction after this many characters.
pub const DEFAULT_COMPACT_AFTER_CHARS: usize = 266_000;

/// Target size after a compaction.
pub const DEFAULT_COMPACT_TARGET_CHARS: usize = 133_000;

/// Recent messages kept verbatim across a compaction.
pub const DEFAULT_COMPACT_KEEP_MESSAGES: usize = 10;

/// Tool results kept during the post-compaction pruning pass.
pub const DEFAULT_COMPACT_KEEP_TOOL_RESULTS: usize = 4;

/// Tool results smaller than this are not worth pruning.
const MIN_PRUNE_CHARS: usize = 500;

/// One pruned tool result kept in memory.
#[derive(Debug, Clone)]
struct PrunedEntry {
    message: usize,
    part: usize,
    call_id: String,
    original: String,
}

/// Manages pruning of old tool outputs and their in-place restore.
#[derive(Debug, Default)]
pub struct ContextManager {
    next_id: u64,
    pruned: HashMap<String, PrunedEntry>,
    /// Tool call ids whose results are never pruned again.
    protected: HashSet<String>,
}

/// Summary of one pruning pass.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PruneReport {
    pub pruned: usize,
    pub chars_freed: usize,
}

impl ContextManager {
    pub fn new() -> Self {
        Self {
            next_id: 1,
            ..Self::default()
        }
    }

    /// Replace old tool results with stubs, keeping the most recent `keep_recent`.
    pub fn prune(&mut self, messages: &mut [Message], keep_recent: usize) -> PruneReport {
        let mut report = PruneReport::default();
        let mut locations: Vec<(usize, usize, String)> = Vec::new();
        for (message_index, message) in messages.iter().enumerate() {
            for (part_index, part) in message.parts.iter().enumerate() {
                if let ContentPart::ToolResult { call_id, .. } = part {
                    locations.push((message_index, part_index, call_id.clone()));
                }
            }
        }

        let skip = locations.len().saturating_sub(keep_recent);
        for (message_index, part_index, call_id) in locations.into_iter().take(skip) {
            if self.protected.contains(&call_id) {
                continue;
            }
            let ContentPart::ToolResult { content, .. } =
                &mut messages[message_index].parts[part_index]
            else {
                continue;
            };
            if content.starts_with("[pruned ") {
                continue;
            }
            let original_chars = content.chars().count();
            if original_chars < MIN_PRUNE_CHARS {
                continue;
            }
            let id = format!("#r{}", self.next_id);
            self.next_id += 1;
            let stub = format!(
                "[pruned {id} · {original_chars} chars · call {call_id}]\n\
                 Content pruned to save context. Call `reread` with {{\"id\":\"{id}\"}} to restore it in place.\n\
                 This is the output as of the original call; files may have changed since."
            );
            let original = std::mem::replace(content, stub);
            let stub_chars = content.chars().count();
            report.pruned += 1;
            report.chars_freed += original_chars.saturating_sub(stub_chars);
            self.pruned.insert(
                id,
                PrunedEntry {
                    message: message_index,
                    part: part_index,
                    call_id,
                    original,
                },
            );
        }
        report
    }

    /// Restore a pruned tool result in place. Returns the restored char count.
    ///
    /// Restored results stay protected from further pruning for the rest of
    /// the session; the budgeted self-compaction is responsible for reclaiming
    /// that space instead.
    pub fn restore(&mut self, messages: &mut [Message], id: &str) -> Result<usize> {
        let entry = self
            .pruned
            .remove(id)
            .ok_or_else(|| anyhow::anyhow!("unknown pruned id `{id}`"))?;
        let part = messages
            .get_mut(entry.message)
            .and_then(|message| message.parts.get_mut(entry.part))
            .ok_or_else(|| anyhow::anyhow!("pruned location for `{id}` no longer exists"))?;
        let ContentPart::ToolResult { content, .. } = part else {
            bail!("pruned location for `{id}` is no longer a tool result");
        };
        if !content.starts_with(&format!("[pruned {id} ")) {
            bail!("pruned location for `{id}` changed; refusing to overwrite");
        }
        let restored = entry.original.chars().count();
        *content = entry.original;
        self.protected.insert(entry.call_id);
        Ok(restored)
    }

    /// Never prune the result of this tool call (used for `reread` receipts).
    pub fn protect_result(&mut self, call_id: &str) {
        self.protected.insert(call_id.to_string());
    }

    /// Number of pruned entries still restorable.
    pub fn pruned_count(&self) -> usize {
        self.pruned.len()
    }
}

/// Rough size of a conversation in characters.
pub fn messages_chars(messages: &[Message]) -> usize {
    messages
        .iter()
        .map(|message| {
            message
                .parts
                .iter()
                .map(|part| match part {
                    ContentPart::Text { text } | ContentPart::Reasoning { text } => text.len(),
                    ContentPart::ToolCall {
                        name, arguments, ..
                    } => name.len() + arguments.to_string().len(),
                    ContentPart::ToolResult { content, .. } => content.len(),
                })
                .sum::<usize>()
        })
        .sum()
}

/// Character breakdown per category, used by the compaction prompt.
pub fn messages_breakdown(messages: &[Message]) -> String {
    let mut system = 0usize;
    let mut user = 0usize;
    let mut assistant = 0usize;
    let mut tool_calls = 0usize;
    let mut tool_results = 0usize;
    for message in messages {
        for part in &message.parts {
            let size = match part {
                ContentPart::Text { text } | ContentPart::Reasoning { text } => text.len(),
                ContentPart::ToolCall {
                    name, arguments, ..
                } => name.len() + arguments.to_string().len(),
                ContentPart::ToolResult { content, .. } => content.len(),
            };
            match part {
                ContentPart::ToolResult { .. } => tool_results += size,
                ContentPart::ToolCall { .. } => tool_calls += size,
                _ => match message.role {
                    Role::System => system += size,
                    Role::User => user += size,
                    Role::Assistant => assistant += size,
                    Role::Tool => tool_results += size,
                },
            }
        }
    }
    format!(
        "- system: {system} chars\n- user: {user} chars\n- assistant text: {assistant} chars\n- tool calls: {tool_calls} chars\n- tool results: {tool_results} chars"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use great_protocol::Role;

    fn tool_message(call_id: &str, content: &str) -> Message {
        Message::new(
            Role::Tool,
            vec![ContentPart::ToolResult {
                call_id: call_id.to_string(),
                content: content.to_string(),
                is_error: false,
            }],
        )
    }

    #[test]
    fn prunes_old_results_and_restores_in_place() {
        let big = "x".repeat(1000);
        let mut messages = vec![
            Message::user("do things"),
            tool_message("call_1", &big),
            tool_message("call_2", &big),
            tool_message("call_3", &big),
        ];
        let mut context = ContextManager::new();
        let report = context.prune(&mut messages, 1);
        assert_eq!(report.pruned, 2);
        assert!(report.chars_freed > 0);
        assert!(matches!(
            &messages[1].parts[0],
            ContentPart::ToolResult { content, .. } if content.starts_with("[pruned #r1 ")
        ));
        assert!(matches!(
            &messages[2].parts[0],
            ContentPart::ToolResult { content, .. } if content.starts_with("[pruned #r2 ")
        ));
        assert!(matches!(
            &messages[3].parts[0],
            ContentPart::ToolResult { content, .. } if content == &big
        ));

        let restored = context.restore(&mut messages, "#r1").expect("restore");
        assert_eq!(restored, 1000);
        assert!(matches!(
            &messages[1].parts[0],
            ContentPart::ToolResult { content, .. } if content == &big
        ));
    }

    #[test]
    fn second_prune_skips_stubs_and_protected_results() {
        let big = "y".repeat(1000);
        let mut messages = vec![
            tool_message("call_1", &big),
            tool_message("call_2", &big),
            tool_message("call_3", &big),
        ];
        let mut context = ContextManager::new();
        context.prune(&mut messages, 1);
        context.protect_result("call_3");
        let report = context.prune(&mut messages, 0);
        assert_eq!(report.pruned, 0);
        assert_eq!(context.pruned_count(), 2);
    }
}
