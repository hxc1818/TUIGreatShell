//! Background task that owns the agent and executes UI requests.

use great_core::agent::Agent;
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
            UiCommand::Quit => break,
        }
    }
}
