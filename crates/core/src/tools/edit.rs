//! `edit` tool: exact string replacement in a file.

use anyhow::{bail, Context, Result};
use great_protocol::ToolSpec;
use serde_json::{json, Value};

use super::{str_arg, ToolContext, ToolOutput};

pub const NAME: &str = "edit";

pub fn spec() -> ToolSpec {
    ToolSpec {
        name: NAME.into(),
        description: include_str!("../../prompts/tools/edit.md")
            .trim()
            .to_string(),
        parameters: json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "File path, relative to the working directory or absolute."
                },
                "old_string": {
                    "type": "string",
                    "description": "Exact text to replace. Must be unique unless replace_all is true."
                },
                "new_string": {
                    "type": "string",
                    "description": "Replacement text."
                },
                "replace_all": {
                    "type": "boolean",
                    "description": "Replace every occurrence instead of requiring a unique match."
                }
            },
            "required": ["path", "old_string", "new_string"]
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
    let old_string = str_arg(args, "old_string")?;
    let new_string = str_arg(args, "new_string")?;
    if old_string == new_string {
        bail!("old_string and new_string are identical");
    }
    let replace_all = args
        .get("replace_all")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let content =
        std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    let matches = content.matches(old_string).count();
    if matches == 0 {
        bail!("old_string not found in {}", path.display());
    }
    if matches > 1 && !replace_all {
        bail!(
            "old_string matches {matches} times in {}; add more context or set replace_all",
            path.display()
        );
    }
    let updated = if replace_all {
        content.replace(old_string, new_string)
    } else {
        content.replacen(old_string, new_string, 1)
    };
    std::fs::write(&path, updated).with_context(|| format!("writing {}", path.display()))?;
    let replacements = if replace_all { matches } else { 1 };
    Ok(format!(
        "edited {} ({replacements} replacement(s))",
        path.display()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn requires_a_unique_match() {
        let dir = std::env::temp_dir();
        let name = format!("great-edit-test-{}.txt", std::process::id());
        let path = dir.join(&name);
        std::fs::write(&path, "alpha beta alpha").expect("write fixture");
        let context = ToolContext::new(dir);

        let args = serde_json::json!({
            "path": name,
            "old_string": "alpha",
            "new_string": "gamma"
        });
        let output = run(args, &context).await;
        assert!(output.is_error, "ambiguous edit must fail");

        let args = serde_json::json!({
            "path": name,
            "old_string": "alpha",
            "new_string": "gamma",
            "replace_all": true
        });
        let output = run(args, &context).await;
        assert!(!output.is_error, "{}", output.content);
        assert_eq!(
            std::fs::read_to_string(&path).expect("read back"),
            "gamma beta gamma"
        );
        let _ = std::fs::remove_file(&path);
    }
}
