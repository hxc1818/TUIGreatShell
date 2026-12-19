# Agent notes for GreatShell

- No local Rust toolchain: CI is the compiler. Push to `main` and pull results with `scripts/ci-pull.ps1`.
- Workspace layout: `crates/protocol`, `crates/core`, `crates/tui`, `crates/cli` (binary `great`).
- EVERY prompt template lives in `crates/core/prompts/` and is embedded through `crates/core/src/prompts.rs`. Never inline prompts in code.
- Keep provider-specific logic inside `crates/core/src/provider/`.
- Windows first: use UTF-8 output handling and Job Objects for child processes.
- Prefer small, compile-safe changes; a CI round trip is expensive.
