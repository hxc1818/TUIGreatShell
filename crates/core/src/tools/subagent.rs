//! `subagent` tool spec. The agent loop spawns and manages subagents itself.

use great_protocol::ToolSpec;
use serde_json::json;

pub fn spec() -> ToolSpec {
    ToolSpec {
        name: "subagent".into(),
        description: include_str!("../../prompts/tools/subagent.md")
            .trim()
            .to_string(),
        parameters: json!({
            "type": "object",
            "properties": {
                "op": {
                    "type": "string",
                    "enum": ["spawn", "list", "status", "cancel"],
                    "description": "Operation to perform."
                },
                "prompt": {
                    "type": "string",
                    "description": "Mission for op=spawn."
                },
                "model": {
                    "type": "string",
                    "description": "Optional model override for op=spawn (same provider)."
                },
                "deny": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Tools the subagent may not use (on top of inherited denials)."
                },
                "boards": {
                    "type": "object",
                    "description": "Board access for the subagent, e.g. { \"findings\": \"rw\" }.",
                    "additionalProperties": {
                        "type": "string",
                        "enum": ["none", "read", "rw"]
                    }
                },
                "context": {
                    "type": "object",
                    "description": "Material injected into the subagent's brief so it does not have to rediscover the project.",
                    "properties": {
                        "brief": { "type": "string" },
                        "files": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "properties": { "path": { "type": "string" } },
                                "required": ["path"]
                            }
                        },
                        "snippets": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "label": { "type": "string" },
                                    "text": { "type": "string" }
                                },
                                "required": ["label", "text"]
                            }
                        }
                    }
                },
                "id": {
                    "type": "string",
                    "description": "Agent id (for example agent:3) for op=status or op=cancel."
                }
            },
            "required": ["op"]
        }),
    }
}
