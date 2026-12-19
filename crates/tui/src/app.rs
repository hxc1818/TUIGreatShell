//! Application state for the GreatShell TUI.

use std::{ops::Range, path::Path};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use great_core::{
    agent::{AgentEvent, FinishStatus},
    approval::{ApprovalDecision, ApprovalRequest},
    tools::ToolOutput,
};
use tokio::sync::{mpsc, oneshot};

use crate::{input::Input, wrap::wrap};

/// Messages sent from the UI to the agent task.
#[derive(Debug)]
pub enum UiCommand {
    Submit(String),
    Quit,
}

/// Messages sent from the agent task (or the approver) to the UI.
pub enum UiEvent {
    Agent(AgentEvent),
    TurnDone {
        status: FinishStatus,
        summary: String,
    },
    TurnFailed {
        message: String,
    },
    Approval {
        request: ApprovalRequest,
        reply: oneshot::Sender<ApprovalDecision>,
    },
    Status(String),
}

/// How a transcript block is styled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockKind {
    User,
    Assistant,
    Reasoning,
    ToolCall,
    ToolResult,
    ToolError,
    Nudge,
    Compaction,
    Finished,
    Aborted,
    Error,
    Separator,
}

/// One logical transcript entry; wrapped lines are cached per block.
pub struct Block {
    pub kind: BlockKind,
    text: String,
    streaming: bool,
    cache: Option<WrapCache>,
}

struct WrapCache {
    width: u16,
    lines: Vec<String>,
}

impl Block {
    fn new(kind: BlockKind, text: impl Into<String>) -> Self {
        Self {
            kind,
            text: text.into(),
            streaming: false,
            cache: None,
        }
    }

    fn streaming(kind: BlockKind, text: impl Into<String>) -> Self {
        Self {
            kind,
            text: text.into(),
            streaming: true,
            cache: None,
        }
    }

    fn append(&mut self, text: &str) {
        self.text.push_str(text);
        self.cache = None;
    }

    /// Re-wrap the block only when the width changed or the text grew.
    pub fn ensure_wrapped(&mut self, width: u16) {
        let stale = match &self.cache {
            Some(cache) => cache.width != width,
            None => true,
        };
        if stale {
            self.cache = Some(WrapCache {
                width,
                lines: wrap(&self.text, width as usize),
            });
        }
    }

    pub fn lines(&self) -> &[String] {
        match &self.cache {
            Some(cache) => &cache.lines,
            None => &[],
        }
    }
}

/// One visible transcript line, borrowed from a block's wrap cache.
pub struct VisibleLine<'a> {
    pub kind: BlockKind,
    pub text: &'a str,
    pub first: bool,
}

/// Ordered transcript with scrolling state.
pub struct Transcript {
    blocks: Vec<Block>,
    follow: bool,
    scroll_top: Option<usize>,
    last_start: usize,
    total: usize,
    view_height: usize,
}

impl Default for Transcript {
    fn default() -> Self {
        Self {
            blocks: Vec::new(),
            follow: true,
            scroll_top: None,
            last_start: 0,
            total: 0,
            view_height: 1,
        }
    }
}

impl Transcript {
    pub fn new() -> Self {
        Self::default()
    }

    fn close_streaming(&mut self) {
        if let Some(last) = self.blocks.last_mut() {
            last.streaming = false;
        }
    }

    fn push_block(&mut self, kind: BlockKind, text: impl Into<String>) {
        self.close_streaming();
        self.blocks.push(Block::new(kind, text));
    }

    fn push_stream(&mut self, kind: BlockKind, text: &str) {
        let extend = matches!(
            self.blocks.last(),
            Some(last) if last.streaming && last.kind == kind
        );
        if extend {
            if let Some(last) = self.blocks.last_mut() {
                last.append(text);
            }
        } else {
            self.close_streaming();
            self.blocks.push(Block::streaming(kind, text));
        }
    }

    /// Wrap every block and recompute the total line count.
    pub fn ensure_wrapped(&mut self, width: u16) {
        for block in &mut self.blocks {
            block.ensure_wrapped(width);
        }
        let mut total = 0usize;
        for (index, block) in self.blocks.iter().enumerate() {
            if index > 0 {
                total += 1;
            }
            total += block.lines().len();
        }
        self.total = total;
    }

    pub fn total_lines(&self) -> usize {
        self.total
    }

    /// Clamp the scroll state to the current content and return the visible range.
    pub fn visible_range(&mut self, view_height: usize) -> Range<usize> {
        self.view_height = view_height.max(1);
        if self.total == 0 {
            self.last_start = 0;
            return 0..0;
        }
        let start = if self.follow {
            self.total.saturating_sub(self.view_height)
        } else {
            self.scroll_top
                .unwrap_or(0)
                .min(self.total.saturating_sub(1))
        };
        let end = (start + self.view_height).min(self.total);
        self.last_start = start;
        start..end
    }

    pub fn page_up(&mut self) {
        self.follow = false;
        let page = self.view_height.max(1);
        let top = self.last_start.saturating_sub(page);
        self.scroll_top = Some(top);
        self.last_start = top;
    }

    pub fn page_down(&mut self) {
        if self.follow {
            return;
        }
        let page = self.view_height.max(1);
        let next = self.last_start + page;
        if next + self.view_height >= self.total {
            self.follow = true;
            self.scroll_top = None;
            self.last_start = self.total.saturating_sub(self.view_height);
        } else {
            self.scroll_top = Some(next);
            self.last_start = next;
        }
    }

    pub fn scroll_home(&mut self) {
        self.follow = false;
        self.scroll_top = Some(0);
    }

    pub fn scroll_end(&mut self) {
        self.follow = true;
        self.scroll_top = None;
    }

    pub fn follow_tail(&mut self) {
        self.follow = true;
        self.scroll_top = None;
    }

    pub fn is_following(&self) -> bool {
        self.follow
    }

    /// Collect the lines in `start..end`, with block separators.
    pub fn visible(&self, start: usize, end: usize) -> Vec<VisibleLine<'_>> {
        let mut out = Vec::new();
        let mut offset = 0usize;
        for (index, block) in self.blocks.iter().enumerate() {
            let lines = block.lines();
            for (line_index, line) in lines.iter().enumerate() {
                let absolute = offset + line_index;
                if absolute >= end {
                    return out;
                }
                if absolute >= start {
                    out.push(VisibleLine {
                        kind: block.kind,
                        text: line.as_str(),
                        first: line_index == 0,
                    });
                }
            }
            offset += lines.len();
            if index + 1 < self.blocks.len() {
                if offset >= end {
                    return out;
                }
                if offset >= start {
                    out.push(VisibleLine {
                        kind: BlockKind::Separator,
                        text: "",
                        first: true,
                    });
                }
                offset += 1;
            }
        }
        out
    }
}

/// Keyboard focus in the interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Input,
    Transcript,
}

/// An approval request waiting for a key press.
pub struct PendingApproval {
    pub tool: String,
    pub arguments: String,
    reply: oneshot::Sender<ApprovalDecision>,
}

/// All UI state.
pub struct App {
    pub provider: String,
    pub model: String,
    pub session_label: String,
    pub transcript: Transcript,
    pub input: Input,
    pub focus: Focus,
    pub running: bool,
    pub status: String,
    pub should_quit: bool,
    pub dirty: bool,
    pub approval: Option<PendingApproval>,
    pub todos: Vec<String>,
    pub task_hints: Vec<String>,
}

impl App {
    pub fn new(provider: String, model: String, session_label: String) -> Self {
        let session_label = Path::new(&session_label)
            .file_name()
            .and_then(|name| name.to_str())
            .map(str::to_string)
            .unwrap_or(session_label);
        Self {
            provider,
            model,
            session_label,
            transcript: Transcript::new(),
            input: Input::new(),
            focus: Focus::Input,
            running: false,
            status: "ready".to_string(),
            should_quit: false,
            dirty: true,
            approval: None,
            todos: Vec::new(),
            task_hints: Vec::new(),
        }
    }

    /// Handle one message from the agent task or the approver.
    pub fn on_ui_event(&mut self, event: UiEvent) {
        self.dirty = true;
        match event {
            UiEvent::Agent(event) => self.on_agent_event(event),
            UiEvent::TurnDone { status, summary } => {
                self.running = false;
                self.transcript.close_streaming();
                let label = match status {
                    FinishStatus::Done => "done",
                    FinishStatus::Blocked => "blocked",
                    FinishStatus::Failed => "failed",
                };
                self.status = format!("turn {label}: {summary}");
            }
            UiEvent::TurnFailed { message } => {
                self.running = false;
                self.transcript.close_streaming();
                self.transcript
                    .push_block(BlockKind::Error, format!("turn failed: {message}"));
                self.status = "turn failed".to_string();
            }
            UiEvent::Approval { request, reply } => {
                self.approval = Some(PendingApproval {
                    tool: request.tool,
                    arguments: pretty_arguments(&request.arguments),
                    reply,
                });
                self.status = "waiting for approval".to_string();
            }
            UiEvent::Status(text) => self.status = text,
        }
    }

    fn on_agent_event(&mut self, event: AgentEvent) {
        match event {
            AgentEvent::TextDelta(text) => self.transcript.push_stream(BlockKind::Assistant, &text),
            AgentEvent::ReasoningDelta(text) => {
                self.transcript.push_stream(BlockKind::Reasoning, &text)
            }
            AgentEvent::ToolCall { name, arguments } => {
                let rendered = format!("{name} {}", truncate(&arguments.to_string(), 400));
                self.transcript.push_block(BlockKind::ToolCall, rendered);
            }
            AgentEvent::ToolResult { name, output } => self.on_tool_result(&name, output),
            AgentEvent::Nudge => self.transcript.push_block(
                BlockKind::Nudge,
                "the model did not call finish; asking it to continue",
            ),
            AgentEvent::Compaction {
                before_chars,
                after_chars,
            } => self.transcript.push_block(
                BlockKind::Compaction,
                format!("context compacted: {before_chars} -> {after_chars} chars"),
            ),
            AgentEvent::Finished { status, summary } => {
                let label = match status {
                    FinishStatus::Done => "done",
                    FinishStatus::Blocked => "blocked",
                    FinishStatus::Failed => "failed",
                };
                self.transcript
                    .push_block(BlockKind::Finished, format!("{label}: {summary}"));
            }
            AgentEvent::Aborted { reason } => {
                self.transcript.push_block(BlockKind::Aborted, reason)
            }
        }
    }

    fn on_tool_result(&mut self, name: &str, output: ToolOutput) {
        match name {
            "todolist" => {
                self.todos = output
                    .content
                    .lines()
                    .map(str::trim)
                    .filter(|line| !line.is_empty())
                    .map(str::to_string)
                    .collect();
            }
            "task" => {
                for line in output
                    .content
                    .lines()
                    .map(str::trim)
                    .filter(|line| !line.is_empty())
                {
                    let line = truncate(line, 100);
                    if !self.task_hints.contains(&line) {
                        self.task_hints.push(line);
                    }
                }
                let excess = self.task_hints.len().saturating_sub(6);
                self.task_hints.drain(..excess);
            }
            _ => {}
        }
        let kind = if output.is_error {
            BlockKind::ToolError
        } else {
            BlockKind::ToolResult
        };
        let content = truncate(&output.content, 4000);
        self.transcript
            .push_block(kind, format!("{name}: {content}"));
    }

    /// Handle one crossterm event.
    pub fn on_terminal_event(&mut self, event: Event, commands: &mpsc::Sender<UiCommand>) {
        self.dirty = true;
        match event {
            Event::Key(key) if key.kind != KeyEventKind::Release => self.on_key(key, commands),
            Event::Paste(text) => {
                if self.approval.is_none() {
                    let text = text.replace("\r\n", "\n").replace('\r', "\n");
                    self.input.insert_str(&text);
                    self.focus = Focus::Input;
                }
            }
            Event::Resize(_, _) => {}
            _ => {}
        }
    }

    fn on_key(&mut self, key: KeyEvent, commands: &mpsc::Sender<UiCommand>) {
        let control = key.modifiers.contains(KeyModifiers::CONTROL);

        if control && matches!(key.code, KeyCode::Char('c')) {
            self.should_quit = true;
            return;
        }

        // An approval modal takes every other key.
        if self.approval.is_some() {
            match key.code {
                KeyCode::Char('y') | KeyCode::Char('Y') => {
                    self.resolve_approval(ApprovalDecision::AllowOnce)
                }
                KeyCode::Char('a') | KeyCode::Char('A') => {
                    self.resolve_approval(ApprovalDecision::AllowAlways)
                }
                KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                    self.resolve_approval(ApprovalDecision::Deny)
                }
                _ => {}
            }
            return;
        }

        // Newline shortcuts, checked before generic character handling.
        if control && matches!(key.code, KeyCode::Char('j')) {
            self.input.newline();
            return;
        }

        match key.code {
            KeyCode::PageUp => self.transcript.page_up(),
            KeyCode::PageDown => self.transcript.page_down(),
            KeyCode::Tab => {
                self.focus = match self.focus {
                    Focus::Input => Focus::Transcript,
                    Focus::Transcript => Focus::Input,
                };
            }
            KeyCode::Home if self.focus == Focus::Transcript => self.transcript.scroll_home(),
            KeyCode::End if self.focus == Focus::Transcript => self.transcript.scroll_end(),
            KeyCode::Esc => {
                if self.focus == Focus::Transcript {
                    self.focus = Focus::Input;
                } else {
                    self.input.clear();
                }
            }
            KeyCode::Enter => {
                let newline = control
                    || key.modifiers.contains(KeyModifiers::SHIFT)
                    || key.modifiers.contains(KeyModifiers::ALT);
                if newline {
                    self.input.newline();
                } else {
                    self.submit(commands);
                }
            }
            KeyCode::Char('u') if control => self.input.clear(),
            KeyCode::Char(ch) if !control && !key.modifiers.contains(KeyModifiers::ALT) => {
                self.input.insert_char(ch);
                self.focus = Focus::Input;
            }
            KeyCode::Backspace => {
                self.input.backspace();
                self.focus = Focus::Input;
            }
            KeyCode::Delete => self.input.delete(),
            KeyCode::Left => self.input.left(),
            KeyCode::Right => self.input.right(),
            KeyCode::Up => self.input.up(),
            KeyCode::Down => self.input.down(),
            KeyCode::Home => self.input.home(),
            KeyCode::End => self.input.end(),
            _ => {}
        }
    }

    fn resolve_approval(&mut self, decision: ApprovalDecision) {
        if let Some(pending) = self.approval.take() {
            let _ = pending.reply.send(decision);
        }
        self.status = match decision {
            ApprovalDecision::AllowOnce => "approved once".to_string(),
            ApprovalDecision::AllowAlways => "approved always".to_string(),
            ApprovalDecision::Deny => "denied".to_string(),
        };
    }

    fn submit(&mut self, commands: &mpsc::Sender<UiCommand>) {
        if self.approval.is_some() {
            self.status = "answer the approval prompt first".to_string();
            return;
        }
        if self.running {
            self.status = "the agent is running; wait for this turn to finish".to_string();
            return;
        }
        let text = self.input.take().trim().to_string();
        if text.is_empty() {
            return;
        }
        self.transcript.push_block(BlockKind::User, text.clone());
        self.transcript.follow_tail();
        match commands.try_send(UiCommand::Submit(text)) {
            Ok(()) => {
                self.running = true;
                self.status = "running".to_string();
            }
            Err(_) => {
                self.transcript.push_block(
                    BlockKind::Error,
                    "could not reach the agent task".to_string(),
                );
                self.status = "agent is not available".to_string();
            }
        }
    }
}

fn pretty_arguments(arguments: &serde_json::Value) -> String {
    serde_json::to_string_pretty(arguments).unwrap_or_else(|_| arguments.to_string())
}

fn truncate(text: &str, limit: usize) -> String {
    let mut chars = text.chars();
    let mut out: String = chars.by_ref().take(limit).collect();
    if chars.next().is_some() {
        out.push_str("...");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> App {
        App::new(
            "test".to_string(),
            "model".to_string(),
            "session-1.jsonl".to_string(),
        )
    }

    #[test]
    fn text_deltas_stream_into_one_block() {
        let mut app = app();
        app.on_ui_event(UiEvent::Agent(AgentEvent::TextDelta("hel".into())));
        app.on_ui_event(UiEvent::Agent(AgentEvent::TextDelta("lo".into())));
        app.transcript.ensure_wrapped(80);
        let visible = app.transcript.visible(0, usize::MAX);
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].text, "hello");
    }

    #[test]
    fn tool_results_feed_the_side_panel() {
        let mut app = app();
        app.on_ui_event(UiEvent::Agent(AgentEvent::ToolResult {
            name: "todolist".into(),
            output: ToolOutput::ok("1. [x] done\n2. [ ] later"),
        }));
        assert_eq!(
            app.todos,
            vec!["1. [x] done".to_string(), "2. [ ] later".to_string()]
        );
    }

    #[test]
    fn submit_moves_input_into_the_transcript() {
        let mut app = app();
        let (tx, mut rx) = mpsc::channel(1);
        app.input.insert_str("hello");
        app.submit(&tx);
        assert!(app.running);
        assert!(app.input.is_empty());
        match rx.try_recv() {
            Ok(UiCommand::Submit(text)) => assert_eq!(text, "hello"),
            _ => panic!("expected a submitted command"),
        }
    }

    #[test]
    fn submit_is_rejected_while_running() {
        let mut app = app();
        let (tx, mut rx) = mpsc::channel(1);
        app.running = true;
        app.input.insert_str("hello");
        app.submit(&tx);
        assert!(rx.try_recv().is_err());
        assert_eq!(app.input.text(), "hello");
    }
}
