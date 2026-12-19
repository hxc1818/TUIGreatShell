//! Tool approval policy.

use std::future::Future;
use std::pin::Pin;

use serde_json::Value;

/// A tool invocation awaiting approval.
#[derive(Debug, Clone)]
pub struct ApprovalRequest {
    pub tool: String,
    pub arguments: Value,
}

/// What to do with a tool invocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalDecision {
    AllowOnce,
    AllowAlways,
    Deny,
}

/// Decides whether a tool invocation may run.
pub trait Approver: Send + Sync {
    fn decide<'a>(
        &'a self,
        request: &'a ApprovalRequest,
    ) -> Pin<Box<dyn Future<Output = ApprovalDecision> + Send + 'a>>;
}

/// Approves or denies everything with a fixed decision.
#[derive(Debug, Clone, Copy)]
pub struct AutoApprover(pub ApprovalDecision);

impl Approver for AutoApprover {
    fn decide<'a>(
        &'a self,
        _request: &'a ApprovalRequest,
    ) -> Pin<Box<dyn Future<Output = ApprovalDecision> + Send + 'a>> {
        Box::pin(async move { self.0 })
    }
}

/// Asks the user on stdin (blocking read moved off the async thread).
#[derive(Debug, Clone, Copy, Default)]
pub struct StdinApprover;

impl Approver for StdinApprover {
    fn decide<'a>(
        &'a self,
        request: &'a ApprovalRequest,
    ) -> Pin<Box<dyn Future<Output = ApprovalDecision> + Send + 'a>> {
        Box::pin(async move {
            let tool = request.tool.clone();
            let arguments = request.arguments.to_string();
            tokio::task::spawn_blocking(move || {
                use std::io::{BufRead, Write};
                let mut stderr = std::io::stderr();
                let _ = writeln!(stderr, "\n[approval] {tool} {arguments}");
                let _ = writeln!(
                    stderr,
                    "  y = allow once, a = always allow this tool, anything else = deny"
                );
                let _ = write!(stderr, "> ");
                let _ = stderr.flush();
                let mut line = String::new();
                if std::io::stdin().lock().read_line(&mut line).is_err() {
                    return ApprovalDecision::Deny;
                }
                match line.trim().to_ascii_lowercase().as_str() {
                    "y" | "yes" => ApprovalDecision::AllowOnce,
                    "a" | "always" => ApprovalDecision::AllowAlways,
                    _ => ApprovalDecision::Deny,
                }
            })
            .await
            .unwrap_or(ApprovalDecision::Deny)
        })
    }
}
