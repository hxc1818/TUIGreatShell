# GreatShell

A fast, subagent-first agent shell for the terminal. Written in Rust, Windows first.

- Binary: `great`
- Status: early development

## Why

- High-performance terminal UI instead of redrawing everything on every token.
- Real subagent orchestration: nested agents, per-agent tool permissions, shared blackboards, background tasks and timers.
- Context management built for long coding sessions: deterministic pruning with in-place restore (`reread`), and budgeted self-compaction instead of blind summaries.

## Build

The primary machine has no local Rust toolchain, so CI compiles everything:

- Every push to `main` runs fmt, clippy, tests (Windows + Linux) and a Windows release build.
- Logs, test reports and the Windows binary are published to the orphan branch `ci`.
- Pull the latest results locally: `powershell -File scripts/ci-pull.ps1`
- The script prints the newest run directory and the path of `great-windows-x86_64.zip`.

## Layout

```
crates/protocol   shared message and tool types
crates/core       agent runtime, providers, tools, context, swarm, prompts, sessions
crates/tui        terminal UI
crates/cli        the `great` binary
```

Every prompt template lives in `crates/core/prompts/` (system prompt, cf nudge, compaction, subagent brief, per-tool descriptions) and is embedded through `crates/core/src/prompts.rs`. Nothing is inlined in code.

## Tools

`read`, `write`, `edit`, `shell`, `fetch` (through r.jina.ai), `websearch` (through s.jina.ai, needs `JINA_API_KEY`), `todolist`, `task` (background shell with ids and logs), `timer`, `board` (shared blackboards with @mentions), `subagent`, `reread`, `call_finish`.

## Configuration

Copy `config.example.toml` to `%APPDATA%\GreatShell\config.toml` (global) or `.greatshell.toml` (project).

- `custom`: any OpenAI-compatible endpoint (`base_url`, `api_key`, `models`).
- `opencodego`: preset pointing at a local OpenCode Go proxy (default `http://127.0.0.1:8787/v1`). A good zero-dependency option is `bizkut/opencode-proxy` (`OPENCODE_API_KEY` in `.env`, `npm start`); it also injects the session header that OpenCode Go needs for prompt caching.

API keys support `env:VAR` references so secrets stay out of config files. `websearch` reads `JINA_API_KEY` from the environment.

## Usage

```
great run "explain this repository" --provider opencodego --model glm-5.1
great tui --provider opencodego --model glm-5.1
```

`great run` is headless (streams text to stdout, tools to stderr, `--yes` auto-approves tool calls, `--resume <file.jsonl>` continues a session). `great tui` opens the interactive terminal UI.
