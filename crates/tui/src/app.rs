//! Application state for the GreatShell TUI.

use std::{
    collections::{BTreeMap, VecDeque},
    ops::Range,
    path::{Path, PathBuf},
};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseEventKind};
use great_core::{
    agent::{AgentEvent, FinishStatus},
    approval::{ApprovalDecision, ApprovalRequest},
    asker::AskRequest,
    tools::ToolOutput,
};
use tokio::sync::{mpsc, oneshot};

use crate::{
    input::Input,
    markdown::{self, StyleRun, StyledLine},
    preset::PresetKind,
    wrap::wrap,
};

/// Mouse wheel lines scrolled per notch.
const SCROLL_LINES_PER_NOTCH: isize = 3;

/// Messages sent from the UI to the agent task.
#[derive(Debug)]
pub enum UiCommand {
    Submit(String),
    SwitchModel(String),
    SetAutoApprove(bool),
    AddPreset { kind: PresetKind, args: Vec<String> },
    Resume(PathBuf),
    NewSession,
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
    Question {
        request: AskRequest,
        reply: oneshot::Sender<Option<String>>,
    },
    ModelChanged(String),
    SessionChanged(String),
    AutoApprove(bool),
    PresetAdded {
        provider: String,
        models: Vec<String>,
        switched_to: Option<String>,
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
    lines: Vec<StyledLine>,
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
            let mut lines = Vec::new();
            if self.kind == BlockKind::Assistant {
                for spans in markdown::parse_lines(&self.text) {
                    lines.extend(markdown::wrap_styled(&spans, width as usize));
                }
            } else {
                lines.extend(
                    wrap(&self.text, width as usize)
                        .into_iter()
                        .map(StyledLine::plain),
                );
            }
            self.cache = Some(WrapCache { width, lines });
        }
    }

    pub fn lines(&self) -> &[StyledLine] {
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
    pub runs: &'a [StyleRun],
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

    /// Scroll by `delta` lines (positive = down), clamping to the content.
    ///
    /// Scrolling up pauses follow-tail; scrolling down at the tail resumes it.
    pub fn scroll_lines(&mut self, delta: isize) {
        if delta == 0 || self.total == 0 {
            return;
        }
        if delta > 0 && self.follow {
            return;
        }
        let current = if self.follow {
            self.total.saturating_sub(self.view_height)
        } else {
            self.scroll_top
                .unwrap_or(0)
                .min(self.total.saturating_sub(1))
        };
        let next = if delta < 0 {
            current.saturating_sub(delta.unsigned_abs())
        } else {
            current
                .saturating_add(delta as usize)
                .min(self.total.saturating_sub(1))
        };
        if delta > 0 && next + self.view_height >= self.total {
            self.follow = true;
            self.scroll_top = None;
            self.last_start = self.total.saturating_sub(self.view_height);
        } else {
            self.follow = false;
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
                        text: line.text.as_str(),
                        runs: line.runs.as_slice(),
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
                        runs: &[],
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

/// State of the interactive model picker overlay.
#[derive(Debug, Default)]
pub struct ModelPicker {
    pub filter: String,
    pub selected: usize,
    offset: usize,
}

impl ModelPicker {
    fn new(selected: usize) -> Self {
        Self {
            filter: String::new(),
            selected,
            offset: 0,
        }
    }

    fn reset(&mut self) {
        self.selected = 0;
        self.offset = 0;
    }

    /// Append a character to the filter and reset the selection.
    pub fn filter_push(&mut self, ch: char) {
        self.filter.push(ch);
        self.reset();
    }

    /// Remove the last filter character and reset the selection.
    pub fn filter_pop(&mut self) {
        self.filter.pop();
        self.reset();
    }

    /// Clear the filter and reset the selection.
    pub fn filter_clear(&mut self) {
        self.filter.clear();
        self.reset();
    }

    /// Move the selection by one item, wrapping at the ends.
    pub fn move_by(&mut self, delta: isize, count: usize) {
        if count == 0 {
            self.selected = 0;
            return;
        }
        let current = self.selected.min(count - 1);
        let next = if delta < 0 {
            current.checked_sub(1).unwrap_or(count - 1)
        } else if current + 1 >= count {
            0
        } else {
            current + 1
        };
        self.selected = next;
    }

    /// Clamp the selection and scroll window for `count` items shown in
    /// `height` rows, returning the visible index range.
    pub fn window(&mut self, count: usize, height: usize) -> Range<usize> {
        if count == 0 {
            self.selected = 0;
            self.offset = 0;
            return 0..0;
        }
        let height = height.max(1);
        if self.selected >= count {
            self.selected = count - 1;
        }
        let max_offset = count.saturating_sub(height);
        self.offset = self.offset.min(max_offset);
        if self.selected < self.offset {
            self.offset = self.selected;
        }
        if self.selected >= self.offset + height {
            self.offset = self.selected + 1 - height;
        }
        self.offset..(self.offset + height).min(count)
    }
}

/// An approval request waiting for a key press.
pub struct PendingApproval {
    pub tool: String,
    pub arguments: String,
    reply: oneshot::Sender<ApprovalDecision>,
}

/// A question from the agent waiting for a free-text answer.
pub struct PendingQuestion {
    pub question: String,
    pub options: Vec<String>,
    reply: oneshot::Sender<Option<String>>,
}

/// All UI state.
pub struct App {
    pub provider: String,
    pub model: String,
    pub models: Vec<String>,
    pub session_label: String,
    pub transcript: Transcript,
    pub input: Input,
    pub focus: Focus,
    pub running: bool,
    pub auto_approve: bool,
    pub status: String,
    pub should_quit: bool,
    pub dirty: bool,
    pub approval: Option<PendingApproval>,
    pub questions: VecDeque<PendingQuestion>,
    pub resume_candidates: Vec<PathBuf>,
    pub picker: Option<ModelPicker>,
    pub todos: Vec<String>,
    pub task_hints: Vec<String>,
    /// Last model list discovered per provider by `/preset`.
    pub discovered_models: BTreeMap<String, Vec<String>>,
}

impl App {
    pub fn new(
        provider: String,
        model: String,
        session_label: String,
        models: Vec<String>,
    ) -> Self {
        let session_label = Path::new(&session_label)
            .file_name()
            .and_then(|name| name.to_str())
            .map(str::to_string)
            .unwrap_or(session_label);
        Self {
            provider,
            model,
            models,
            session_label,
            transcript: Transcript::new(),
            input: Input::new(),
            focus: Focus::Input,
            running: false,
            auto_approve: false,
            status: "ready".to_string(),
            should_quit: false,
            dirty: true,
            approval: None,
            questions: VecDeque::new(),
            resume_candidates: Vec::new(),
            picker: None,
            todos: Vec::new(),
            task_hints: Vec::new(),
            discovered_models: BTreeMap::new(),
        }
    }

    /// The question currently shown in the answer field, if any.
    pub fn pending_question(&self) -> Option<&PendingQuestion> {
        self.questions.front()
    }

    /// Whether an overlay currently owns the keyboard.
    pub fn modal_active(&self) -> bool {
        self.picker.is_some() || self.approval.is_some() || self.pending_question().is_some()
    }

    /// Open the model picker, or explain why it cannot open.
    fn open_model_picker(&mut self) {
        if self.models.is_empty() {
            self.status = "no models configured".to_string();
            return;
        }
        let current = self.models.iter().position(|model| model == &self.model);
        let selected = current.unwrap_or(0);
        self.picker = Some(ModelPicker::new(selected));
        self.status = "select a model".to_string();
    }

    /// Models matching the open picker's filter, in display order.
    pub fn filtered_models(&self) -> Vec<String> {
        let needle = match &self.picker {
            Some(picker) => picker.filter.to_lowercase(),
            None => String::new(),
        };
        let mut matching = Vec::new();
        for model in &self.models {
            if model.to_lowercase().contains(&needle) {
                matching.push(model.clone());
            }
        }
        matching
    }

    fn picker_move(&mut self, delta: isize) {
        let count = self.filtered_models().len();
        if let Some(picker) = self.picker.as_mut() {
            picker.move_by(delta, count);
        }
    }

    fn picker_accept(&mut self, commands: &mpsc::Sender<UiCommand>) {
        let Some(picker) = self.picker.as_ref() else {
            return;
        };
        let index = picker.selected;
        let models = self.filtered_models();
        let Some(model) = models.get(index).cloned() else {
            return;
        };
        match commands.try_send(UiCommand::SwitchModel(model.clone())) {
            Ok(()) => {
                self.status = format!("switching to {model}...");
                self.picker = None;
            }
            Err(_) => self.status = "agent is not available".to_string(),
        }
    }

    /// Keys while the model picker is open; the input buffer is untouched.
    fn on_picker_key(&mut self, key: KeyEvent, commands: &mpsc::Sender<UiCommand>) {
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => self.picker = None,
            KeyCode::Char('o') if control => self.picker = None,
            KeyCode::Char('q') if !control => {
                let filter_empty = match &self.picker {
                    Some(picker) => picker.filter.is_empty(),
                    None => false,
                };
                if filter_empty {
                    self.picker = None;
                } else if let Some(picker) = self.picker.as_mut() {
                    picker.filter_push('q');
                }
            }
            KeyCode::Up => self.picker_move(-1),
            KeyCode::Down => self.picker_move(1),
            KeyCode::Char('p') if control => self.picker_move(-1),
            KeyCode::Char('n') if control => self.picker_move(1),
            KeyCode::Enter => self.picker_accept(commands),
            KeyCode::Backspace => {
                if let Some(picker) = self.picker.as_mut() {
                    picker.filter_pop();
                }
            }
            KeyCode::Char('u') if control => {
                if let Some(picker) = self.picker.as_mut() {
                    picker.filter_clear();
                }
            }
            KeyCode::Char(ch) if !control && !key.modifiers.contains(KeyModifiers::ALT) => {
                if let Some(picker) = self.picker.as_mut() {
                    picker.filter_push(ch);
                }
            }
            _ => {}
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
                self.picker = None;
                self.approval = Some(PendingApproval {
                    tool: request.tool,
                    arguments: pretty_arguments(&request.arguments),
                    reply,
                });
                self.status = "waiting for approval".to_string();
            }
            UiEvent::Question { request, reply } => {
                self.picker = None;
                let first = self.questions.is_empty();
                self.questions.push_back(PendingQuestion {
                    question: request.question,
                    options: request.options.unwrap_or_default(),
                    reply,
                });
                self.focus = Focus::Input;
                if first {
                    self.input.clear();
                    self.status = "the agent asks a question".to_string();
                }
            }
            UiEvent::ModelChanged(model) => {
                self.model = model;
                self.status = format!("model: {}", self.model);
            }
            UiEvent::SessionChanged(label) => {
                self.session_label = Path::new(&label)
                    .file_name()
                    .and_then(|name| name.to_str())
                    .map(str::to_string)
                    .unwrap_or(label);
                self.transcript.push_block(
                    BlockKind::Separator,
                    format!("session: {}", self.session_label),
                );
                self.status = "session switched".to_string();
            }
            UiEvent::AutoApprove(enabled) => {
                self.auto_approve = enabled;
                self.status = if enabled {
                    "auto-approve ON".to_string()
                } else {
                    "auto-approve OFF".to_string()
                };
            }
            UiEvent::PresetAdded {
                provider,
                models,
                switched_to,
            } => {
                if !models.is_empty() {
                    self.models = models.clone();
                }
                self.discovered_models.insert(provider.clone(), models);
                match switched_to {
                    Some(model) => {
                        self.provider = provider.clone();
                        self.model = model.clone();
                        self.status = format!("preset {provider}: switched to {model}");
                        self.transcript.push_block(
                            BlockKind::Separator,
                            format!("preset {provider} added · model {model}"),
                        );
                    }
                    None => {
                        self.status = format!("preset {provider} saved (no models found)");
                        self.transcript.push_block(
                            BlockKind::Separator,
                            format!("preset {provider} saved; no models were discovered"),
                        );
                    }
                }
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
                if self.approval.is_none() && self.picker.is_none() {
                    let text = text.replace("\r\n", "\n").replace('\r', "\n");
                    self.input.insert_str(&text);
                    self.focus = Focus::Input;
                }
            }
            Event::Mouse(mouse) => match mouse.kind {
                MouseEventKind::ScrollUp => self.transcript.scroll_lines(-SCROLL_LINES_PER_NOTCH),
                MouseEventKind::ScrollDown => self.transcript.scroll_lines(SCROLL_LINES_PER_NOTCH),
                _ => {}
            },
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

        if control && matches!(key.code, KeyCode::Char('y')) {
            self.set_auto_approve(!self.auto_approve, commands);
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

        // A pending question turns the input box into the answer field.
        if self.pending_question().is_some() {
            self.on_question_key(key);
            return;
        }

        // The model picker owns the keyboard while it is open.
        if self.picker.is_some() {
            self.on_picker_key(key, commands);
            return;
        }

        if control && matches!(key.code, KeyCode::Char('o')) {
            self.open_model_picker();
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

    /// Keys while a question is pending: Enter answers, Esc skips, the rest edits.
    fn on_question_key(&mut self, key: KeyEvent) {
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => self.answer_question(None),
            KeyCode::Enter => {
                let newline = control
                    || key.modifiers.contains(KeyModifiers::SHIFT)
                    || key.modifiers.contains(KeyModifiers::ALT);
                if newline {
                    self.input.newline();
                } else {
                    let answer = self.input.take();
                    self.answer_question(Some(answer));
                }
            }
            KeyCode::PageUp => self.transcript.page_up(),
            KeyCode::PageDown => self.transcript.page_down(),
            KeyCode::Char('j') if control => self.input.newline(),
            KeyCode::Char('u') if control => self.input.clear(),
            KeyCode::Char(ch) if !control && !key.modifiers.contains(KeyModifiers::ALT) => {
                self.input.insert_char(ch)
            }
            KeyCode::Backspace => self.input.backspace(),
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

    /// Answer the front question and reveal the next one, if any.
    fn answer_question(&mut self, answer: Option<String>) {
        let Some(pending) = self.questions.pop_front() else {
            return;
        };
        let answer = answer.and_then(|text| {
            let text = text.trim().to_string();
            if text.is_empty() {
                None
            } else {
                Some(text)
            }
        });
        let answered = answer.is_some();
        let _ = pending.reply.send(answer);
        self.input.clear();
        self.status = if !self.questions.is_empty() {
            "the agent asks a question".to_string()
        } else if answered {
            "answered the question".to_string()
        } else {
            "skipped the question".to_string()
        };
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
        if self.pending_question().is_some() {
            self.status = "answer the question first".to_string();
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
        if text.starts_with('/') {
            self.handle_slash(text.trim_start_matches('/').trim(), commands);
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

    fn set_auto_approve(&mut self, enabled: bool, commands: &mpsc::Sender<UiCommand>) {
        match commands.try_send(UiCommand::SetAutoApprove(enabled)) {
            Ok(()) => {
                self.auto_approve = enabled;
                self.status = if enabled {
                    "auto-approve ON: tools run without asking".to_string()
                } else {
                    "auto-approve OFF".to_string()
                };
                if enabled && self.approval.is_some() {
                    self.resolve_approval(ApprovalDecision::AllowOnce);
                }
            }
            Err(_) => self.status = "agent is not available".to_string(),
        }
    }

    fn handle_slash(&mut self, command: &str, commands: &mpsc::Sender<UiCommand>) {
        let mut parts = command.splitn(2, char::is_whitespace);
        let name = parts.next().unwrap_or_default();
        let argument = parts.next().unwrap_or_default().trim();
        match name {
            "" | "help" => {
                self.transcript.push_block(
                    BlockKind::Separator,
                    "commands: /model [id] · /preset · /resume [n] · /new · /auto [on|off] · /help · Ctrl+O model picker",
                );
                self.status = "slash commands".to_string();
            }
            "model" => {
                if argument.is_empty() {
                    self.open_model_picker();
                } else if self.models.is_empty()
                    || self.models.iter().any(|model| model.as_str() == argument)
                {
                    match commands.try_send(UiCommand::SwitchModel(argument.to_string())) {
                        Ok(()) => self.status = format!("switching to {argument}..."),
                        Err(_) => self.status = "agent is not available".to_string(),
                    }
                } else {
                    self.status = format!("unknown model `{argument}`; use /model to list");
                }
            }
            "resume" => {
                if argument.is_empty() {
                    match list_sessions() {
                        Ok(sessions) => {
                            self.resume_candidates = sessions;
                            if self.resume_candidates.is_empty() {
                                self.status = "no sessions found".to_string();
                                return;
                            }
                            let lines: Vec<String> = self
                                .resume_candidates
                                .iter()
                                .enumerate()
                                .map(|(index, path)| format!("{}. {}", index + 1, file_label(path)))
                                .collect();
                            self.transcript.push_block(
                                BlockKind::Separator,
                                format!(
                                    "sessions (newest first):\n{}\nuse /resume <n>",
                                    lines.join("\n")
                                ),
                            );
                            self.transcript.follow_tail();
                        }
                        Err(error) => self.status = format!("could not list sessions: {error}"),
                    }
                } else {
                    let index = match argument.parse::<usize>() {
                        Ok(index) if index > 0 => index,
                        _ => {
                            self.status = "usage: /resume <number from the list>".to_string();
                            return;
                        }
                    };
                    match self.resume_candidates.get(index - 1) {
                        Some(path) => match commands.try_send(UiCommand::Resume(path.clone())) {
                            Ok(()) => self.status = "resuming...".to_string(),
                            Err(_) => self.status = "agent is not available".to_string(),
                        },
                        None => self.status = "no such session; run /resume to list".to_string(),
                    }
                }
            }
            "new" => match commands.try_send(UiCommand::NewSession) {
                Ok(()) => self.status = "starting a new session...".to_string(),
                Err(_) => self.status = "agent is not available".to_string(),
            },
            "auto" => {
                let enabled = match argument {
                    "" => !self.auto_approve,
                    "on" => true,
                    "off" => false,
                    _ => {
                        self.status = "usage: /auto [on|off]".to_string();
                        return;
                    }
                };
                self.set_auto_approve(enabled, commands);
            }
            "preset" => {
                let words: Vec<String> = argument.split_whitespace().map(str::to_string).collect();
                if words.is_empty() {
                    self.transcript.push_block(
                        BlockKind::Separator,
                        "provider presets:\n  /preset opencode <api_key>\n  /preset jina <api_key>\n  /preset custom <name> <base_url> [api_key]",
                    );
                    self.transcript.follow_tail();
                    self.status = "provider presets".to_string();
                    return;
                }
                let kind_word = &words[0];
                let Some(kind) = PresetKind::parse(kind_word) else {
                    self.status = format!("unknown preset `{kind_word}`; use /preset");
                    return;
                };
                let args = words[1..].to_vec();
                match commands.try_send(UiCommand::AddPreset { kind, args }) {
                    Ok(()) => self.status = format!("adding the {} preset...", kind.name()),
                    Err(_) => self.status = "agent is not available".to_string(),
                }
            }
            other => self.status = format!("unknown command /{other}; try /help"),
        }
    }
}

/// Commands offered by the slash hint, in display order.
pub const SLASH_COMMANDS: [&str; 5] = ["/model", "/resume", "/new", "/preset", "/help"];

/// Commands matching what was typed after the leading slash.
pub fn slash_matches(input: &str) -> Vec<&'static str> {
    let first = input.lines().next().unwrap_or("");
    let Some(rest) = first.strip_prefix('/') else {
        return Vec::new();
    };
    let name = rest.split_whitespace().next().unwrap_or("").to_lowercase();
    SLASH_COMMANDS
        .iter()
        .copied()
        .filter(|command| command.trim_start_matches('/').starts_with(name.as_str()))
        .collect()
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

/// Existing session logs, newest first.
fn list_sessions() -> std::io::Result<Vec<PathBuf>> {
    let dir = great_core::session::default_session_dir();
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut entries: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
    for entry in std::fs::read_dir(&dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("jsonl") {
            continue;
        }
        let modified = entry
            .metadata()
            .and_then(|metadata| metadata.modified())
            .unwrap_or(std::time::UNIX_EPOCH);
        entries.push((modified, path));
    }
    entries.sort_by_key(|entry| std::cmp::Reverse(entry.0));
    Ok(entries.into_iter().map(|(_, path)| path).collect())
}

fn file_label(path: &Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("session")
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> App {
        App::new(
            "test".to_string(),
            "model".to_string(),
            "session-1.jsonl".to_string(),
            vec!["model".to_string(), "other".to_string()],
        )
    }

    #[test]
    fn model_switch_is_sent_to_the_agent_task() {
        let mut app = app();
        let (tx, mut rx) = mpsc::channel(8);
        for ch in "/model other".chars() {
            app.input.insert_char(ch);
        }
        app.submit(&tx);
        match rx.try_recv() {
            Ok(UiCommand::SwitchModel(model)) => assert_eq!(model, "other"),
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn new_session_command_is_sent() {
        let mut app = app();
        let (tx, mut rx) = mpsc::channel(8);
        for ch in "/new".chars() {
            app.input.insert_char(ch);
        }
        app.submit(&tx);
        assert!(matches!(rx.try_recv(), Ok(UiCommand::NewSession)));
    }

    #[test]
    fn auto_command_is_sent() {
        let mut app = app();
        let (tx, mut rx) = mpsc::channel(8);
        for ch in "/auto on".chars() {
            app.input.insert_char(ch);
        }
        app.submit(&tx);
        assert!(matches!(rx.try_recv(), Ok(UiCommand::SetAutoApprove(true))));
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

    fn ask(app: &mut App, question: &str) -> oneshot::Receiver<Option<String>> {
        let (reply, answer) = oneshot::channel();
        app.on_ui_event(UiEvent::Question {
            request: AskRequest {
                question: question.to_string(),
                options: None,
            },
            reply,
        });
        answer
    }

    #[test]
    fn enter_answers_the_pending_question() {
        let mut app = app();
        let (tx, _rx) = mpsc::channel(1);
        let mut answer = ask(&mut app, "continue?");
        app.input.insert_str("yes");
        app.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &tx);
        assert_eq!(answer.try_recv().expect("answer"), Some("yes".to_string()));
        assert!(app.pending_question().is_none());
        assert!(app.input.is_empty());
    }

    #[test]
    fn esc_skips_the_pending_question() {
        let mut app = app();
        let (tx, _rx) = mpsc::channel(1);
        let mut answer = ask(&mut app, "continue?");
        app.input.insert_str("ignored");
        app.on_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &tx);
        assert_eq!(answer.try_recv().expect("answer"), None);
        assert!(app.pending_question().is_none());
    }

    #[test]
    fn input_is_not_forwarded_while_a_question_is_pending() {
        let mut app = app();
        let (tx, mut rx) = mpsc::channel(1);
        let _answer = ask(&mut app, "continue?");
        app.input.insert_str("hello");
        app.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &tx);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn queued_questions_are_answered_in_order() {
        let mut app = app();
        let (tx, _rx) = mpsc::channel(1);
        let mut first = ask(&mut app, "one?");
        let mut second = ask(&mut app, "two?");
        app.input.insert_str("a");
        app.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &tx);
        app.input.insert_str("b");
        app.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &tx);
        assert_eq!(first.try_recv().expect("first"), Some("a".to_string()));
        assert_eq!(second.try_recv().expect("second"), Some("b".to_string()));
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn type_input(app: &mut App, text: &str) {
        for ch in text.chars() {
            app.input.insert_char(ch);
        }
    }

    #[test]
    fn model_picker_filters_case_insensitively() {
        let mut app = App::new(
            "test".to_string(),
            "gpt-4o".to_string(),
            "session-1.jsonl".to_string(),
            vec![
                "Qwen-72B".to_string(),
                "gpt-4o".to_string(),
                "claude-3".to_string(),
            ],
        );
        let (tx, _rx) = mpsc::channel(1);
        app.open_model_picker();
        app.on_key(key(KeyCode::Char('Q')), &tx);
        app.on_key(key(KeyCode::Char('W')), &tx);
        assert_eq!(app.filtered_models(), vec!["Qwen-72B".to_string()]);
        app.on_key(key(KeyCode::Backspace), &tx);
        app.on_key(key(KeyCode::Backspace), &tx);
        assert_eq!(app.filtered_models().len(), 3);
    }

    #[test]
    fn model_picker_selection_wraps() {
        let mut app = app();
        let (tx, _rx) = mpsc::channel(1);
        app.open_model_picker();
        assert_eq!(app.picker.as_ref().map(|picker| picker.selected), Some(0));
        app.on_key(key(KeyCode::Down), &tx);
        assert_eq!(app.picker.as_ref().map(|picker| picker.selected), Some(1));
        app.on_key(key(KeyCode::Down), &tx);
        assert_eq!(app.picker.as_ref().map(|picker| picker.selected), Some(0));
        app.on_key(key(KeyCode::Up), &tx);
        assert_eq!(app.picker.as_ref().map(|picker| picker.selected), Some(1));
    }

    #[test]
    fn model_picker_enter_switches_and_closes() {
        let mut app = app();
        let (tx, mut rx) = mpsc::channel(8);
        app.open_model_picker();
        app.on_key(key(KeyCode::Down), &tx);
        app.on_key(key(KeyCode::Enter), &tx);
        assert!(app.picker.is_none());
        match rx.try_recv() {
            Ok(UiCommand::SwitchModel(model)) => assert_eq!(model, "other"),
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn model_picker_keeps_the_input_buffer_untouched() {
        let mut app = app();
        let (tx, _rx) = mpsc::channel(1);
        app.input.insert_str("draft message");
        app.open_model_picker();
        app.on_key(key(KeyCode::Char('x')), &tx);
        app.on_key(key(KeyCode::Char('y')), &tx);
        app.on_key(key(KeyCode::Esc), &tx);
        assert!(app.picker.is_none());
        assert_eq!(app.input.text(), "draft message");
    }

    #[test]
    fn model_picker_does_not_open_without_models() {
        let mut app = App::new(
            "test".to_string(),
            "model".to_string(),
            "session-1.jsonl".to_string(),
            Vec::new(),
        );
        let (tx, _rx) = mpsc::channel(1);
        type_input(&mut app, "/model");
        app.submit(&tx);
        assert!(app.picker.is_none());
        assert_eq!(app.status, "no models configured");
    }

    #[test]
    fn model_slash_command_opens_the_picker() {
        let mut app = app();
        let (tx, _rx) = mpsc::channel(1);
        type_input(&mut app, "/model");
        app.submit(&tx);
        assert!(app.picker.is_some());
        assert_eq!(app.picker.as_ref().map(|picker| picker.selected), Some(0));
    }

    #[test]
    fn ctrl_o_toggles_the_picker() {
        let mut app = app();
        let (tx, _rx) = mpsc::channel(1);
        app.on_key(
            KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL),
            &tx,
        );
        assert!(app.picker.is_some());
        app.on_key(
            KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL),
            &tx,
        );
        assert!(app.picker.is_none());
        assert!(app.input.is_empty());
    }

    #[test]
    fn picker_window_scrolls_to_the_selection() {
        let mut picker = ModelPicker::new(0);
        assert_eq!(picker.window(100, 10), 0..10);
        picker.selected = 25;
        assert_eq!(picker.window(100, 10), 16..26);
        picker.selected = 3;
        assert_eq!(picker.window(100, 10), 3..13);
        picker.selected = 99;
        assert_eq!(picker.window(100, 10), 90..100);
    }

    #[test]
    fn slash_hint_lists_matching_commands() {
        assert_eq!(
            slash_matches("/"),
            vec!["/model", "/resume", "/new", "/preset", "/help"]
        );
        assert_eq!(slash_matches("/mo"), vec!["/model"]);
        assert_eq!(slash_matches("/re 2"), vec!["/resume"]);
        assert_eq!(slash_matches("/pre"), vec!["/preset"]);
        assert_eq!(slash_matches("hello"), Vec::<&str>::new());
    }

    #[test]
    fn preset_command_is_sent_to_the_agent_task() {
        let mut app = app();
        let (tx, mut rx) = mpsc::channel(8);
        type_input(&mut app, "/preset opencode sk-1");
        app.submit(&tx);
        match rx.try_recv() {
            Ok(UiCommand::AddPreset { kind, args }) => {
                assert_eq!(kind, PresetKind::Opencode);
                assert_eq!(args, vec!["sk-1".to_string()]);
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn preset_without_arguments_lists_the_menu() {
        let mut app = app();
        let (tx, mut rx) = mpsc::channel(8);
        type_input(&mut app, "/preset");
        app.submit(&tx);
        assert!(rx.try_recv().is_err());
        app.transcript.ensure_wrapped(80);
        let visible = app.transcript.visible(0, usize::MAX);
        assert!(visible
            .iter()
            .any(|line| line.text.contains("/preset custom")));
    }

    #[test]
    fn scrolling_a_notch_moves_three_lines_and_pauses_follow() {
        let mut transcript = Transcript::new();
        for index in 0..20 {
            transcript.push_block(BlockKind::User, format!("line {index}"));
        }
        transcript.ensure_wrapped(40);
        // 20 one-line blocks plus 19 separators.
        assert_eq!(transcript.total_lines(), 39);
        assert_eq!(transcript.visible_range(10).start, 29);

        transcript.scroll_lines(-SCROLL_LINES_PER_NOTCH);
        assert!(!transcript.is_following());
        assert_eq!(transcript.visible_range(10).start, 26);

        transcript.scroll_lines(SCROLL_LINES_PER_NOTCH);
        assert!(transcript.is_following());
        assert_eq!(transcript.visible_range(10).start, 29);

        // Scrolling down while following the tail does nothing.
        transcript.scroll_lines(SCROLL_LINES_PER_NOTCH);
        assert!(transcript.is_following());

        transcript.scroll_lines(-100);
        assert_eq!(transcript.visible_range(10).start, 0);
    }
}
