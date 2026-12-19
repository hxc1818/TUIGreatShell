//! All prompt templates are embedded from `crates/core/prompts/`.

pub const SYSTEM: &str = include_str!("../prompts/system.md");
pub const NUDGE_CALL_FINISH: &str = include_str!("../prompts/nudge_call_finish.md");
pub const COMPACTION: &str = include_str!("../prompts/compaction.md");
pub const GROWTH_WARNING: &str = include_str!("../prompts/growth_warning.md");
pub const SUBAGENT_BRIEF: &str = include_str!("../prompts/subagent_brief.md");
