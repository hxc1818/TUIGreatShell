//! Approval bridge between the agent and the terminal UI.

use std::{future::Future, pin::Pin};

use great_core::approval::{ApprovalDecision, ApprovalRequest, Approver};
use tokio::sync::{mpsc, oneshot};

use crate::app::UiEvent;

/// Routes approval requests to the UI and waits for the user's answer.
#[derive(Clone)]
pub struct TuiApprover {
    events: mpsc::UnboundedSender<UiEvent>,
}

impl TuiApprover {
    pub fn new(events: mpsc::UnboundedSender<UiEvent>) -> Self {
        Self { events }
    }
}

impl Approver for TuiApprover {
    fn decide<'a>(
        &'a self,
        request: &'a ApprovalRequest,
    ) -> Pin<Box<dyn Future<Output = ApprovalDecision> + Send + 'a>> {
        Box::pin(async move {
            let (reply, decision) = oneshot::channel();
            let event = UiEvent::Approval {
                request: request.clone(),
                reply,
            };
            if self.events.send(event).is_err() {
                return ApprovalDecision::Deny;
            }
            // The sender is dropped if the UI quits first; deny in that case.
            decision.await.unwrap_or(ApprovalDecision::Deny)
        })
    }
}
