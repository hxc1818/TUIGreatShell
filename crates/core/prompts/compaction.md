You are compacting your own conversation context. Rewrite the older part of this conversation as a handoff note to your future self.

Budget: reduce the context to at most {{TARGET_TOKENS}} tokens. It is currently about {{CURRENT_TOKENS}} tokens, so at least {{MIN_REDUCTION}} tokens must go.

Token breakdown:
{{BREAKDOWN}}

Must survive verbatim:
- the user's goal and acceptance criteria
- the current todolist state
- decisions already made and why
- exact paths of files created or modified, and what changed
- errors encountered and how they were resolved
- open questions and the next concrete step
- user constraints and preferences

May be dropped:
- exploration that led nowhere
- superseded plans
- large tool outputs that can be re-read from disk
- resolved discussions

Rules:
- Preserve paths, identifiers, commands and error strings verbatim.
- Do not invent facts. Mark anything uncertain as uncertain.
- Write a compact handoff, not prose.
