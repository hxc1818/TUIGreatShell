//! Provider presets for the `/preset` slash command.

/// Kinds accepted by `/preset`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresetKind {
    Opencode,
    Jina,
    Custom,
}

impl PresetKind {
    /// Parse the kind word after `/preset`.
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "opencode" => Some(Self::Opencode),
            "jina" => Some(Self::Jina),
            "custom" => Some(Self::Custom),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Opencode => "opencode",
            Self::Jina => "jina",
            Self::Custom => "custom",
        }
    }
}

/// Validated arguments for one preset invocation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PresetArgs {
    /// Key for `opencode`/`jina`, or the optional key for `custom`.
    pub api_key: Option<String>,
    /// Provider name for `custom`.
    pub name: Option<String>,
    /// Provider base URL for `custom`.
    pub base_url: Option<String>,
}

/// Check and normalize the words typed after `/preset <kind>`.
pub fn parse_preset(kind: PresetKind, args: &[String]) -> Result<PresetArgs, String> {
    match kind {
        PresetKind::Opencode | PresetKind::Jina => {
            if args.len() != 1 {
                return Err(format!("usage: /preset {} <api_key>", kind.name()));
            }
            let key = args[0].trim();
            if key.is_empty() {
                return Err("the API key is empty".to_string());
            }
            Ok(PresetArgs {
                api_key: Some(key.to_string()),
                ..PresetArgs::default()
            })
        }
        PresetKind::Custom => {
            if args.len() < 2 || args.len() > 3 {
                return Err("usage: /preset custom <name> <base_url> [api_key]".to_string());
            }
            let name = args[0].trim();
            if name.is_empty() {
                return Err("the provider name is empty".to_string());
            }
            let base_url = args[1].trim().trim_end_matches('/');
            if !(base_url.starts_with("http://") || base_url.starts_with("https://")) {
                return Err(format!(
                    "`{base_url}` is not an http(s) base URL (for example http://localhost:1234/v1)"
                ));
            }
            let api_key = args
                .get(2)
                .map(|key| key.trim().to_string())
                .filter(|key| !key.is_empty());
            Ok(PresetArgs {
                api_key,
                name: Some(name.to_string()),
                base_url: Some(base_url.to_string()),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str) -> Vec<String> {
        text.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn parses_the_opencode_preset() {
        let parsed = parse_preset(PresetKind::Opencode, &words("sk-test")).expect("valid");
        assert_eq!(parsed.api_key.as_deref(), Some("sk-test"));
        assert!(parse_preset(PresetKind::Opencode, &[]).is_err());
        assert!(parse_preset(PresetKind::Opencode, &words("a b")).is_err());
    }

    #[test]
    fn parses_the_jina_preset() {
        let parsed = parse_preset(PresetKind::Jina, &words("jina-key")).expect("valid");
        assert_eq!(parsed.api_key.as_deref(), Some("jina-key"));
    }

    #[test]
    fn parses_custom_with_and_without_a_key() {
        let parsed = parse_preset(PresetKind::Custom, &words("local http://localhost:1234/v1"))
            .expect("valid");
        assert_eq!(parsed.name.as_deref(), Some("local"));
        assert_eq!(parsed.base_url.as_deref(), Some("http://localhost:1234/v1"));
        assert_eq!(parsed.api_key, None);

        let parsed = parse_preset(
            PresetKind::Custom,
            &words("local https://api.example.com/v1/ sk-1"),
        )
        .expect("valid");
        assert_eq!(
            parsed.base_url.as_deref(),
            Some("https://api.example.com/v1")
        );
        assert_eq!(parsed.api_key.as_deref(), Some("sk-1"));
    }

    #[test]
    fn rejects_invalid_custom_presets() {
        assert!(parse_preset(PresetKind::Custom, &words("only-a-name")).is_err());
        assert!(parse_preset(PresetKind::Custom, &words("name ftp://example.com")).is_err());
        assert!(parse_preset(PresetKind::Custom, &words("a b c d")).is_err());
    }

    #[test]
    fn parses_kind_names() {
        assert_eq!(PresetKind::parse("opencode"), Some(PresetKind::Opencode));
        assert_eq!(PresetKind::parse("jina"), Some(PresetKind::Jina));
        assert_eq!(PresetKind::parse("custom"), Some(PresetKind::Custom));
        assert_eq!(PresetKind::parse("other"), None);
    }
}
