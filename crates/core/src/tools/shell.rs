//! `shell` tool: run a command in the working directory.

use std::time::Duration;

use anyhow::{Context, Result};
use great_protocol::ToolSpec;
use serde_json::{json, Value};
use tokio::process::Command;

use super::{str_arg, truncate_middle, ToolContext, ToolOutput};

const MAX_OUTPUT_CHARS: usize = 30_000;
const DEFAULT_TIMEOUT_SECS: u64 = 120;

pub const NAME: &str = "shell";

pub fn spec() -> ToolSpec {
    ToolSpec {
        name: NAME.into(),
        description: include_str!("../../prompts/tools/shell.md")
            .trim()
            .to_string(),
        parameters: json!({
            "type": "object",
            "properties": {
                "command": {
                    "type": "string",
                    "description": "Command line to run (PowerShell on Windows, sh elsewhere)."
                },
                "cwd": {
                    "type": "string",
                    "description": "Optional working directory for the command."
                },
                "timeout_secs": {
                    "type": "integer",
                    "description": "Optional timeout in seconds (default 120). The process is killed when it expires."
                }
            },
            "required": ["command"]
        }),
    }
}

pub async fn run(args: Value, ctx: &ToolContext) -> ToolOutput {
    match run_inner(&args, ctx).await {
        Ok(content) => ToolOutput::ok(content),
        Err(error) => ToolOutput::error(format!("{error:#}")),
    }
}

async fn run_inner(args: &Value, ctx: &ToolContext) -> Result<String> {
    let command = str_arg(args, "command")?;
    let cwd = match args.get("cwd").and_then(Value::as_str) {
        Some(cwd) => ctx.resolve(cwd),
        None => ctx.cwd.clone(),
    };
    let timeout_secs = args
        .get("timeout_secs")
        .and_then(Value::as_u64)
        .unwrap_or(DEFAULT_TIMEOUT_SECS);

    let mut process = if cfg!(windows) {
        let mut process = Command::new("powershell");
        process.args(["-NoProfile", "-NonInteractive", "-Command"]);
        process.arg(format!(
            "[Console]::OutputEncoding = [System.Text.Encoding]::UTF8; $OutputEncoding = [System.Text.Encoding]::UTF8; {command}"
        ));
        process
    } else {
        let mut process = Command::new("sh");
        process.args(["-c", command]);
        process
    };
    process.current_dir(&cwd).kill_on_drop(true);

    let output =
        match tokio::time::timeout(Duration::from_secs(timeout_secs), process.output()).await {
            Err(_) => {
                return Ok(format!(
                    "command timed out after {timeout_secs}s and was killed"
                ))
            }
            Ok(result) => result.with_context(|| format!("running shell in {}", cwd.display()))?,
        };

    let code = output.status.code().unwrap_or(-1);
    let stdout = truncate_middle(&String::from_utf8_lossy(&output.stdout), MAX_OUTPUT_CHARS);
    let stderr = truncate_middle(&String::from_utf8_lossy(&output.stderr), MAX_OUTPUT_CHARS);
    Ok(format!(
        "exit code: {code}\n--- stdout ---\n{stdout}\n--- stderr ---\n{stderr}"
    ))
}
