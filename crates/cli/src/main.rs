//! `great` command line entry point.

use std::{
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{bail, Context, Result};
use clap::{Args, Parser, Subcommand};
use great_core::{
    agent::{Agent, AgentEvent, AgentOptions, FinishStatus, DEFAULT_MAX_STEPS},
    approval::{ApprovalDecision, Approver, AutoApprover, StdinApprover},
    asker::{Asker, StdAsker},
    config::Config,
    orchestrator::swarm::Swarm,
    provider::openai::OpenAiCompatClient,
    session::{default_session_dir, SessionLog},
    tools::ToolContext,
};
use great_protocol::Message;

#[derive(Debug, Parser)]
#[command(name = "great", version, about = "GreatShell: a fast TUI agent shell")]
struct Cli {
    /// Path to a config file.
    #[arg(long, global = true)]
    config: Option<PathBuf>,

    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Run one headless agent turn.
    Run(RunArgs),
    /// Open the interactive terminal UI.
    Tui(TuiArgs),
}

#[derive(Debug, Args)]
struct RunArgs {
    /// The prompt to send.
    prompt: String,
    /// Provider name from the config.
    #[arg(long)]
    provider: Option<String>,
    /// Model id.
    #[arg(long)]
    model: Option<String>,
    /// Auto-approve every tool call.
    #[arg(long)]
    yes: bool,
    /// Resume a previous session log (JSONL).
    #[arg(long)]
    resume: Option<PathBuf>,
}

#[derive(Debug, Args)]
struct TuiArgs {
    /// Provider name from the config.
    #[arg(long)]
    provider: Option<String>,
    /// Model id.
    #[arg(long)]
    model: Option<String>,
    /// Resume a previous session log (JSONL).
    #[arg(long)]
    resume: Option<PathBuf>,
}

#[tokio::main]
async fn main() -> Result<()> {
    let Cli { config, command } = Cli::parse();
    match command {
        Command::Run(args) => run_once(config.as_deref(), args).await,
        Command::Tui(args) => run_tui(config.as_deref(), args).await,
    }
}

/// Provider, model, client and session resolved the same way for `run` and `tui`.
struct AgentSetup {
    provider_name: String,
    model_id: String,
    models: Vec<String>,
    context_tokens: Option<u64>,
    client: OpenAiCompatClient,
    session: Option<SessionLog>,
    history: Vec<Message>,
    config: Config,
}

fn prepare_agent(
    config_path: Option<&Path>,
    provider: Option<String>,
    model: Option<String>,
    resume: Option<&Path>,
) -> Result<AgentSetup> {
    let config = Config::load(config_path)?;
    let provider_name = provider
        .or(config.agent.provider.clone())
        .context("no provider configured; pass --provider or set [agent].provider")?;
    let provider_config = config
        .provider(&provider_name)
        .with_context(|| format!("unknown provider `{provider_name}`"))?;
    let model_id = model
        .or(config.agent.model.clone())
        .or_else(|| {
            provider_config
                .models
                .as_ref()
                .and_then(|models| models.first())
                .map(|model| model.id.clone())
        })
        .context("no model configured; pass --model")?;

    let (session, history) = match resume {
        Some(path) => {
            let history = SessionLog::load_messages(path)?;
            (Some(SessionLog::open(path)?), history)
        }
        None => {
            let dir = default_session_dir();
            let name = format!("session-{}", unix_timestamp());
            (Some(SessionLog::create(&dir, &name)?), Vec::new())
        }
    };

    let models: Vec<String> = provider_config
        .models
        .as_ref()
        .map(|models| models.iter().map(|model| model.id.clone()).collect())
        .unwrap_or_default();
    let context_tokens = provider_config
        .models
        .as_ref()
        .and_then(|models| models.iter().find(|model| model.id == model_id))
        .and_then(|model| model.context);
    let client = OpenAiCompatClient::new(provider_config)?;

    Ok(AgentSetup {
        provider_name,
        model_id,
        models,
        context_tokens,
        client,
        session,
        history,
        config,
    })
}

fn unix_timestamp() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0)
}

async fn run_once(config_path: Option<&Path>, args: RunArgs) -> Result<()> {
    let AgentSetup {
        model_id,
        context_tokens,
        client,
        session,
        history,
        config,
        ..
    } = prepare_agent(
        config_path,
        args.provider,
        args.model,
        args.resume.as_deref(),
    )?;
    if let Some(session) = &session {
        eprintln!("[session] {}", session.path().display());
    }

    let approver: Arc<dyn Approver> = if args.yes {
        Arc::new(AutoApprover(ApprovalDecision::AllowOnce))
    } else {
        Arc::new(StdinApprover)
    };
    let asker: Arc<dyn Asker> = Arc::new(StdAsker);

    let options = AgentOptions {
        model: model_id,
        max_steps: DEFAULT_MAX_STEPS,
        approver,
        asker,
        context_tokens,
    };
    let tool_context =
        ToolContext::new(std::env::current_dir().context("getting the current directory")?)
            .with_jina_key(config.tools.resolved_jina_api_key());
    let mut agent = Agent::new(client, options, tool_context, session, history);
    let swarm = Arc::new(Swarm::new(2));
    agent.attach(swarm);

    let outcome = agent
        .run_turn(&args.prompt, |event| match event {
            AgentEvent::TextDelta(text) => {
                print!("{text}");
                let _ = std::io::stdout().flush();
            }
            AgentEvent::ReasoningDelta(_) => {}
            AgentEvent::ToolCall { name, arguments } => {
                eprintln!("\n[tool] {name} {}", truncate(&arguments.to_string(), 200));
            }
            AgentEvent::ToolResult { name, output } => {
                let marker = if output.is_error {
                    "tool error"
                } else {
                    "tool result"
                };
                eprintln!("[{marker}] {name}: {}", first_line(&output.content));
            }
            AgentEvent::Nudge => {
                eprintln!("[nudge] no call_finish; asking the model to continue or finish")
            }
            AgentEvent::Compaction {
                before_chars,
                after_chars,
            } => eprintln!("[compaction] {before_chars} -> {after_chars} chars"),
            AgentEvent::Finished { status, summary } => {
                eprintln!("[finished: {status:?}] {summary}")
            }
            AgentEvent::Aborted { reason } => eprintln!("[aborted] {reason}"),
        })
        .await?;
    println!();

    if outcome.status != FinishStatus::Done {
        bail!(
            "turn ended with status {:?}: {}",
            outcome.status,
            outcome.summary
        );
    }
    Ok(())
}

async fn run_tui(config_path: Option<&Path>, args: TuiArgs) -> Result<()> {
    let AgentSetup {
        provider_name,
        model_id,
        models,
        context_tokens,
        client,
        session,
        history,
        config,
    } = prepare_agent(
        config_path,
        args.provider,
        args.model,
        args.resume.as_deref(),
    )?;
    let session_label = session
        .as_ref()
        .map(|session| session.path().display().to_string())
        .unwrap_or_else(|| "no session".to_string());
    great_tui::run(great_tui::TuiOptions {
        provider: provider_name,
        model: model_id,
        models,
        session_label,
        client,
        context_tokens,
        session,
        history,
        config,
    })
    .await
}

fn truncate(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        text.to_string()
    } else {
        format!("{}...", text.chars().take(limit).collect::<String>())
    }
}

fn first_line(text: &str) -> String {
    truncate(text.lines().next().unwrap_or_default(), 160)
}
