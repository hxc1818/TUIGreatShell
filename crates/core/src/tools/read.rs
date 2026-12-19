//! `read` tool: read a file with line numbers.

use anyhow::{Context, Result};
use great_protocol::ToolSpec;
use serde_json::{json, Value};

use super::{str_arg, usize_arg, ToolContext, ToolOutput};

pub const NAME: &str = "read";

pub fn spec() -> ToolSpec {
    ToolSpec {
        name: NAME.into(),
        description: include_str!("../../prompts/tools/read.md")
            .trim()
            .to_string(),
        parameters: json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "File path, relative to the working directory or absolute."
                },
                "offset": {
                    "type": "integer",
                    "description": "1-based line number to start reading from."
                },
                "limit": {
                    "type": "integer",
                    "description": "Maximum number of lines to return (default 2000)."
                }
            },
            "required": ["path"]
        }),
    }
}

pub async fn run(args: Value, ctx: &ToolContext) -> ToolOutput {
    match run_inner(&args, ctx) {
        Ok(content) => ToolOutput::ok(content),
        Err(error) => ToolOutput::error(format!("{error:#}")),
    }
}

fn run_inner(args: &Value, ctx: &ToolContext) -> Result<String> {
    let path = ctx.resolve(str_arg(args, "path")?);
    let offset = usize_arg(args, "offset").unwrap_or(1).max(1);
    let limit = usize_arg(args, "limit").unwrap_or(2000);
    let bytes = std::fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
    let content = String::from_utf8_lossy(&bytes);
    let lines: Vec<&str> = content.lines().collect();
    let total = lines.len();
    let start = (offset - 1).min(total);
    let end = start.saturating_add(limit).min(total);
    let mut out = String::new();
    for (index, line) in lines[start..end].iter().enumerate() {
        out.push_str(&format!("{:>6}\t{}\n", start + index + 1, line));
    }
    if end < total {
        out.push_str(&format!(
            "... ({} lines total; continue with offset={})\n",
            total,
            end + 1
        ));
    }
    Ok(out)
}
