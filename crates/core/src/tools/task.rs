//! `task` tool spec. The agent loop manages the background tasks itself.

use great_protocol::ToolSpec;
use serde_json::json;

pub fn spec() -> ToolSpec {
    ToolSpec {
        name: "task".into(),
        description: include_str!("../../prompts/tools/task.md")
            .trim()
            .to_string(),
        parameters: json!({
            "type": "object",
            "properties": {
                "op": {
                    "type": "string",
                    "enum": ["start", "log", "kill", "list"],
                    "description": "Operation to perform."
                },
                "command": {
                    "type": "string",
                    "description": "Command line for op=start."
                },
                "cwd": {
                    "type": "string",
                    "description": "Optional working directory for op=start."
                },
                "timeout_secs": {
                    "type": "integer",
                    "description": "Optional timeout for op=start; the task is killed when it expires."
                },
                "id": {
                    "type": "string",
                    "description": "Task id (for example t1) for op=log or op=kill."
                },
                "tail_lines": {
                    "type": "integer",
                    "description": "How many trailing log lines op=log returns (default 50)."
                }
            },
            "required": ["op"]
        }),
    }
}
