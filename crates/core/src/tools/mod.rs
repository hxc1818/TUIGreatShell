//! Built-in tools.

pub mod askuser;
pub mod board;
pub mod edit;
pub mod fetch;
pub mod finish;
pub mod read;
pub mod reread;
pub mod shell;
pub mod subagent;
pub mod task;
pub mod timer;
pub mod todolist;
pub mod websearch;
pub mod write;

use std::path::{Path, PathBuf};

use anyhow::{anyhow, Result};
use great_protocol::ToolSpec;
use serde_json::Value;

/// Execution context shared by all tools.
#[derive(Debug, Clone)]
pub struct ToolContext {
    pub cwd: PathBuf,
    /// Jina API key from the config, used by `fetch` and `websearch`.
    pub jina_api_key: Option<String>,
}

impl ToolContext {
    pub fn new(cwd: impl Into<PathBuf>) -> Self {
        Self {
            cwd: cwd.into(),
            jina_api_key: None,
        }
    }

    /// Attach a Jina API key.
    pub fn with_jina_key(mut self, key: Option<String>) -> Self {
        self.jina_api_key = key.filter(|key| !key.is_empty());
        self
    }

    /// The configured Jina key, falling back to the `JINA_API_KEY` env var.
    pub fn jina_key(&self) -> Option<String> {
        self.jina_api_key
            .clone()
            .filter(|key| !key.is_empty())
            .or_else(|| {
                std::env::var("JINA_API_KEY")
                    .ok()
                    .filter(|key| !key.is_empty())
            })
    }

    /// Resolve a path relative to the working directory.
    pub fn resolve(&self, path: &str) -> PathBuf {
        let path = Path::new(path);
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.cwd.join(path)
        }
    }
}

/// Result of running a tool.
#[derive(Debug, Clone)]
pub struct ToolOutput {
    pub content: String,
    pub is_error: bool,
}

impl ToolOutput {
    pub fn ok(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            is_error: false,
        }
    }

    pub fn error(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            is_error: true,
        }
    }
}

/// Every built-in tool spec.
pub fn specs() -> Vec<ToolSpec> {
    vec![
        read::spec(),
        write::spec(),
        edit::spec(),
        shell::spec(),
        task::spec(),
        timer::spec(),
        fetch::spec(),
        websearch::spec(),
        board::spec(),
        subagent::spec(),
        askuser::spec(),
        reread::spec(),
        todolist::spec(),
        finish::spec(),
    ]
}

/// Dispatch a tool call by name.
pub async fn execute(name: &str, args: Value, ctx: &ToolContext) -> ToolOutput {
    match name {
        "read" => read::run(args, ctx).await,
        "write" => write::run(args, ctx).await,
        "edit" => edit::run(args, ctx).await,
        "shell" => shell::run(args, ctx).await,
        "fetch" => fetch::run(args, ctx).await,
        "websearch" => websearch::run(args, ctx).await,
        "board" => ToolOutput::error("board is handled by the agent loop"),
        "subagent" => ToolOutput::error("subagent is handled by the agent loop"),
        "askuser" => ToolOutput::error("askuser is handled by the agent loop"),
        "task" => ToolOutput::error("task is handled by the agent loop"),
        "timer" => ToolOutput::error("timer is handled by the agent loop"),
        "reread" => ToolOutput::error("reread is handled by the agent loop"),
        "todolist" => ToolOutput::error("todolist is handled by the agent loop"),
        "call_finish" => ToolOutput::ok("turn finished"),
        other => ToolOutput::error(format!("unknown tool `{other}`")),
    }
}

/// Tools that require human approval before running.
pub fn needs_approval(name: &str) -> bool {
    matches!(name, "write" | "edit" | "shell")
}

/// Required string argument helper.
pub(crate) fn str_arg<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("missing string argument `{key}`"))
}

/// Optional integer argument helper.
pub(crate) fn usize_arg(args: &Value, key: &str) -> Option<usize> {
    args.get(key)
        .and_then(Value::as_u64)
        .map(|value| value as usize)
}

/// Keep the head and tail of a long output.
pub(crate) fn truncate_middle(text: &str, limit: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= limit {
        return text.to_string();
    }
    let head: String = chars[..limit / 2].iter().collect();
    let tail: String = chars[chars.len() - (limit - limit / 2)..].iter().collect();
    format!(
        "{head}\n... [{} chars truncated] ...\n{tail}",
        chars.len() - limit
    )
}
