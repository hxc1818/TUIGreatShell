//! `great` command line entry point.

use std::{io::Write, path::PathBuf};

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use great_core::{
    config::Config,
    prompts,
    provider::{openai::OpenAiCompatClient, ChatRequest, StreamEvent},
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
    /// Run a single headless agent turn.
    Run {
        /// The prompt to send.
        prompt: String,
        /// Provider name from the config.
        #[arg(long)]
        provider: Option<String>,
        /// Model id.
        #[arg(long)]
        model: Option<String>,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    let Cli { config, command } = Cli::parse();
    match command {
        Command::Run {
            prompt,
            provider,
            model,
        } => run_once(config.as_deref(), prompt, provider, model).await,
    }
}

async fn run_once(
    config_path: Option<&std::path::Path>,
    prompt: String,
    provider: Option<String>,
    model: Option<String>,
) -> Result<()> {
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

    let client = OpenAiCompatClient::new(provider_config)?;
    let messages = vec![Message::system(prompts::SYSTEM), Message::user(prompt)];
    let request = ChatRequest {
        model: model_id,
        messages,
        tools: Vec::new(),
        temperature: None,
        max_tokens: None,
    };
    let turn = client
        .stream_chat(request, |event| {
            if let StreamEvent::TextDelta(text) = event {
                print!("{text}");
                let _ = std::io::stdout().flush();
            }
        })
        .await?;
    println!();
    if let Some(usage) = turn.usage {
        eprintln!(
            "[tokens: prompt={} completion={}]",
            usage.prompt_tokens, usage.completion_tokens
        );
    }
    Ok(())
}
