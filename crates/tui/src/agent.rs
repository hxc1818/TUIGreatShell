//! Background task that owns the agent and executes UI requests.

use std::path::Path;

use anyhow::Result;
use great_core::{
    agent::Agent,
    session::{default_session_dir, SessionLog},
};
use tokio::sync::mpsc;

use crate::app::{UiCommand, UiEvent};

/// Drive the agent loop until the UI channel closes.
pub async fn run_agent(
    mut agent: Agent,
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
