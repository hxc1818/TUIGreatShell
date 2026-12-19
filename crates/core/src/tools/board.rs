//! `board` tool spec. The agent loop talks to the shared boards itself.

use great_protocol::ToolSpec;
use serde_json::json;

pub fn spec() -> ToolSpec {
    ToolSpec {
        name: "board".into(),
        description: include_str!("../../prompts/tools/board.md")
            .trim()
            .to_string(),
        parameters: json!({
            "type": "object",
            "properties": {
                "op": {
                    "type": "string",
                    "enum": ["create", "post", "read", "list"],
                    "description": "Operation to perform."
                },
                "board": {
                    "type": "string",
                    "description": "Board name."
                },
                "message": {
                    "type": "string",
                    "description": "Message text for op=post. Use @name to mention agents."
                },
                "since": {
                    "type": "integer",
                    "description": "Only return messages with a sequence number greater than this."
                }
            },
            "required": ["op"]
        }),
    }
}
