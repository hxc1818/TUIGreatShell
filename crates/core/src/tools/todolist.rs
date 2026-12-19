//! `todolist` tool: the agent's persistent task list.

use anyhow::{bail, Result};
use great_protocol::ToolSpec;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub const NAME: &str = "todolist";

pub fn spec() -> ToolSpec {
    ToolSpec {
        name: NAME.into(),
        description: include_str!("../../prompts/tools/todolist.md")
            .trim()
            .to_string(),
        parameters: json!({
            "type": "object",
            "properties": {
                "op": {
                    "type": "string",
                    "enum": ["add", "update", "list", "clear"],
                    "description": "Operation to perform."
                },
                "items": {
                    "type": "array",
                    "description": "Items for add (title) or update (id plus status and/or title).",
                    "items": {
                        "type": "object",
                        "properties": {
                            "id": { "type": "integer" },
                            "title": { "type": "string" },
                            "status": {
                                "type": "string",
                                "enum": ["pending", "in_progress", "done"]
                            }
                        }
                    }
                }
            },
            "required": ["op"]
        }),
    }
}

/// Status of one todo item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TodoStatus {
    Pending,
    InProgress,
    Done,
}

impl TodoStatus {
    fn marker(self) -> &'static str {
        match self {
            TodoStatus::Pending => "[ ]",
            TodoStatus::InProgress => "[~]",
            TodoStatus::Done => "[x]",
        }
    }
}

/// One todo item.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TodoItem {
    pub id: u64,
    pub title: String,
    pub status: TodoStatus,
}

/// The agent's todo list state.
#[derive(Debug, Clone)]
pub struct TodoList {
    items: Vec<TodoItem>,
    next_id: u64,
}

impl Default for TodoList {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            next_id: 1,
        }
    }
}

impl TodoList {
    /// Apply one tool call and return the rendered list.
    pub fn apply(&mut self, args: &Value) -> Result<String> {
        let op = args.get("op").and_then(Value::as_str).unwrap_or("list");
        match op {
            "add" => {
                let items = args
                    .get("items")
                    .and_then(Value::as_array)
                    .ok_or_else(|| anyhow::anyhow!("add requires `items`"))?;
                for item in items {
                    let title = item
                        .get("title")
                        .and_then(Value::as_str)
                        .ok_or_else(|| anyhow::anyhow!("each added item needs a title"))?;
                    let id = self.next_id;
                    self.next_id += 1;
                    self.items.push(TodoItem {
                        id,
                        title: title.to_string(),
                        status: TodoStatus::Pending,
                    });
                }
            }
            "update" => {
                let items = args
                    .get("items")
                    .and_then(Value::as_array)
                    .ok_or_else(|| anyhow::anyhow!("update requires `items`"))?;
                for item in items {
                    let id = item
                        .get("id")
                        .and_then(Value::as_u64)
                        .ok_or_else(|| anyhow::anyhow!("each updated item needs an id"))?;
                    let entry = self
                        .items
                        .iter_mut()
                        .find(|entry| entry.id == id)
                        .ok_or_else(|| anyhow::anyhow!("unknown todo id {id}"))?;
                    if let Some(status) = item.get("status").and_then(Value::as_str) {
                        entry.status = match status {
                            "pending" => TodoStatus::Pending,
                            "in_progress" => TodoStatus::InProgress,
                            "done" => TodoStatus::Done,
                            other => bail!("unknown todo status `{other}`"),
                        };
                    }
                    if let Some(title) = item.get("title").and_then(Value::as_str) {
                        entry.title = title.to_string();
                    }
                }
            }
            "clear" => self.items.clear(),
            "list" => {}
            other => bail!("unknown todolist op `{other}`"),
        }
        Ok(self.render())
    }

    /// Human-readable rendering used in tool results.
    pub fn render(&self) -> String {
        if self.items.is_empty() {
            return "(todolist is empty)".to_string();
        }
        let mut out = String::new();
        for item in &self.items {
            out.push_str(&format!(
                "{}. {} {}\n",
                item.id,
                item.status.marker(),
                item.title
            ));
        }
        out
    }

    /// The current items.
    pub fn items(&self) -> &[TodoItem] {
        &self.items
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_update_and_render() {
        let mut list = TodoList::default();
        list.apply(&json!({ "op": "add", "items": [{ "title": "first" }, { "title": "second" }] }))
            .expect("add");
        list.apply(&json!({ "op": "update", "items": [{ "id": 1, "status": "done" }] }))
            .expect("update");
        let rendered = list.render();
        assert!(rendered.contains("1. [x] first"));
        assert!(rendered.contains("2. [ ] second"));
    }

    #[test]
    fn unknown_id_is_an_error() {
        let mut list = TodoList::default();
        assert!(list
            .apply(&json!({ "op": "update", "items": [{ "id": 99, "status": "done" }] }))
            .is_err());
    }
}
