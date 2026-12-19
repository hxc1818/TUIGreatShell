End the current turn. Call this when the task is complete, blocked, or failed.

- `status`: `done`, `blocked`, or `failed`.
- `summary`: a short summary of the outcome (for subagents this is the result returned to the parent).

Never call this in the middle of a task: if you are still working, just continue (you will be resumed automatically). If you end a message without calling it, you will be nudged.
