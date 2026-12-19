//! `reread` tool spec. The agent loop performs the in-place restore itself.

use great_protocol::ToolSpec;
use serde_json::json;

pub fn spec() -> ToolSpec {
    ToolSpec {
        name: "reread".into(),
        description: include_str!("../../prompts/tools/reread.md")
            .trim()
            .to_string(),
        parameters: json!({
            "type": "object",
            "properties": {
                "id": {
                    "type": "string",
                    "description": "Pruned id shown in a stub, for example #r7."
                }
            },
            "required": ["id"]
        }),
    }
}
