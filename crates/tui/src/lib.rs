//! GreatShell terminal UI: a full-screen chat with the agent.
//!
//! The agent runs in its own tokio task and owns [`Agent`]; this crate owns the
//! terminal. They talk over two channels:
//!
//! * UI -> agent: [`app::UiCommand`] (submit a prompt, quit).
//! * Agent -> UI: [`app::UiEvent`] (streamed agent events, turn results,
//!   approval requests and questions).

pub mod agent;
pub mod app;
pub mod approver;
pub mod asker;
pub mod input;
pub mod markdown;
pub mod preset;
pub mod ui;
pub mod wrap;

use std::{
    io,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use crossterm::{
    cursor::{Hide, Show},
    event::{
        self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    },
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use great_core::{
    agent::{Agent, AgentOptions, DEFAULT_MAX_STEPS},
    approval::Approver,
    asker::Asker,
    config::Config,
    orchestrator::swarm::Swarm,
    provider::openai::OpenAiCompatClient,
    session::SessionLog,
    tools::ToolContext,
};
use great_protocol::Message;
use ratatui::{backend::CrosstermBackend, Terminal};
use tokio::sync::mpsc;

use crate::{
    app::{App, UiCommand, UiEvent},
    approver::TuiApprover,
    asker::TuiAsker,
};

/// Everything the UI needs to start an agent session.
pub struct TuiOptions {
    pub provider: String,
    pub model: String,
    pub models: Vec<String>,
    pub session_label: String,
    pub client: OpenAiCompatClient,
    pub context_tokens: Option<u64>,
    pub session: Option<SessionLog>,
    pub history: Vec<Message>,
    /// Loaded configuration, handed to `/preset` for updates and saving.
    pub config: Config,
}

/// Run the interactive TUI until the user quits.
pub async fn run(options: TuiOptions) -> Result<()> {
    let TuiOptions {
        provider,
        model,
        models,
        session_label,
        client,
        context_tokens,
        session,
        history,
        config,
    } = options;

    let (command_tx, command_rx) = mpsc::channel::<UiCommand>(8);
    let (event_tx, mut event_rx) = mpsc::unbounded_channel::<UiEvent>();

    let approver: Arc<dyn Approver> = Arc::new(TuiApprover::new(event_tx.clone()));
    let asker: Arc<dyn Asker> = Arc::new(TuiAsker::new(event_tx.clone()));
    let agent_options = AgentOptions {
        model: model.clone(),
        max_steps: DEFAULT_MAX_STEPS,
        approver,
        asker,
        context_tokens,
    };
    let tool_context =
        ToolContext::new(std::env::current_dir().context("getting the current directory")?)
            .with_jina_key(config.tools.resolved_jina_api_key());
    let mut agent = Agent::new(client, agent_options, tool_context, session, history);
    let swarm = Arc::new(Swarm::new(2));
    agent.attach(swarm);

    let agent_task = tokio::spawn(agent::run_agent(agent, config, command_rx, event_tx));

    let mut app = App::new(provider, model, session_label, models);

    install_panic_hook();
    let mut guard = TerminalGuard::enter()?;
    let mut terminal =
        Terminal::new(CrosstermBackend::new(io::stdout())).context("creating the terminal")?;

    let result = event_loop(&mut terminal, &mut app, &command_tx, &mut event_rx).await;

    guard.restore();
    drop(terminal);
    agent_task.abort();
    result
}

async fn event_loop(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    app: &mut App,
    commands: &mpsc::Sender<UiCommand>,
    events: &mut mpsc::UnboundedReceiver<UiEvent>,
) -> Result<()> {
    let mut ticker = tokio::time::interval(Duration::from_millis(33));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut last_draw: Option<Instant> = None;
    let mut agent_gone = false;

    loop {
        tokio::select! {
            _ = ticker.tick() => {}
            event = events.recv(), if !agent_gone => {
                match event {
                    Some(event) => app.on_ui_event(event),
                    None => {
                        agent_gone = true;
                        app.status = "agent task ended".to_string();
                        app.dirty = true;
                    }
                }
            }
        }

        // Drain everything that queued up so one redraw covers a whole burst.
        while let Ok(event) = events.try_recv() {
            app.on_ui_event(event);
        }

        while event::poll(Duration::from_millis(0)).context("polling terminal input")? {
            let terminal_event = event::read().context("reading terminal input")?;
            app.on_terminal_event(terminal_event, commands);
        }

        if app.should_quit {
            break;
        }

        // Coalesce bursts of agent events into at most ~30 redraws per second.
        let due = last_draw
            .map(|last| last.elapsed() >= Duration::from_millis(33))
            .unwrap_or(true);
        if app.dirty && due {
            terminal
                .draw(|frame| ui::draw(frame, app))
                .context("drawing the interface")?;
            app.dirty = false;
            last_draw = Some(Instant::now());
        }
    }

    let _ = commands.try_send(UiCommand::Quit);
    Ok(())
}

/// Restore the terminal to its original state; safe to call more than once.
fn restore_terminal() {
    let mut stdout = io::stdout();
    let _ = execute!(
        stdout,
        DisableBracketedPaste,
        DisableMouseCapture,
        LeaveAlternateScreen,
        Show
    );
    let _ = disable_raw_mode();
}

fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_terminal();
        previous(info);
    }));
}

/// Owns the raw-mode / alternate-screen state and always restores it on drop.
struct TerminalGuard {
    active: bool,
}

impl TerminalGuard {
    fn enter() -> Result<Self> {
        enable_raw_mode().context("enabling raw mode")?;
        let mut stdout = io::stdout();
        let entered = execute!(
            stdout,
            EnterAlternateScreen,
            EnableBracketedPaste,
            EnableMouseCapture,
            Hide
        )
        .context("entering the alternate screen");
        if entered.is_err() {
            let _ = disable_raw_mode();
        }
        entered?;
        Ok(Self { active: true })
    }

    fn restore(&mut self) {
        if !self.active {
            return;
        }
        self.active = false;
        restore_terminal();
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        self.restore();
    }
}
