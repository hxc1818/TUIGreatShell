//! `write` tool: write a whole file.

use anyhow::{Context, Result};
use great_protocol::ToolSpec;
use serde_json::{json, Value};

use super::{str_arg, ToolContext, ToolOutput};

pub const NAME: &str = "write";

pub fn spec() -> ToolSpec {
    ToolSpec {
        name: NAME.into(),
        description: include_str!("../../prompts/tools/write.md")
            .trim()
            .to_string(),
        parameters: json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "File path, relative to the working directory or absolute."
                },
                "content": {
                    "type": "string",
                    "description": "Full file content to write."
                }
            },
            "required": ["path", "content"]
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
    let content = str_arg(args, "content")?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
    }
    std::fs::write(&path, content).with_context(|| format!("writing {}", path.display()))?;
    Ok(format!(
        "wrote {} bytes to {}",
        content.len(),
        path.display()
    ))
}
