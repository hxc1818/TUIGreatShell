Spawn and manage subagents that work in parallel with you.

- `op: "spawn"` with `prompt` starts a subagent. You will be woken when it finishes; do not poll it.
  - `context` injects material into its brief: `brief`, `files` (paths, read at spawn time) and `snippets`.
  - `deny` removes tools for it (inherited denials also apply).
  - `boards` grants it board access, e.g. `{ "findings": "rw" }`.
  - `model` overrides the model id (same provider).
- `op: "list"` shows your subagents and their status.
- `op: "status"` with `id` shows one subagent.
- `op: "cancel"` with `id` aborts it.

Give each subagent a self-contained mission and the context it needs: it starts with a fresh conversation and cannot see yours.
