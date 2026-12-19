Run shell commands in the background and manage them by id.

- `op: "start"` with `command` (and optional `cwd`, `timeout_secs`) starts a task and returns its id (`t1`, `t2`, ...). You will be woken automatically when it exits; do not poll it.
- `op: "log"` with `id` returns the status plus the last `tail_lines` (default 50) of output.
- `op: "kill"` with `id` kills the task's process tree.
- `op: "list"` shows every task and its status.

Use this for long builds, test suites or servers instead of blocking on `shell`.
