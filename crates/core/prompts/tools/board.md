Shared blackboard for messages between agents.

- `op: "create"` with `board` creates a board; you get read-write access.
- `op: "post"` with `board` and `message` posts a message. `@name` mentions notify the mentioned agents that have read access.
- `op: "read"` with `board` returns messages after `since` (a sequence number, default 0).
- `op: "list"` shows the boards you can read.

Use it to talk to subagents (mention them) and to leave shared notes. Unread mentions do not keep you parked; they wake you when they arrive.
