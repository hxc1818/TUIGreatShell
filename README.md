# GreatShell

A fast, subagent-first TUI agent shell for the terminal. Written in Rust, Windows first.

- Binary: `great`
- Status: early development (M0)

## Why

- High-performance TUI rendering instead of redrawing everything on every token.
- Real subagent orchestration: nested agents, per-agent permissions, shared blackboards, background tasks and timers.
- Context management built for long coding sessions: deterministic pruning with in-place restore, and budgeted self-compaction.

## Build

The primary machine has no local Rust toolchain, so CI compiles everything:

- Every push to `main` runs fmt, clippy, tests (Windows + Linux) and a release build.
- Logs, test reports and the Windows binary are published to the orphan branch `ci`.
- Pull the latest results locally: `powershell -File scripts/ci-pull.ps1`

## Layout

```
crates/protocol   shared message and tool types
crates/core       agent runtime, providers, prompts, sessions
crates/tui        terminal UI (M2)
crates/cli        the `great` binary
```

All prompt templates live in `crates/core/prompts/`.

## Configuration

Copy `config.example.toml` to `%APPDATA%\GreatShell\config.toml` (global) or `.greatshell.toml` (project) and fill in your providers.

## Usage

```
great run "explain this repository" --provider opencodego --model glm-5.1
```
