//! Configuration loading (global and project TOML).

use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

/// Root configuration.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct Config {
    #[serde(default)]
    pub providers: BTreeMap<String, ProviderConfig>,
    #[serde(default)]
    pub agent: AgentConfig,
    #[serde(default)]
    pub tools: ToolsConfig,
}

impl Config {
    /// Load an explicit config file, else the project config, else the global one.
    pub fn load(explicit: Option<&Path>) -> Result<Self> {
        if let Some(path) = explicit {
            return Self::from_path(path);
        }
        if let Some(path) = project_config_path() {
            return Self::from_path(&path);
        }
        match Self::global_path() {
            Some(path) if path.exists() => Self::from_path(&path),
            _ => Ok(Self::default()),
        }
    }

    /// Parse a config file from disk.
    pub fn from_path(path: &Path) -> Result<Self> {
        let raw = fs::read_to_string(path)
            .with_context(|| format!("reading config {}", path.display()))?;
        toml::from_str(&raw).with_context(|| format!("parsing config {}", path.display()))
    }

    /// Write the config as TOML, creating parent directories as needed.
    pub fn save_to(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            fs::create_dir_all(parent)
                .with_context(|| format!("creating config dir {}", parent.display()))?;
        }
        let raw = toml::to_string_pretty(self).context("serializing config")?;
        fs::write(path, raw).with_context(|| format!("writing config {}", path.display()))
    }

    /// The user-level config path (`%APPDATA%\GreatShell\config.toml` on Windows).
    pub fn global_path() -> Option<PathBuf> {
        let base = if cfg!(windows) {
            env::var_os("APPDATA").map(PathBuf::from)
        } else {
            env::var_os("XDG_CONFIG_HOME").map(PathBuf::from)
        };
        base.map(|dir| dir.join("GreatShell").join("config.toml"))
    }

    /// Look up a provider by name.
    pub fn provider(&self, name: &str) -> Option<&ProviderConfig> {
        self.providers.get(name)
    }
}

fn project_config_path() -> Option<PathBuf> {
    let path = PathBuf::from(".greatshell.toml");
    path.exists().then_some(path)
}

/// One OpenAI-compatible provider entry.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ProviderConfig {
    pub base_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra_headers: BTreeMap<String, String>,
    /// `None` means "discover from the provider's model list".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub models: Option<Vec<ModelConfig>>,
}

impl ProviderConfig {
    /// Resolve the API key, supporting `env:VAR` references.
    pub fn resolved_api_key(&self) -> Option<String> {
        self.api_key
            .as_ref()
            .and_then(|key| match key.strip_prefix("env:") {
                Some(var) => env::var(var).ok().filter(|value| !value.is_empty()),
                None => Some(key.clone()),
            })
    }
}

/// A model served by a provider.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ModelConfig {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output: Option<u64>,
    #[serde(default = "default_true")]
    pub supports_tools: bool,
}

fn default_true() -> bool {
    true
}

/// Agent-wide defaults.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct AgentConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// Credentials for the external services used by tools.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct ToolsConfig {
    /// Jina API key for `fetch` and `websearch`; `env:VAR` references work.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jina_api_key: Option<String>,
}

impl ToolsConfig {
    /// Resolve the Jina key, supporting `env:VAR` references.
    pub fn resolved_jina_api_key(&self) -> Option<String> {
        self.jina_api_key
            .as_ref()
            .and_then(|key| match key.strip_prefix("env:") {
                Some(var) => env::var(var).ok().filter(|value| !value.is_empty()),
                None => Some(key.clone()),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_provider_config() {
        let config: Config = toml::from_str(
            r#"
[providers.custom]
base_url = "http://localhost:1234/v1"
api_key = "env:TEST_KEY"
"#,
        )
        .expect("parse");
        let provider = config.provider("custom").expect("provider");
        assert_eq!(provider.base_url, "http://localhost:1234/v1");
        assert!(provider.models.is_none());
    }

    #[test]
    fn config_round_trips_through_toml() {
        let mut config = Config {
            agent: AgentConfig {
                provider: Some("opencode".to_string()),
                model: Some("big-pickle".to_string()),
            },
            ..Config::default()
        };
        config.providers.insert(
            "opencode".to_string(),
            ProviderConfig {
                base_url: "https://opencode.ai/inference/openai/v1".to_string(),
                api_key: Some("sk-test".to_string()),
                extra_headers: BTreeMap::from([("x-test".to_string(), "1".to_string())]),
                models: Some(vec![ModelConfig {
                    id: "big-pickle".to_string(),
                    context: Some(200_000),
                    max_output: Some(32_000),
                    supports_tools: true,
                }]),
            },
        );
        config.tools.jina_api_key = Some("jina-test".to_string());

        let path = std::env::temp_dir().join(format!(
            "greatshell-config-roundtrip-{}.toml",
            std::process::id()
        ));
        config.save_to(&path).expect("save");
        let loaded = Config::from_path(&path).expect("load");
        let _ = std::fs::remove_file(&path);

        assert_eq!(loaded.agent.provider.as_deref(), Some("opencode"));
        assert_eq!(loaded.agent.model.as_deref(), Some("big-pickle"));
        let provider = loaded.provider("opencode").expect("provider");
        assert_eq!(provider.api_key.as_deref(), Some("sk-test"));
        assert_eq!(
            provider.extra_headers.get("x-test").map(String::as_str),
            Some("1")
        );
        let model = &provider.models.as_ref().expect("models")[0];
        assert_eq!(model.id, "big-pickle");
        assert_eq!(model.context, Some(200_000));
        assert_eq!(model.max_output, Some(32_000));
        assert!(model.supports_tools);
        assert_eq!(loaded.tools.jina_api_key.as_deref(), Some("jina-test"));
    }
}
