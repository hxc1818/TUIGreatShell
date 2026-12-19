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
    config::Config,
    orchestrator::swarm::Swarm,
    provider::openai::OpenAiCompatClient,
    session::{default_session_dir, SessionLog},
    tools::ToolContext,
};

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

#[tokio::main]
async fn main() -> Result<()> {
    let Cli { config, command } = Cli::parse();
    match command {
        Command::Run(args) => run_once(config.as_deref(), args).await,
    }
}

async fn run_once(config_path: Option<&Path>, args: RunArgs) -> Result<()> {
    let config = Config::load(config_path)?;
    let provider_name = args
        .provider
        .or(config.agent.provider.clone())
        .context("no provider configured; pass --provider or set [agent].provider")?;
    let provider_config = config
        .provider(&provider_name)
        .with_context(|| format!("unknown provider `{provider_name}`"))?;
    let model_id = args
        .model
        .or(config.agent.model.clone())
        .or_else(|| {
            provider_config
                .models
                .as_ref()
                .and_then(|models| models.first())
                .map(|model| model.id.clone())
        })
        .context("no model configured; pass --model")?;

    let (session, history) = match &args.resume {
        Some(path) => {
            let history = SessionLog::load_messages(path)?;
            (Some(SessionLog::open(path)?), history)
        }
        None => {
            let dir = default_session_dir();
            let name = format!(
                "session-{}",
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|elapsed| elapsed.as_secs())
                    .unwrap_or(0)
            );
            (Some(SessionLog::create(&dir, &name)?), Vec::new())
        }
    };
    if let Some(session) = &session {
        eprintln!("[session] {}", session.path().display());
    }

    let approver: Arc<dyn Approver> = if args.yes {
        Arc::new(AutoApprover(ApprovalDecision::AllowOnce))
    } else {
        Arc::new(StdinApprover)
    };

    let context_tokens = provider_config
        .models
        .as_ref()
        .and_then(|models| models.iter().find(|model| model.id == model_id))
        .and_then(|model| model.context);
    let client = OpenAiCompatClient::new(provider_config)?;
    let options = AgentOptions {
        model: model_id,
        max_steps: DEFAULT_MAX_STEPS,
        approver,
        context_tokens,
    };
    let tool_context =
        ToolContext::new(std::env::current_dir().context("getting the current directory")?);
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
