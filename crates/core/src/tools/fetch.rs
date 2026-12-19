//! `fetch` tool: read a URL as markdown through r.jina.ai.

use anyhow::{bail, Context, Result};
use great_protocol::ToolSpec;
use serde_json::{json, Value};

use super::{str_arg, truncate_middle, ToolContext, ToolOutput};

const MAX_CHARS: usize = 40_000;
const READER_BASE: &str = "https://r.jina.ai/";

pub fn spec() -> ToolSpec {
    ToolSpec {
        name: "fetch".into(),
        description: include_str!("../../prompts/tools/fetch.md")
            .trim()
            .to_string(),
        parameters: json!({
            "type": "object",
            "properties": {
                "url": {
                    "type": "string",
                    "description": "URL to read."
                }
            },
            "required": ["url"]
        }),
    }
}

pub async fn run(args: Value, ctx: &ToolContext) -> ToolOutput {
    match run_inner(&args, ctx).await {
        Ok(content) => ToolOutput::ok(content),
        Err(error) => ToolOutput::error(format!("{error:#}")),
    }
}

async fn run_inner(args: &Value, _ctx: &ToolContext) -> Result<String> {
    let url = str_arg(args, "url")?;
    let target = format!("{READER_BASE}{url}");
    let client = reqwest::Client::builder()
        .build()
        .context("building HTTP client")?;
    let mut request = client.get(&target);
    if let Some(key) = std::env::var("JINA_API_KEY")
        .ok()
        .filter(|key| !key.is_empty())
    {
        request = request.bearer_auth(key);
    }
    let response = request
        .send()
        .await
        .with_context(|| format!("fetching {target}"))?;
    let status = response.status();
    let text = response.text().await.context("reading reader response")?;
    if !status.is_success() {
        bail!(
            "r.jina.ai returned {status}: {}",
            truncate_middle(&text, 500)
        );
    }
    Ok(truncate_middle(&text, MAX_CHARS))
}
