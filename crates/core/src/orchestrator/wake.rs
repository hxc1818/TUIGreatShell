//! Wake events delivered to an agent's event loop.

use super::AgentId;

/// Something that can wake a parked agent or interrupt a wait.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WakeEvent {
    TaskExited {
        id: String,
        code: Option<i32>,
        timed_out: bool,
        killed: bool,
    },
    TimerExpired {
        id: u64,
    },
    SubagentFinished {
        agent: AgentId,
        name: String,
        status: String,
        summary: String,
    },
    BoardMention {
        board: String,
        from: String,
        message: String,
    },
    ParentMessage {
        from: String,
        message: String,
    },
    UserMessage {
        text: String,
    },
}

impl WakeEvent {
    /// Short source label used when reporting what woke an agent.
    pub fn source(&self) -> &'static str {
        match self {
            WakeEvent::TaskExited { .. } => "task",
            WakeEvent::TimerExpired { .. } => "timer",
            WakeEvent::SubagentFinished { .. } => "subagent",
            WakeEvent::BoardMention { .. } => "board",
            WakeEvent::ParentMessage { .. } => "parent",
            WakeEvent::UserMessage { .. } => "user",
        }
    }

    /// Render the event as a compact context message.
    pub fn render(&self) -> String {
        match self {
            WakeEvent::TaskExited {
                id,
                code,
                timed_out,
                killed,
            } => {
                let code = code
                    .map(|code| code.to_string())
                    .unwrap_or_else(|| "unknown".to_string());
                format!(
                    "<wake source=\"task\" id=\"{id}\" code=\"{code}\" timed_out=\"{timed_out}\" killed=\"{killed}\">\nThe background task finished. Read its output with task log id={id}.\n</wake>"
                )
            }
            WakeEvent::TimerExpired { id } => {
                format!("<wake source=\"timer\" id=\"{id}\">Timer {id} expired.</wake>")
            }
            WakeEvent::SubagentFinished {
                agent,
                name,
                status,
                summary,
            } => format!(
                "<wake source=\"subagent\" agent=\"{agent}\" name=\"{name}\" status=\"{status}\">\n{summary}\n</wake>"
            ),
            WakeEvent::BoardMention {
                board,
                from,
                message,
            } => format!(
                "<board name=\"{board}\" from=\"{from}\" mention=\"true\">\n{message}\n</board>"
            ),
            WakeEvent::ParentMessage { from, message } => {
                format!("<parent from=\"{from}\">\n{message}\n</parent>")
            }
            WakeEvent::UserMessage { text } => text.clone(),
        }
    }
}
