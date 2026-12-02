//! Which providers have been tested with Telchar. Telchar ships many
//! providers; only these have been run end to end by the project. Everyone
//! else's are tagged untested in the pickers and `telchar auth list`.
//!
//! To mark a provider verified, add its id to [`VERIFIED`] in a pull
//! request that links the issue confirming it.

/// The providers tested with Telchar: Anthropic (API key), Claude Code
/// (Claude Pro/Max), Fireworks and oMLX.
pub const VERIFIED: &[&str] = &["anthropic", "claude-agent", "fireworks", "omlx"];

/// The project's repository.
pub const REPO: &str = "https://github.com/reka18/telchar-code";

/// The tag shown beside an untested provider.
pub const TAG: &str = "untested";

/// Whether `pid` has been tested with Telchar.
pub fn verified(pid: &str) -> bool {
    VERIFIED.contains(&pid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_tested_providers_are_verified() {
        for p in ["anthropic", "claude-agent", "fireworks", "omlx"] {
            assert!(verified(p), "{p}");
        }
        for p in [
            "openai",
            "chatgpt",
            "google",
            "openrouter",
            "groq",
            "deepseek",
            "mistral",
            "xai",
            "together",
            "cerebras",
            "poe",
            "copilot",
            "ollama",
            "lmstudio",
            "my-custom",
        ] {
            assert!(!verified(p), "{p}");
        }
    }

    #[test]
    fn near_misses_are_not_verified() {
        for p in [
            "",
            "Anthropic",
            "anthropic ",
            " fireworks",
            "claude",
            "fireworks-ai",
            "claude-agent/x",
        ] {
            assert!(!verified(p), "{p:?}");
        }
    }
}
