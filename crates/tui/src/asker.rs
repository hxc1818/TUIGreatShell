//! Question bridge between the agent and the terminal UI.

use std::{future::Future, pin::Pin};

use great_core::asker::{AskRequest, Asker};
use tokio::sync::{mpsc, oneshot};

use crate::app::UiEvent;

/// Routes questions to the UI and waits for the user's answer.
#[derive(Clone)]
pub struct TuiAsker {
    events: mpsc::UnboundedSender<UiEvent>,
}

impl TuiAsker {
    pub fn new(events: mpsc::UnboundedSender<UiEvent>) -> Self {
        Self { events }
    }
}

impl Asker for TuiAsker {
    fn ask<'a>(
        &'a self,
        request: &'a AskRequest,
    ) -> Pin<Box<dyn Future<Output = Option<String>> + Send + 'a>> {
        Box::pin(async move {
            let (reply, answer) = oneshot::channel();
            let event = UiEvent::Question {
                request: request.clone(),
                reply,
            };
            if self.events.send(event).is_err() {
                return None;
            }
            // The sender is dropped if the UI quits first; that means no answer.
            answer.await.unwrap_or(None)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn routes_the_question_to_the_ui_and_returns_the_answer() {
        let (events, mut received) = mpsc::unbounded_channel();
        let asker = TuiAsker::new(events);
        let request = AskRequest {
            question: "continue?".to_string(),
            options: Some(vec!["yes".to_string(), "no".to_string()]),
        };
        let asking = asker.ask(&request);
        let answering = async {
            match received.recv().await {
                Some(UiEvent::Question { reply, .. }) => {
                    let _ = reply.send(Some("yes".to_string()));
                }
                _ => panic!("expected a question event"),
            }
        };
        let (answer, ()) = tokio::join!(asking, answering);
        assert_eq!(answer, Some("yes".to_string()));
    }

    #[tokio::test]
    async fn a_dropped_reply_means_no_answer() {
        let (events, mut received) = mpsc::unbounded_channel();
        let asker = TuiAsker::new(events);
        let request = AskRequest {
            question: "continue?".to_string(),
            options: None,
        };
        let asking = asker.ask(&request);
        let answering = async {
            match received.recv().await {
                Some(UiEvent::Question { reply, .. }) => drop(reply),
                _ => panic!("expected a question event"),
            }
        };
        let (answer, ()) = tokio::join!(asking, answering);
        assert_eq!(answer, None);
    }
}
