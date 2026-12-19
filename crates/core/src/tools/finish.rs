//! `call_finish` tool spec. The agent loop intercepts the call itself.

use great_protocol::ToolSpec;
use serde_json::json;

pub fn spec() -> ToolSpec {
    ToolSpec {
        name: "call_finish".into(),
        description: include_str!("../../prompts/tools/call_finish.md")
            .trim()
            .to_string(),
        parameters: json!({
            "type": "object",
            "properties": {
                "status": {
                    "type": "string",
                    "enum": ["done", "blocked", "failed"],
                    "description": "Outcome of the task."
                },
                "summary": {
                    "type": "string",
                    "description": "Short summary of what was done (returned to the parent for subagents)."
                }
            },
            "required": ["status", "summary"]
        }),
    }
}
