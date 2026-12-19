//! Configuration loading (global and project TOML).

use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use serde::Deserialize;

/// Root configuration.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub providers: BTreeMap<String, ProviderConfig>,
    #[serde(default)]
    pub agent: AgentConfig,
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
        match global_config_path() {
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

    /// Look up a provider by name.
    pub fn provider(&self, name: &str) -> Option<&ProviderConfig> {
        self.providers.get(name)
    }
}

fn project_config_path() -> Option<PathBuf> {
    let path = PathBuf::from(".greatshell.toml");
    path.exists().then_some(path)
}

fn global_config_path() -> Option<PathBuf> {
    let base = if cfg!(windows) {
        env::var_os("APPDATA").map(PathBuf::from)
    } else {
        env::var_os("XDG_CONFIG_HOME").map(PathBuf::from)
    };
    base.map(|dir| dir.join("GreatShell").join("config.toml"))
}

/// One OpenAI-compatible provider entry.
#[derive(Debug, Clone, Deserialize)]
pub struct ProviderConfig {
    pub base_url: String,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub extra_headers: BTreeMap<String, String>,
    /// `None` means "discover from the provider's model list".
    #[serde(default)]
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
#[derive(Debug, Clone, Deserialize)]
pub struct ModelConfig {
    pub id: String,
    #[serde(default)]
    pub context: Option<u64>,
    #[serde(default)]
    pub max_output: Option<u64>,
    #[serde(default = "default_true")]
    pub supports_tools: bool,
}

fn default_true() -> bool {
    true
}

/// Agent-wide defaults.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct AgentConfig {
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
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
}
