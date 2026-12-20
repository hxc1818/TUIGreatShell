//! Background task that owns the agent and executes UI requests.

use std::{collections::BTreeMap, path::Path};

use anyhow::{Context, Result};
use great_core::{
    agent::Agent,
    config::{Config, ModelConfig, ProviderConfig},
    provider::openai::{OpenAiCompatClient, RemoteModel},
    session::{default_session_dir, SessionLog},
};
use tokio::sync::mpsc;

use crate::{
    app::{UiCommand, UiEvent},
    preset::{parse_preset, PresetKind},
};

/// Base URL of the OpenCode Zen OpenAI-compatible endpoint.
const OPENCODE_BASE_URL: &str = "https://opencode.ai/inference/openai/v1";

/// Drive the agent loop until the UI channel closes.
pub async fn run_agent(
    mut agent: Agent,
    mut config: Config,
    mut commands: mpsc::Receiver<UiCommand>,
    events: mpsc::UnboundedSender<UiEvent>,
) {
    while let Some(command) = commands.recv().await {
        match command {
            UiCommand::Submit(text) => {
                let sink = events.clone();
                let outcome = agent
                    .run_turn(&text, |event| {
                        let _ = sink.send(UiEvent::Agent(event.clone()));
                    })
                    .await;
                let finished = match outcome {
                    Ok(outcome) => UiEvent::TurnDone {
                        status: outcome.status,
                        summary: outcome.summary,
                    },
                    Err(error) => UiEvent::TurnFailed {
                        message: format!("{error:#}"),
                    },
                };
                if events.send(finished).is_err() {
                    break;
                }
            }
            UiCommand::SwitchModel(model) => {
                agent.set_model(model.clone());
                if events.send(UiEvent::ModelChanged(model)).is_err() {
                    break;
                }
            }
            UiCommand::SetAutoApprove(enabled) => {
                agent.set_auto_approve(enabled);
                if events.send(UiEvent::AutoApprove(enabled)).is_err() {
                    break;
                }
            }
            UiCommand::AddPreset { kind, args } => {
                let event = add_preset(&mut agent, &mut config, kind, &args).await;
                if events.send(event).is_err() {
                    break;
                }
            }
            UiCommand::Resume(path) => {
                let event = match resume_session(&mut agent, &path) {
                    Ok(label) => UiEvent::SessionChanged(label),
                    Err(error) => UiEvent::TurnFailed {
                        message: format!("{error:#}"),
                    },
                };
                if events.send(event).is_err() {
                    break;
                }
            }
            UiCommand::NewSession => {
                let event = match new_session(&mut agent) {
                    Ok(label) => UiEvent::SessionChanged(label),
                    Err(error) => UiEvent::TurnFailed {
                        message: format!("{error:#}"),
                    },
                };
                if events.send(event).is_err() {
                    break;
                }
            }
            UiCommand::Quit => break,
        }
    }
}

/// Apply one `/preset` request: update the config, discover models, switch.
async fn add_preset(
    agent: &mut Agent,
    config: &mut Config,
    kind: PresetKind,
    args: &[String],
) -> UiEvent {
    let parsed = match parse_preset(kind, args) {
        Ok(parsed) => parsed,
        Err(message) => return UiEvent::TurnFailed { message },
    };

    if kind == PresetKind::Jina {
        let Some(key) = parsed.api_key else {
            return UiEvent::TurnFailed {
                message: "missing Jina API key".to_string(),
            };
        };
        config.tools.jina_api_key = Some(key);
        let resolved = config.tools.resolved_jina_api_key();
        agent.set_jina_key(resolved);
        return match save_config(config) {
            Ok(()) => UiEvent::Status("Jina API key saved to the config".to_string()),
            Err(error) => UiEvent::TurnFailed {
                message: format!("{error:#}"),
            },
        };
    }

    let (name, base_url) = match kind {
        PresetKind::Opencode => ("opencode".to_string(), OPENCODE_BASE_URL.to_string()),
        PresetKind::Custom => (
            parsed.name.clone().unwrap_or_default(),
            parsed.base_url.clone().unwrap_or_default(),
        ),
        PresetKind::Jina => unreachable!("handled above"),
    };
    let provider_config = ProviderConfig {
        base_url: base_url.clone(),
        api_key: parsed.api_key.clone(),
        extra_headers: BTreeMap::new(),
        models: None,
    };
    let client = match OpenAiCompatClient::new(&provider_config) {
        Ok(client) => client,
        Err(error) => {
            return UiEvent::TurnFailed {
                message: format!("{error:#}"),
            }
        }
    };
    let discovered = match client.list_models().await {
        Ok(models) => models,
        Err(error) => {
            return UiEvent::TurnFailed {
                message: format!("model discovery failed for {base_url}: {error:#}"),
            }
        }
    };

    let entry = config
        .providers
        .entry(name.clone())
        .or_insert_with(|| provider_config.clone());
    entry.base_url = base_url;
    if parsed.api_key.is_some() {
        entry.api_key = parsed.api_key;
    }
    if !discovered.is_empty() {
        entry.models = Some(discovered.iter().map(model_config).collect());
    }
    if let Err(error) = save_config(config) {
        return UiEvent::TurnFailed {
            message: format!("{error:#}"),
        };
    }

    let models: Vec<String> = discovered.iter().map(|model| model.id.clone()).collect();
    let chosen = discovered
        .iter()
        .find(|model| model.supports_tools)
        .or_else(|| discovered.first());
    let switched_to = chosen.map(|model| model.id.clone());
    if let Some(model) = chosen {
        agent.set_context_tokens(model.context);
        agent.set_provider(client, model.id.clone());
    }
    UiEvent::PresetAdded {
        provider: name,
        models,
        switched_to,
    }
}

fn model_config(model: &RemoteModel) -> ModelConfig {
    ModelConfig {
        id: model.id.clone(),
        context: model.context,
        max_output: model.max_output,
        supports_tools: model.supports_tools,
    }
}

/// Persist the config to the user-level path.
fn save_config(config: &Config) -> Result<()> {
    let path = Config::global_path()
        .context("no global config path (APPDATA/XDG_CONFIG_HOME is not set)")?;
    config.save_to(&path)
}

fn resume_session(agent: &mut Agent, path: &Path) -> Result<String> {
    let history = SessionLog::load_messages(path)?;
    let session = SessionLog::open(path)?;
    agent.replace_history(history);
    agent.set_session(session);
    Ok(path.display().to_string())
}

fn new_session(agent: &mut Agent) -> Result<String> {
    let dir = default_session_dir();
    let name = format!("session-{}", unix_timestamp());
    let session = SessionLog::create(&dir, &name)?;
    let label = session.path().display().to_string();
    agent.reset(Some(session));
    Ok(label)
}

fn unix_timestamp() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0)
}
