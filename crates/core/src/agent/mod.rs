//! The agent loop: model calls, tool execution and the call_finish protocol.

use std::{collections::HashSet, sync::Arc, time::Duration};

use anyhow::Result;
use great_protocol::{ContentPart, Message, Role, ToolSpec};
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::mpsc;

use crate::{
    approval::{ApprovalDecision, ApprovalRequest, Approver},
    asker::Asker,
    context,
    orchestrator::{
        board::BoardAccess,
        swarm::{AgentStatus, Swarm},
        task::TaskManager,
        wake::WakeEvent,
        AgentId,
    },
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
    Compaction {
        before_chars: usize,
        after_chars: usize,
    },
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
    pub asker: Arc<dyn Asker>,
    /// Model context window in tokens, when known.
    pub context_tokens: Option<u64>,
}

/// Who an agent is inside a swarm.
#[derive(Clone)]
pub struct AgentIdentity {
    pub swarm: Arc<Swarm>,
    pub id: AgentId,
    pub name: String,
    pub parent: Option<AgentId>,
    pub depth: usize,
    pub deny: HashSet<String>,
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
    step_count: usize,
    last_compaction_step: Option<usize>,
    identity: Option<AgentIdentity>,
    always_allowed: HashSet<String>,
    auto_approve: bool,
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
            step_count: 0,
            last_compaction_step: None,
            identity: None,
            always_allowed: HashSet::new(),
            auto_approve: false,
        }
    }

    /// The conversation so far.
    pub fn messages(&self) -> &[Message] {
        &self.messages
    }

    /// Join a swarm as the root agent (L0).
    pub fn attach(&mut self, swarm: Arc<Swarm>) {
        let registration = swarm.register(None, self.wake_tx.clone(), 0);
        self.identity = Some(AgentIdentity {
            swarm,
            id: registration.id,
            name: registration.name,
            parent: None,
            depth: 0,
            deny: HashSet::new(),
        });
    }

    /// Join a swarm as a child of `parent`.
    pub fn attach_child(
        &mut self,
        swarm: Arc<Swarm>,
        parent: AgentId,
        depth: usize,
        deny: HashSet<String>,
    ) {
        let registration = swarm.register(Some(parent), self.wake_tx.clone(), depth);
        self.identity = Some(AgentIdentity {
            swarm,
            id: registration.id,
            name: registration.name,
            parent: Some(parent),
            depth,
            deny,
        });
    }

    /// Attach a session log after construction.
    pub fn set_session(&mut self, session: SessionLog) {
        self.session = Some(session);
    }

    /// Switch the model used for subsequent requests.
    pub fn set_model(&mut self, model: impl Into<String>) {
        self.options.model = model.into();
    }

    /// Switch to another provider client and model.
    pub fn set_provider(&mut self, client: OpenAiCompatClient, model: String) {
        self.client = client;
        self.options.model = model;
    }

    /// Update the context window used for compaction decisions.
    pub fn set_context_tokens(&mut self, tokens: Option<u64>) {
        self.options.context_tokens = tokens;
    }

    /// Update the Jina API key used by the fetch and websearch tools.
    pub fn set_jina_key(&mut self, key: Option<String>) {
        self.tool_context.jina_api_key = key.filter(|key| !key.is_empty());
    }

    /// The model currently in use.
    pub fn model(&self) -> &str {
        &self.options.model
    }

    /// Replace the conversation with `history`, keeping the system prompt.
    pub fn replace_history(&mut self, history: Vec<Message>) {
        self.messages.truncate(1);
        self.messages.extend(history);
        self.context = context::ContextManager::new();
    }

    /// Start a fresh conversation, optionally with a new session log.
    pub fn reset(&mut self, session: Option<SessionLog>) {
        self.messages.truncate(1);
        self.context = context::ContextManager::new();
        self.todos = TodoList::default();
        self.session = session;
    }

    /// Skip approval prompts for tools that normally ask.
    pub fn set_auto_approve(&mut self, enabled: bool) {
        self.auto_approve = enabled;
    }

    /// Run one user turn until `call_finish` or a hard stop.
    pub async fn run_turn<F>(&mut self, input: &str, mut on_event: F) -> Result<TurnOutcome>
    where
        F: FnMut(&AgentEvent),
    {
        self.push(Message::user(input));
        let mut nudges = 0usize;

        for _step in 0..self.options.max_steps {
            self.step_count += 1;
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
            self.compact(&mut on_event).await?;
            let tool_specs: Vec<ToolSpec> = match &self.identity {
                Some(identity) => self
                    .tool_specs
                    .iter()
                    .filter(|spec| !identity.deny.contains(&spec.name))
                    .cloned()
                    .collect(),
                None => self.tool_specs.clone(),
            };
            let request = ChatRequest {
                model: self.options.model.clone(),
                messages: self.messages.clone(),
                tools: tool_specs,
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
                if let Some(identity) = &self.identity {
                    if identity.deny.contains(&call.name) {
                        results.push(ContentPart::ToolResult {
                            call_id: call.id.clone(),
                            content: format!("tool `{}` is not available to this agent", call.name),
                            is_error: true,
                        });
                        continue;
                    }
                }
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

                if call.name == "askuser" {
                    let arguments: Value =
                        serde_json::from_str(&call.arguments).unwrap_or(Value::Null);
                    let output = self.handle_askuser_tool(&arguments).await;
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

                if call.name == "board" {
                    let arguments: Value =
                        serde_json::from_str(&call.arguments).unwrap_or(Value::Null);
                    let output = self.handle_board_tool(&arguments);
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

                if call.name == "subagent" {
                    let arguments: Value =
                        serde_json::from_str(&call.arguments).unwrap_or(Value::Null);
                    let output = self.handle_subagent_tool(&arguments);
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

    fn handle_board_tool(&self, args: &Value) -> ToolOutput {
        let Some(identity) = self.identity.as_ref() else {
            return ToolOutput::error("agent is not attached to a swarm");
        };
        let board = args.get("board").and_then(Value::as_str);
        let op = args.get("op").and_then(Value::as_str).unwrap_or("read");
        match op {
            "create" => {
                let Some(board) = board else {
                    return ToolOutput::error("board create requires `board`");
                };
                match identity.swarm.create_board(board, identity.id) {
                    Ok(()) => {
                        ToolOutput::ok(format!("board `{board}` created; you have rw access"))
                    }
                    Err(error) => ToolOutput::error(format!("{error:#}")),
                }
            }
            "post" => {
                let (Some(board), Some(message)) =
                    (board, args.get("message").and_then(Value::as_str))
                else {
                    return ToolOutput::error("board post requires `board` and `message`");
                };
                match identity
                    .swarm
                    .board_post(board, identity.id, &identity.name, message)
                {
                    Ok(notified) => {
                        for agent in notified {
                            identity.swarm.send(
                                agent,
                                WakeEvent::BoardMention {
                                    board: board.to_string(),
                                    from: identity.name.clone(),
                                    message: message.to_string(),
                                },
                            );
                        }
                        ToolOutput::ok(format!("posted to `{board}`"))
                    }
                    Err(error) => ToolOutput::error(format!("{error:#}")),
                }
            }
            "read" => {
                let Some(board) = board else {
                    return ToolOutput::error("board read requires `board`");
                };
                let since = args.get("since").and_then(Value::as_u64).unwrap_or(0);
                match identity.swarm.board_read(board, identity.id, since) {
                    Ok(messages) => {
                        if messages.is_empty() {
                            return ToolOutput::ok("(no new messages)");
                        }
                        let mut out = String::new();
                        for message in messages {
                            out.push_str(&format!(
                                "#{} {}: {}\n",
                                message.seq, message.from_name, message.text
                            ));
                        }
                        ToolOutput::ok(out)
                    }
                    Err(error) => ToolOutput::error(format!("{error:#}")),
                }
            }
            "list" => {
                let boards = identity.swarm.board_visible(identity.id);
                if boards.is_empty() {
                    ToolOutput::ok("no boards")
                } else {
                    ToolOutput::ok(boards.join("\n"))
                }
            }
            other => ToolOutput::error(format!("unknown board op `{other}`")),
        }
    }

    fn handle_subagent_tool(&self, args: &Value) -> ToolOutput {
        let Some(identity) = self.identity.as_ref() else {
            return ToolOutput::error("agent is not attached to a swarm");
        };
        let op = args.get("op").and_then(Value::as_str).unwrap_or("list");
        match op {
            "spawn" => {
                if identity.depth + 1 > identity.swarm.max_depth() {
                    return ToolOutput::error(format!(
                        "maximum subagent depth {} reached",
                        identity.swarm.max_depth()
                    ));
                }
                let Some(prompt) = args.get("prompt").and_then(Value::as_str) else {
                    return ToolOutput::error("subagent spawn requires `prompt`");
                };
                let mut deny = identity.deny.clone();
                if let Some(extra) = args.get("deny").and_then(Value::as_array) {
                    for tool in extra.iter().filter_map(Value::as_str) {
                        deny.insert(tool.to_string());
                    }
                }
                let model = args
                    .get("model")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .unwrap_or_else(|| self.options.model.clone());

                let mut child = Agent::new(
                    self.client.clone(),
                    AgentOptions {
                        model,
                        max_steps: self.options.max_steps,
                        approver: self.options.approver.clone(),
                        asker: self.options.asker.clone(),
                        context_tokens: self.options.context_tokens,
                    },
                    self.tool_context.clone(),
                    None,
                    Vec::new(),
                );
                child.attach_child(
                    identity.swarm.clone(),
                    identity.id,
                    identity.depth + 1,
                    deny,
                );
                let (child_id, child_name) = match &child.identity {
                    Some(child) => (child.id, child.name.clone()),
                    None => return ToolOutput::error("failed to attach the subagent"),
                };

                if let Some(boards) = args.get("boards").and_then(Value::as_object) {
                    for (board, access) in boards {
                        let access = match access.as_str() {
                            Some("rw") => BoardAccess::ReadWrite,
                            Some("read") => BoardAccess::Read,
                            _ => BoardAccess::None,
                        };
                        let _ = identity.swarm.create_board(board, identity.id);
                        let _ = identity.swarm.set_board_access(board, child_id, access);
                    }
                }

                let brief = match self.subagent_brief(prompt, &child_name, args.get("context")) {
                    Ok(brief) => brief,
                    Err(error) => return ToolOutput::error(format!("{error:#}")),
                };
                if let Some(session) = self.child_session(child_id) {
                    child.set_session(session);
                }

                let swarm = identity.swarm.clone();
                let parent_id = identity.id;
                let wake_name = child_name.clone();
                let handle = tokio::spawn(async move {
                    let mut child = child;
                    let outcome = child.run_turn(&brief, |_| {}).await;
                    let (status, summary) = match outcome {
                        Ok(outcome) => {
                            let status = match outcome.status {
                                FinishStatus::Done => "done",
                                FinishStatus::Blocked => "blocked",
                                FinishStatus::Failed => "failed",
                            };
                            (status.to_string(), outcome.summary)
                        }
                        Err(error) => ("failed".to_string(), format!("{error:#}")),
                    };
                    let agent_status = if status == "done" {
                        AgentStatus::Finished
                    } else {
                        AgentStatus::Abnormal
                    };
                    swarm.set_status(child_id, agent_status);
                    if let Some(wake) = swarm.sender(parent_id) {
                        let _ = wake.send(WakeEvent::SubagentFinished {
                            agent: child_id,
                            name: wake_name,
                            status,
                            summary,
                        });
                    }
                });
                identity.swarm.set_handle(child_id, handle);
                ToolOutput::ok(format!(
                    "spawned subagent {child_name} ({child_id}); you will be woken when it finishes"
                ))
            }
            "list" => {
                let lines = identity.swarm.describe_children(identity.id);
                if lines.is_empty() {
                    ToolOutput::ok("no subagents")
                } else {
                    ToolOutput::ok(lines.join("\n"))
                }
            }
            "status" => {
                let Some(id) = args
                    .get("id")
                    .and_then(Value::as_str)
                    .and_then(AgentId::parse)
                else {
                    return ToolOutput::error(
                        "subagent status requires `id` (for example agent:3)",
                    );
                };
                match identity.swarm.describe(id) {
                    Some(text) => ToolOutput::ok(text),
                    None => ToolOutput::error(format!("unknown agent {id}")),
                }
            }
            "cancel" => {
                let Some(id) = args
                    .get("id")
                    .and_then(Value::as_str)
                    .and_then(AgentId::parse)
                else {
                    return ToolOutput::error("subagent cancel requires `id`");
                };
                if identity.swarm.cancel(id) {
                    ToolOutput::ok(format!("cancelled {id}"))
                } else {
                    ToolOutput::error(format!("could not cancel {id}"))
                }
            }
            other => ToolOutput::error(format!("unknown subagent op `{other}`")),
        }
    }

    fn subagent_brief(
        &self,
        prompt: &str,
        child_name: &str,
        context: Option<&Value>,
    ) -> Result<String> {
        let mut injected = String::new();
        if let Some(context) = context {
            if let Some(brief) = context.get("brief").and_then(Value::as_str) {
                injected.push_str(&format!("\n### Brief\n{brief}\n"));
            }
            if let Some(files) = context.get("files").and_then(Value::as_array) {
                for file in files {
                    let Some(path) = file.get("path").and_then(Value::as_str) else {
                        continue;
                    };
                    let resolved = self.tool_context.resolve(path);
                    let content = std::fs::read_to_string(&resolved)
                        .unwrap_or_else(|error| format!("<could not read: {error}>"));
                    injected.push_str(&format!("\n### File: {path}\n```\n{content}\n```\n"));
                }
            }
            if let Some(snippets) = context.get("snippets").and_then(Value::as_array) {
                for snippet in snippets {
                    let label = snippet
                        .get("label")
                        .and_then(Value::as_str)
                        .unwrap_or("snippet");
                    let text = snippet
                        .get("text")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    injected.push_str(&format!("\n### {label}\n```\n{text}\n```\n"));
                }
            }
        }
        let parent = self
            .identity
            .as_ref()
            .map(|identity| identity.name.as_str())
            .unwrap_or("main");
        Ok(prompts::SUBAGENT_BRIEF
            .replace("{{NAME}}", child_name)
            .replace("{{PARENT}}", parent)
            .replace("{{PROMPT}}", prompt)
            .replace(
                "{{CONTEXT}}",
                if injected.is_empty() {
                    "(none)"
                } else {
                    injected.as_str()
                },
            ))
    }

    fn child_session(&self, child: AgentId) -> Option<SessionLog> {
        let session = self.session.as_ref()?;
        let path = session.path();
        let dir = path.parent()?.to_path_buf();
        let stem = path.file_stem()?.to_str()?;
        SessionLog::create(&dir, &format!("{stem}-sub-{}", child.0)).ok()
    }

    /// Budgeted self-compaction: the model rewrites the older conversation as a handoff note.
    async fn compact<F>(&mut self, on_event: &mut F) -> Result<()>
    where
        F: FnMut(&AgentEvent),
    {
        let before = context::messages_chars(&self.messages);
        let (limit, trigger, mut target) = self.context_budget();
        if before < trigger {
            return Ok(());
        }
        let regrowing = self
            .last_compaction_step
            .map(|step| self.step_count.saturating_sub(step) < 4)
            .unwrap_or(false);
        if regrowing {
            target /= 2;
            self.push(Message::user(prompts::GROWTH_WARNING));
        }

        let breakdown = context::messages_breakdown(&self.messages);
        let instruction = prompts::COMPACTION
            .replace("{{TARGET_TOKENS}}", &(target / 4).to_string())
            .replace("{{CURRENT_TOKENS}}", &(before / 4).to_string())
            .replace(
                "{{MIN_REDUCTION}}",
                &(before.saturating_sub(target) / 4).to_string(),
            )
            .replace("{{BREAKDOWN}}", &breakdown);

        let mut request_messages = self.messages.clone();
        request_messages.push(Message::user(instruction));
        let request = ChatRequest {
            model: self.options.model.clone(),
            messages: request_messages,
            tools: Vec::new(),
            temperature: None,
            max_tokens: None,
        };
        let turn = self.client.stream_chat(request, |_| {}).await?;
        let checkpoint = turn.text.trim().to_string();
        if checkpoint.is_empty() {
            return Ok(());
        }

        let keep = context::DEFAULT_COMPACT_KEEP_MESSAGES;
        let start = self.messages.len().saturating_sub(keep);
        let mut recent: Vec<Message> = self.messages[start..].to_vec();
        while recent
            .first()
            .is_some_and(|message| message.role == Role::Tool)
        {
            recent.remove(0);
        }

        let mut rebuilt = Vec::with_capacity(recent.len() + 2);
        rebuilt.push(Message::system(prompts::SYSTEM));
        rebuilt.push(Message::user(format!(
            "<context_checkpoint>\n{checkpoint}\n</context_checkpoint>\nThe older conversation was compacted. Verify files on disk before editing; re-read exact regions when unsure."
        )));
        rebuilt.extend(recent);
        self.messages = rebuilt;

        if context::messages_chars(&self.messages) > target {
            self.context.prune(
                &mut self.messages,
                context::DEFAULT_COMPACT_KEEP_TOOL_RESULTS,
            );
        }

        let after = context::messages_chars(&self.messages);
        if let Some(session) = &mut self.session {
            let _ = session.append(&SessionEvent::Note {
                text: format!("context compacted from {before} to {after} chars (limit {limit})"),
            });
        }
        on_event(&AgentEvent::Compaction {
            before_chars: before,
            after_chars: after,
        });
        self.last_compaction_step = Some(self.step_count);
        Ok(())
    }

    /// (context limit, compaction trigger, target) in characters.
    fn context_budget(&self) -> (usize, usize, usize) {
        match self.options.context_tokens {
            Some(tokens) if tokens > 0 => {
                let limit = (tokens as usize).saturating_mul(2);
                (limit, limit / 2, limit / 4)
            }
            _ => (
                context::DEFAULT_CONTEXT_CHARS,
                context::DEFAULT_COMPACT_AFTER_CHARS,
                context::DEFAULT_COMPACT_TARGET_CHARS,
            ),
        }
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

    async fn handle_askuser_tool(&self, args: &Value) -> ToolOutput {
        let request = match tools::askuser::request(args) {
            Ok(request) => request,
            Err(error) => return ToolOutput::error(format!("{error:#}")),
        };
        match self.options.asker.ask(&request).await {
            Some(answer) => ToolOutput::ok(answer),
            None => ToolOutput::ok("the user did not answer"),
        }
    }

    async fn run_tool(&mut self, name: &str, arguments: Value) -> ToolOutput {
        if tools::needs_approval(name) && !self.always_allowed.contains(name) && !self.auto_approve
        {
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
