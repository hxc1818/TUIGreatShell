//! OpenAI-compatible chat completions client (streaming SSE).

use std::collections::BTreeMap;

use anyhow::{bail, Context, Result};
use futures::StreamExt;
use great_protocol::{ContentPart, Message, Role, ToolSpec};
use serde_json::{json, Value};

use crate::config::ProviderConfig;

use super::{AssistantTurn, ChatRequest, StreamEvent, ToolCallRequest, Usage};

/// Client for any OpenAI-compatible `/chat/completions` endpoint.
#[derive(Clone)]
pub struct OpenAiCompatClient {
    http: reqwest::Client,
    base_url: String,
    api_key: Option<String>,
    extra_headers: BTreeMap<String, String>,
}

impl OpenAiCompatClient {
    pub fn new(config: &ProviderConfig) -> Result<Self> {
        let http = reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(30))
            .build()
            .context("building HTTP client")?;
        Ok(Self {
            http,
            base_url: config.base_url.trim_end_matches('/').to_string(),
            api_key: config.resolved_api_key(),
            extra_headers: config.extra_headers.clone(),
        })
    }

    /// Stream a chat completion, invoking `on_event` for every delta.
    pub async fn stream_chat<F>(
        &self,
        request: ChatRequest,
        mut on_event: F,
    ) -> Result<AssistantTurn>
    where
        F: FnMut(StreamEvent),
    {
        let mut body = json!({
            "model": request.model.clone(),
            "messages": to_api_messages(&request.messages),
            "stream": true,
            "stream_options": { "include_usage": true },
        });
        if !request.tools.is_empty() {
            body["tools"] = to_api_tools(&request.tools);
        }
        if let Some(temperature) = request.temperature {
            body["temperature"] = json!(temperature);
        }
        if let Some(max_tokens) = request.max_tokens {
            body["max_tokens"] = json!(max_tokens);
        }

        let mut builder = self
            .http
            .post(format!("{}/chat/completions", self.base_url))
            .json(&body);
        if let Some(key) = &self.api_key {
            builder = builder.bearer_auth(key);
        }
        for (name, value) in &self.extra_headers {
            builder = builder.header(name.as_str(), value.as_str());
        }

        let response = builder
            .send()
            .await
            .context("sending chat completion request")?;
        let status = response.status();
        if !status.is_success() {
            let text = response.text().await.unwrap_or_default();
            bail!("provider returned {status}: {text}");
        }

        let mut turn = AssistantTurn::default();
        let mut tool_calls: Vec<ToolCallAccumulator> = Vec::new();
        let mut buffer = String::new();
        let stream = response.bytes_stream();
        tokio::pin!(stream);

        while let Some(chunk) = stream.next().await {
            let chunk = chunk.context("reading response stream")?;
            buffer.push_str(&String::from_utf8_lossy(&chunk));
            while let Some(newline) = buffer.find('\n') {
                let line: String = buffer.drain(..=newline).collect();
                let line = line.trim_end_matches(|c| c == '\r' || c == '\n');
                let Some(data) = line.strip_prefix("data:") else {
                    continue;
                };
                let data = data.trim();
                if data.is_empty() || data == "[DONE]" {
                    continue;
                }
                let value: Value = serde_json::from_str(data)
                    .with_context(|| format!("parsing SSE payload: {data}"))?;
                handle_chunk(&value, &mut turn, &mut tool_calls, &mut on_event)?;
            }
        }

        turn.tool_calls = tool_calls
            .into_iter()
            .filter(|call| !call.name.is_empty())
            .map(|call| ToolCallRequest {
                id: call.id,
                name: call.name,
                arguments: call.arguments,
            })
            .collect();

        Ok(turn)
    }
}

#[derive(Debug, Default)]
struct ToolCallAccumulator {
    id: String,
    name: String,
    arguments: String,
}

fn handle_chunk<F>(
    value: &Value,
    turn: &mut AssistantTurn,
    tool_calls: &mut Vec<ToolCallAccumulator>,
    on_event: &mut F,
) -> Result<()>
where
    F: FnMut(StreamEvent),
{
    if let Some(usage) = value.get("usage").filter(|usage| !usage.is_null()) {
        let usage: Usage = serde_json::from_value(usage.clone()).context("parsing usage")?;
        turn.usage = Some(usage);
    }

    let Some(choice) = value.get("choices").and_then(|choices| choices.get(0)) else {
        return Ok(());
    };

    if let Some(reason) = choice.get("finish_reason").and_then(Value::as_str) {
        turn.finish_reason = Some(reason.to_string());
        on_event(StreamEvent::Finished {
            finish_reason: Some(reason.to_string()),
            usage: turn.usage,
        });
    }

    let Some(delta) = choice.get("delta") else {
        return Ok(());
    };

    if let Some(content) = delta.get("content").and_then(Value::as_str) {
        if !content.is_empty() {
            turn.text.push_str(content);
            on_event(StreamEvent::TextDelta(content.to_string()));
        }
    }

    if let Some(reasoning) = delta.get("reasoning_content").and_then(Value::as_str) {
        if !reasoning.is_empty() {
            turn.reasoning.push_str(reasoning);
            on_event(StreamEvent::ReasoningDelta(reasoning.to_string()));
        }
    }

    if let Some(calls) = delta.get("tool_calls").and_then(Value::as_array) {
        for call in calls {
            let index = call.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
            while tool_calls.len() <= index {
                tool_calls.push(ToolCallAccumulator::default());
            }
            let accumulator = &mut tool_calls[index];
            if let Some(id) = call.get("id").and_then(Value::as_str) {
                accumulator.id = id.to_string();
            }
            if let Some(name) = call.pointer("/function/name").and_then(Value::as_str) {
                accumulator.name.push_str(name);
            }
            if let Some(arguments) = call.pointer("/function/arguments").and_then(Value::as_str) {
                accumulator.arguments.push_str(arguments);
            }
            on_event(StreamEvent::ToolCallDelta {
                index: index as u32,
                id: call.get("id").and_then(Value::as_str).map(str::to_string),
                name: call
                    .pointer("/function/name")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                arguments: call
                    .pointer("/function/arguments")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
            });
        }
    }

    Ok(())
}

fn to_api_tools(tools: &[ToolSpec]) -> Value {
    Value::Array(
        tools
            .iter()
            .map(|tool| {
                json!({
                    "type": "function",
                    "function": {
                        "name": tool.name,
                        "description": tool.description,
                        "parameters": tool.parameters,
                    }
                })
            })
            .collect(),
    )
}

fn to_api_messages(messages: &[Message]) -> Value {
    let mut out = Vec::new();
    for message in messages {
        match message.role {
            Role::System | Role::User => {
                out.push(json!({
                    "role": role_name(message.role),
                    "content": message.text(),
                }));
            }
            Role::Assistant => {
                let text = message.text();
                let calls: Vec<Value> = message
                    .parts
                    .iter()
                    .filter_map(|part| match part {
                        ContentPart::ToolCall {
                            id,
                            name,
                            arguments,
                        } => Some(json!({
                            "id": id,
                            "type": "function",
                            "function": {
                                "name": name,
                                "arguments": arguments.to_string(),
                            }
                        })),
                        _ => None,
                    })
                    .collect();
                let mut object = serde_json::Map::new();
                object.insert("role".into(), json!("assistant"));
                if !text.is_empty() {
                    object.insert("content".into(), json!(text));
                }
                if !calls.is_empty() {
                    object.insert("tool_calls".into(), Value::Array(calls));
                }
                out.push(Value::Object(object));
            }
            Role::Tool => {
                for part in &message.parts {
                    if let ContentPart::ToolResult {
                        call_id,
                        content,
                        is_error,
                    } = part
                    {
                        let content = if *is_error {
                            format!("[tool error] {content}")
                        } else {
                            content.clone()
                        };
                        out.push(json!({
                            "role": "tool",
                            "tool_call_id": call_id,
                            "content": content,
                        }));
                    }
                }
            }
        }
    }
    Value::Array(out)
}

fn role_name(role: Role) -> &'static str {
    match role {
        Role::System => "system",
        Role::User => "user",
        Role::Assistant => "assistant",
        Role::Tool => "tool",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accumulates_tool_call_deltas() {
        let mut turn = AssistantTurn::default();
        let mut calls = Vec::new();
        let mut events = Vec::new();
        let mut on_event = |event| events.push(event);

        let first = json!({
            "choices": [{
                "delta": {
                    "tool_calls": [{
                        "index": 0,
                        "id": "call_1",
                        "function": { "name": "read", "arguments": "{\"path\":" }
                    }]
                }
            }]
        });
        handle_chunk(&first, &mut turn, &mut calls, &mut on_event).expect("first chunk");

        let second = json!({
            "choices": [{
                "delta": {
                    "tool_calls": [{
                        "index": 0,
                        "function": { "arguments": "\"src/lib.rs\"}" }
                    }]
                }
            }]
        });
        handle_chunk(&second, &mut turn, &mut calls, &mut on_event).expect("second chunk");

        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].id, "call_1");
        assert_eq!(calls[0].name, "read");
        assert_eq!(calls[0].arguments, "{\"path\":\"src/lib.rs\"}");
        assert_eq!(events.len(), 2);
    }
}
