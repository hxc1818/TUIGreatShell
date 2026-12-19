//! `askuser` tool spec. The agent loop asks the human itself.

use anyhow::{anyhow, Result};
use great_protocol::ToolSpec;
use serde_json::{json, Value};

use crate::asker::AskRequest;

pub const NAME: &str = "askuser";

pub fn spec() -> ToolSpec {
    ToolSpec {
        name: NAME.into(),
        description: include_str!("../../prompts/tools/askuser.md")
            .trim()
            .to_string(),
        parameters: json!({
            "type": "object",
            "properties": {
                "question": {
                    "type": "string",
                    "description": "The question to ask the human."
                },
                "options": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Optional suggested answers; the human can still answer freely."
                }
            },
            "required": ["question"]
        }),
    }
}

/// Parse tool arguments into an [`AskRequest`].
pub fn request(args: &Value) -> Result<AskRequest> {
    let question = args
        .get("question")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("askuser requires `question`"))?;
    let options = args
        .get("options")
        .and_then(Value::as_array)
        .map(|options| {
            options
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .filter(|options| !options.is_empty());
    Ok(AskRequest {
        question: question.to_string(),
        options,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_question_and_options() {
        let request = request(&json!({
            "question": "Which database?",
            "options": ["sqlite", "postgres"]
        }))
        .expect("request");
        assert_eq!(request.question, "Which database?");
        assert_eq!(
            request.options,
            Some(vec!["sqlite".to_string(), "postgres".to_string()])
        );
    }

    #[test]
    fn a_missing_question_is_an_error() {
        assert!(request(&json!({})).is_err());
    }

    #[test]
    fn empty_options_are_dropped() {
        let request =
            request(&json!({ "question": "Continue?", "options": [] })).expect("request");
        assert_eq!(request.options, None);
    }
}
