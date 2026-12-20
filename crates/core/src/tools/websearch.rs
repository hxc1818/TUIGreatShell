//! `websearch` tool: web search through s.jina.ai.

use anyhow::{bail, Context, Result};
use great_protocol::ToolSpec;
use serde_json::{json, Value};

use super::{str_arg, truncate_middle, ToolContext, ToolOutput};

const MAX_CHARS: usize = 40_000;
const SEARCH_URL: &str = "https://s.jina.ai/";

pub fn spec() -> ToolSpec {
    ToolSpec {
        name: "websearch".into(),
        description: include_str!("../../prompts/tools/websearch.md")
            .trim()
            .to_string(),
        parameters: json!({
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "description": "Search query."
                }
            },
            "required": ["query"]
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
    let query = str_arg(args, "query")?;
    let key = ctx.jina_key().context(
        "no Jina API key; set [tools] jina_api_key in the config or export JINA_API_KEY",
    )?;
    let client = reqwest::Client::builder()
        .build()
        .context("building HTTP client")?;
    let response = client
        .get(SEARCH_URL)
        .query(&[("q", query)])
        .bearer_auth(key)
        .send()
        .await
        .context("requesting s.jina.ai")?;
    let status = response.status();
    let text = response.text().await.context("reading search response")?;
    if !status.is_success() {
        bail!(
            "s.jina.ai returned {status}: {}",
            truncate_middle(&text, 500)
        );
    }
    Ok(truncate_middle(&text, MAX_CHARS))
}
