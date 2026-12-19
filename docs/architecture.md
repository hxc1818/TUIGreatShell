# Architecture

GreatShell is a Windows-first, single-user TUI agent shell written in Rust.

## Crates

- `great-protocol`: provider-neutral message IR (`Role`, `ContentPart`, `Message`) and `ToolSpec`.
- `great-core`: everything that is not terminal-specific.
- `great-tui`: the ratatui interface.
- `great-cli`: the `great` binary (`run` headless mode, `tui`).

## Agent loop

`great-core/src/agent` runs one conversation per `Agent`:

1. Drain queued wake events into context.
2. Prune old tool outputs if the conversation is large.
3. Self-compact if the conversation crosses the budget.
4. Stream a model response (tools attached).
5. Execute tool calls in order; append tool results.
6. If the model ends with text:
   - A queued wake event exists -> inject it and continue.
   - Background tasks are still running -> park until one wakes the agent.
   - Otherwise nudge the model to continue or call `call_finish`, at most 3 times.

`call_finish` is terminal. An agent that finished stays dormant but can be woken again (for example by a board mention or a child finishing).

## Wake bus

Every agent owns an unbounded channel of `WakeEvent`s:

- `task` exit / timeout / kill
- `timer` expiry
- subagent finished
- board mention
- parent message
- user message

Only running background tasks (and running children) count as live wake sources for parking. Unread board mentions do not keep an agent parked, but they do wake dormant agents. Wake events are injected at safe points (between model requests or tool calls), never mid-stream.

## Tools

Handled directly by the tool dispatcher: `read`, `write`, `edit`, `shell`, `fetch`, `websearch`.
Handled by the agent loop (need agent state): `task`, `timer`, `board`, `subagent`, `reread`, `todolist`, `call_finish`.

- `task`: background shell with ids (`t1`), captured logs, timeout, process-tree kill.
- `timer`: wait up to N seconds, woken early by other events.
- `board`: shared blackboards with per-agent access and `@name` mentions.
- `subagent`: spawn nested agents with inherited deny lists, board grants and injected context.
- `reread`: restore a pruned tool output in place by id.
- `todolist`: persistent todo state that survives compaction.
- `call_finish`: explicit completion.

Tool descriptions and all other prompts live in `crates/core/prompts/` and are embedded with `include_str!`.

## Swarm

`Swarm` (in `great-core/src/orchestrator`) is shared state for one session:

- Agent registry: id, unique two-to-three-word name, parent, depth, status, wake sender, join handle.
- Blackboards with per-agent `none/read/rw` access.
- Name allocator.
- Maximum nesting depth (default 2).

Permissions are subtractive: a subagent has the same tools as its parent unless the parent declares `deny`. Denials are inherited by grandchildren. Depth is checked against `max_depth`.

## Context management

Four layers, from cheap to expensive:

1. **Pruning** (`context::ContextManager::prune`): old tool results become stubs with ids like `#r7`. The most recent results, in-flight calls and `reread` receipts are never pruned.
2. **Restore** (`reread`): the original content is put back at its original position; the receipt stays at the bottom and restored content is protected from re-pruning.
3. **Self-compaction** (`Agent::compact`): at the budget trigger the agent itself rewrites older context as a structured handoff with an explicit token target; the harness verifies the result, keeps the most recent messages verbatim, and prunes further if the budget is still exceeded.
4. **Growth monitoring** (planned): re-read discipline, subagent-first rules and a second compaction with a tighter budget.

Explicitly rejected: embedding/vector memory (mem0 style) and summary-only compaction that loses the file being edited.

## Sessions

Append-only JSONL per session (`SessionEvent`: messages, notes). The full transcript is never destroyed by compaction; `--resume` reloads it. Default directory: `%APPDATA%\GreatShell\sessions`.

## Providers

OpenAI-compatible chat completions with streaming SSE. `custom` is any endpoint; `opencodego` is a preset pointing at a local OpenCode Go proxy. API keys may be `env:VAR` references.

## CI

No local Rust toolchain: GitHub Actions is the compiler. CI runs fmt, clippy (`-D warnings`), tests on Windows and Ubuntu, and a Windows release build; artifacts are published to the orphan `ci` branch and pulled with `scripts/ci-pull.ps1`.
