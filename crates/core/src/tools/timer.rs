//! `timer` tool spec. The agent loop performs the wait itself.

use great_protocol::ToolSpec;
use serde_json::json;

pub fn spec() -> ToolSpec {
    ToolSpec {
        name: "timer".into(),
        description: include_str!("../../prompts/tools/timer.md")
            .trim()
            .to_string(),
        parameters: json!({
            "type": "object",
            "properties": {
                "seconds": {
                    "type": "integer",
                    "description": "Maximum time to wait, in seconds."
                },
                "reason": {
                    "type": "string",
                    "description": "Why you are waiting (shown in the tool result)."
                }
            },
            "required": ["seconds"]
        }),
    }
}
