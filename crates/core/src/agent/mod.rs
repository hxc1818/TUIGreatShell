//! The agent loop: model calls, tool execution and the call_finish protocol.

use std::{collections::HashSet, sync::Arc, time::Duration};

use anyhow::Result;
use great_protocol::{ContentPart, Message, Role, ToolSpec};
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::mpsc;

use crate::{
    approval::{ApprovalDecision, ApprovalRequest, Approver},
    context,
    orchestrator::{task::TaskManager, wake::WakeEvent},
    prompts,
    provider::{openai::OpenAiCompatClient, ChatRequest, StreamEvent},
    session::{SessionEvent, SessionLog},
    tools::{self, todolist::TodoList, ToolContext, ToolOutput},
};

/// Maximum number of consecutive nudges before a turn is abandoned.
pub const MAX_NUDGES: usize = 3;

/// Default cap on model calls per turn.
pub const DEFAULT_MAX_STEPS: usize = 64;

/// Observable events emitted by the agent loop.
#[derive(Debug, Clone)]
pub enum AgentEvent {
    TextDelta(String),
    ReasoningDelta(String),
    ToolCall {
        name: String,
        arguments: Value,
    },
    ToolResult {
        name: String,
        output: ToolOutput,
    },
    Nudge,
    Finished {
        status: FinishStatus,
        summary: String,
    },
    Aborted {
        reason: String,
    },
}

/// How a turn ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FinishStatus {
    Done,
    Blocked,
    Failed,
}

/// Outcome of one turn.
#[derive(Debug, Clone)]
pub struct TurnOutcome {
    pub status: FinishStatus,
    pub summary: String,
}

/// Runtime options for an agent.
pub struct AgentOptions {
    pub model: String,
    pub max_steps: usize,
    pub approver: Arc<dyn Approver>,
}

/// A single agent instance with its own conversation.
pub struct Agent {
    client: OpenAiCompatClient,
    options: AgentOptions,
    tool_specs: Vec<ToolSpec>,
    tool_context: ToolContext,
    session: Option<SessionLog>,
    messages: Vec<Message>,
    context: context::ContextManager,
    todos: TodoList,
    tasks: TaskManager,
    wake_tx: mpsc::UnboundedSender<WakeEvent>,
    wake_rx: mpsc::UnboundedReceiver<WakeEvent>,
    pending_wakes: Vec<WakeEvent>,
    always_allowed: HashSet<String>,
}

impl Agent {
    pub fn new(
        client: OpenAiCompatClient,
        options: AgentOptions,
        tool_context: ToolContext,
        session: Option<SessionLog>,
        history: Vec<Message>,
    ) -> Self {
        let mut messages = Vec::with_capacity(history.len() + 1);
        messages.push(Message::system(prompts::SYSTEM));
        messages.extend(history);
        let (wake_tx, wake_rx) = mpsc::unbounded_channel();
        Self {
            client,
            options,
            tool_specs: tools::specs(),
            tool_context,
            session,
            messages,
            context: context::ContextManager::new(),
            todos: TodoList::default(),
            tasks: TaskManager::new(),
            wake_tx,
            wake_rx,
            pending_wakes: Vec::new(),
            always_allowed: HashSet::new(),
        }
    }

    /// The conversation so far.
    pub fn messages(&self) -> &[Message] {
        &self.messages
    }

    /// Run one user turn until `call_finish` or a hard stop.
    pub async fn run_turn<F>(&mut self, input: &str, mut on_event: F) -> Result<TurnOutcome>
    where
        F: FnMut(&AgentEvent),
    {
        self.push(Message::user(input));
        let mut nudges = 0usize;

        for _step in 0..self.options.max_steps {
            let pending = std::mem::take(&mut self.pending_wakes);
            for event in pending {
                self.push(Message::user(event.render()));
            }
            while let Ok(event) = self.wake_rx.try_recv() {
                self.push(Message::user(event.render()));
            }
            if context::messages_chars(&self.messages) > context::DEFAULT_PRUNE_AFTER_CHARS {
                self.context.prune(
                    &mut self.messages,
                    context::DEFAULT_KEEP_RECENT_TOOL_RESULTS,
                );
            }
            let request = ChatRequest {
                model: self.options.model.clone(),
                messages: self.messages.clone(),
                tools: self.tool_specs.clone(),
                temperature: None,
                max_tokens: None,
            };
            let turn = self
                .client
                .stream_chat(request, |event| match event {
                    StreamEvent::TextDelta(text) => on_event(&AgentEvent::TextDelta(text)),
                    StreamEvent::ReasoningDelta(text) => {
                        on_event(&AgentEvent::ReasoningDelta(text))
                    }
                    StreamEvent::ToolCallDelta { .. } | StreamEvent::Finished { .. } => {}
                })
                .await?;

            let mut parts = Vec::new();
            if !turn.text.is_empty() {
                parts.push(ContentPart::Text {
                    text: turn.text.clone(),
                });
            }
            for call in &turn.tool_calls {
                let arguments = serde_json::from_str(&call.arguments).unwrap_or(Value::Null);
                parts.push(ContentPart::ToolCall {
                    id: call.id.clone(),
                    name: call.name.clone(),
                    arguments,
                });
            }
            if !parts.is_empty() {
                self.push(Message::new(Role::Assistant, parts));
            }

            if turn.tool_calls.is_empty() {
                if let Ok(event) = self.wake_rx.try_recv() {
                    self.push(Message::user(event.render()));
                    nudges = 0;
                    continue;
                }
                if self.tasks.running_count().await > 0 {
                    let event = self.wake_rx.recv().await;
                    if let Some(event) = event {
                        self.push(Message::user(event.render()));
                        nudges = 0;
                        continue;
                    }
                }
                nudges += 1;
                if nudges > MAX_NUDGES {
                    let reason =
                        format!("model ended {MAX_NUDGES} times in a row without call_finish");
                    on_event(&AgentEvent::Aborted {
                        reason: reason.clone(),
                    });
                    return Ok(TurnOutcome {
                        status: FinishStatus::Failed,
                        summary: reason,
                    });
                }
                on_event(&AgentEvent::Nudge);
                self.push(Message::user(prompts::NUDGE_CALL_FINISH));
                continue;
            }

            nudges = 0;
            let mut results: Vec<ContentPart> = Vec::new();
            let mut outcome: Option<TurnOutcome> = None;

            for call in &turn.tool_calls {
                if let Some(outcome) = &outcome {
                    results.push(ContentPart::ToolResult {
                        call_id: call.id.clone(),
                        content: format!(
                            "skipped: the turn already ended with `{}`",
                            outcome.summary
                        ),
                        is_error: true,
                    });
                    continue;
                }

                if call.name == "call_finish" {
                    let arguments: Value =
                        serde_json::from_str(&call.arguments).unwrap_or(Value::Null);
                    let parsed: CallFinishArgs =
                        serde_json::from_value(arguments).unwrap_or_default();
                    let status = match parsed.status.as_deref() {
                        Some("blocked") => FinishStatus::Blocked,
                        Some("failed") => FinishStatus::Failed,
                        _ => FinishStatus::Done,
                    };
                    let summary = parsed
                        .summary
                        .unwrap_or_else(|| "task finished".to_string());
                    results.push(ContentPart::ToolResult {
                        call_id: call.id.clone(),
                        content: summary.clone(),
                        is_error: false,
                    });
                    on_event(&AgentEvent::Finished {
                        status,
                        summary: summary.clone(),
                    });
                    outcome = Some(TurnOutcome { status, summary });
                    continue;
                }

                if call.name == "reread" {
                    let arguments: Value =
                        serde_json::from_str(&call.arguments).unwrap_or(Value::Null);
                    let id = arguments
                        .get("id")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    let output = match self.context.restore(&mut self.messages, &id) {
                        Ok(chars) => ToolOutput::ok(format!(
                            "restored {id} ({chars} chars) at its original position"
                        )),
                        Err(error) => ToolOutput::error(format!("{error:#}")),
                    };
                    self.context.protect_result(&call.id);
                    results.push(ContentPart::ToolResult {
                        call_id: call.id.clone(),
                        content: output.content.clone(),
                        is_error: output.is_error,
                    });
                    on_event(&AgentEvent::ToolResult {
                        name: call.name.clone(),
                        output,
                    });
                    continue;
                }

                if call.name == "todolist" {
                    let arguments: Value =
                        serde_json::from_str(&call.arguments).unwrap_or(Value::Null);
                    let output = match self.todos.apply(&arguments) {
                        Ok(rendered) => ToolOutput::ok(rendered),
                        Err(error) => ToolOutput::error(format!("{error:#}")),
                    };
                    results.push(ContentPart::ToolResult {
                        call_id: call.id.clone(),
                        content: output.content.clone(),
                        is_error: output.is_error,
                    });
                    on_event(&AgentEvent::ToolResult {
                        name: call.name.clone(),
                        output,
                    });
                    continue;
                }

                if call.name == "task" {
                    let arguments: Value =
                        serde_json::from_str(&call.arguments).unwrap_or(Value::Null);
                    let output = self.handle_task_tool(&arguments).await;
                    results.push(ContentPart::ToolResult {
                        call_id: call.id.clone(),
                        content: output.content.clone(),
                        is_error: output.is_error,
                    });
                    on_event(&AgentEvent::ToolResult {
                        name: call.name.clone(),
                        output,
                    });
                    continue;
                }

                if call.name == "timer" {
                    let arguments: Value =
                        serde_json::from_str(&call.arguments).unwrap_or(Value::Null);
                    let output = self.handle_timer_tool(&arguments).await;
                    results.push(ContentPart::ToolResult {
                        call_id: call.id.clone(),
                        content: output.content.clone(),
                        is_error: output.is_error,
                    });
                    on_event(&AgentEvent::ToolResult {
                        name: call.name.clone(),
                        output,
                    });
                    continue;
                }

                let arguments: Value = match serde_json::from_str(&call.arguments) {
                    Ok(arguments) => arguments,
                    Err(error) => {
                        let output = ToolOutput::error(format!("invalid JSON arguments: {error}"));
                        results.push(ContentPart::ToolResult {
                            call_id: call.id.clone(),
                            content: output.content.clone(),
                            is_error: true,
                        });
                        on_event(&AgentEvent::ToolResult {
                            name: call.name.clone(),
                            output,
                        });
                        continue;
                    }
                };

                on_event(&AgentEvent::ToolCall {
                    name: call.name.clone(),
                    arguments: arguments.clone(),
                });
                let output = self.run_tool(&call.name, arguments).await;
                results.push(ContentPart::ToolResult {
                    call_id: call.id.clone(),
                    content: output.content.clone(),
                    is_error: output.is_error,
                });
                on_event(&AgentEvent::ToolResult {
                    name: call.name.clone(),
                    output,
                });
            }

            if !results.is_empty() {
                self.push(Message::new(Role::Tool, results));
            }
            if let Some(outcome) = outcome {
                return Ok(outcome);
            }
        }

        let reason = format!(
            "reached the {}-step limit without call_finish",
            self.options.max_steps
        );
        on_event(&AgentEvent::Aborted {
            reason: reason.clone(),
        });
        Ok(TurnOutcome {
            status: FinishStatus::Failed,
            summary: reason,
        })
    }

    async fn handle_task_tool(&mut self, args: &Value) -> ToolOutput {
        let op = args.get("op").and_then(Value::as_str).unwrap_or("list");
        match op {
            "start" => {
                let Some(command) = args.get("command").and_then(Value::as_str) else {
                    return ToolOutput::error("task start requires `command`");
                };
                let cwd = match args.get("cwd").and_then(Value::as_str) {
                    Some(cwd) => self.tool_context.resolve(cwd),
                    None => self.tool_context.cwd.clone(),
                };
                let timeout = args
                    .get("timeout_secs")
                    .and_then(Value::as_u64)
                    .map(Duration::from_secs);
                match self
                    .tasks
                    .start(command, &cwd, timeout, Some(self.wake_tx.clone()))
                {
                    Ok(id) => ToolOutput::ok(format!(
                        "started task {id}; you will be woken when it exits. Read its output with task {{\"op\":\"log\",\"id\":\"{id}\"}}."
                    )),
                    Err(error) => ToolOutput::error(format!("{error:#}")),
                }
            }
            "log" => {
                let Some(id) = args.get("id").and_then(Value::as_str) else {
                    return ToolOutput::error("task log requires `id`");
                };
                let lines = args.get("tail_lines").and_then(Value::as_u64).unwrap_or(50) as usize;
                match self.tasks.log(id, lines).await {
                    Ok(snapshot) => ToolOutput::ok(format!(
                        "task {} · {} · {}\n--- output (tail) ---\n{}",
                        snapshot.id, snapshot.status, snapshot.command, snapshot.output
                    )),
                    Err(error) => ToolOutput::error(format!("{error:#}")),
                }
            }
            "kill" => {
                let Some(id) = args.get("id").and_then(Value::as_str) else {
                    return ToolOutput::error("task kill requires `id`");
                };
                match self.tasks.kill(id).await {
                    Ok(()) => ToolOutput::ok(format!("killed task {id}")),
                    Err(error) => ToolOutput::error(format!("{error:#}")),
                }
            }
            "list" => {
                let tasks = self.tasks.list().await;
                if tasks.is_empty() {
                    return ToolOutput::ok("no tasks");
                }
                let mut out = String::new();
                for task in tasks {
                    out.push_str(&format!(
                        "{} · {} · {}\n",
                        task.id, task.status, task.command
                    ));
                }
                ToolOutput::ok(out)
            }
            other => ToolOutput::error(format!("unknown task op `{other}`")),
        }
    }

    async fn handle_timer_tool(&mut self, args: &Value) -> ToolOutput {
        let seconds = args
            .get("seconds")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            .min(86_400);
        let reason = args.get("reason").and_then(Value::as_str).unwrap_or("");
        if seconds == 0 {
            return ToolOutput::ok("timer: nothing to wait for");
        }

        let mut woken: Option<WakeEvent> = None;
        let expired = tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(seconds)) => true,
            event = self.wake_rx.recv() => {
                woken = event;
                false
            }
        };

        match woken {
            Some(event) => {
                let source = event.source();
                self.pending_wakes.push(event);
                ToolOutput::ok(format!(
                    "woken by {source} while waiting (reason: {reason})"
                ))
            }
            None if expired => {
                ToolOutput::ok(format!("timer expired after {seconds}s (reason: {reason})"))
            }
            None => ToolOutput::ok(format!("wait ended after {seconds}s (reason: {reason})")),
        }
    }

    async fn run_tool(&mut self, name: &str, arguments: Value) -> ToolOutput {
        if tools::needs_approval(name) && !self.always_allowed.contains(name) {
            let request = ApprovalRequest {
                tool: name.to_string(),
                arguments: arguments.clone(),
            };
            let decision = self.options.approver.decide(&request).await;
            match decision {
                ApprovalDecision::AllowOnce => {}
                ApprovalDecision::AllowAlways => {
                    self.always_allowed.insert(name.to_string());
                }
                ApprovalDecision::Deny => return ToolOutput::error("tool call denied by the user"),
            }
        }
        tools::execute(name, arguments, &self.tool_context).await
    }

    fn push(&mut self, message: Message) {
        if let Some(session) = &mut self.session {
            if let Err(error) = session.append(&SessionEvent::Message {
                message: message.clone(),
            }) {
                eprintln!("session log error: {error:#}");
            }
        }
        self.messages.push(message);
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
struct CallFinishArgs {
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    summary: Option<String>,
}
