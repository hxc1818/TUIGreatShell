Maintain a todo list for multi-step work. The list persists for the whole session and survives context compaction.

- `op: "add"` with `items: [{ "title": "..." }]` appends new items.
- `op: "update"` with `items: [{ "id": 1, "status": "in_progress" | "pending" | "done" }]` changes items.
- `op: "list"` returns the current list.
- `op: "clear"` empties it.

Keep one item `in_progress` at a time and mark it `done` as soon as it is finished.
