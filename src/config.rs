use std::env;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

pub const DEFAULT_DEEPSEEK_BASE_URL: &str = "https://api.deepseek.com";
pub const DEFAULT_OPENROUTER_BASE_URL: &str = "https://openrouter.ai/api/v1";
pub const DEFAULT_TIMEOUT_SECS: u64 = 120;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderName {
    DeepSeek,
    OpenRouter,
}

impl ProviderName {
    pub fn as_str(self) -> &'static str {
        match self {
            ProviderName::DeepSeek => "deepseek",
            ProviderName::OpenRouter => "openrouter",
        }
    }

    pub fn default_base_url(self) -> &'static str {
        match self {
            ProviderName::DeepSeek => DEFAULT_DEEPSEEK_BASE_URL,
            ProviderName::OpenRouter => DEFAULT_OPENROUTER_BASE_URL,
        }
    }

    pub fn parse_name(value: &str) -> Option<ProviderName> {
        match value {
            "deepseek" => Some(ProviderName::DeepSeek),
            "openrouter" => Some(ProviderName::OpenRouter),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Provider {
    pub name: ProviderName,
    pub base_url: String,
    pub model: String,
    pub api_key: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub data_dir: PathBuf,
    pub provider: Provider,
    pub timeout_secs: u64,
    pub system_prompt: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError {
    message: String,
}

impl ConfigError {
    pub fn new(message: impl Into<String>) -> ConfigError {
        ConfigError {
            message: message.into(),
        }
    }
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ConfigError {}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    data_dir: Option<String>,
    active_provider: Option<String>,
    deepseek: Option<RawProvider>,
    openrouter: Option<RawProvider>,
    chat: Option<RawChat>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawProvider {
    base_url: Option<String>,
    model: Option<String>,
    api_key: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawChat {
    timeout_secs: Option<u64>,
    system_prompt: Option<String>,
}

pub fn resolve_config_path(cli_path: Option<&Path>) -> Result<PathBuf, ConfigError> {
    if let Some(path) = cli_path {
        return Ok(path.to_path_buf());
    }
    if let Some(value) = env::var_os("ORDIS_CONFIG") {
        let path = PathBuf::from(value);
        if !path.is_absolute() {
            return Err(ConfigError::new("ORDIS_CONFIG must be an absolute path"));
        }
        return Ok(path);
    }
    let base = xdg_config_home()?;
    Ok(base.join("ordis").join("config.toml"))
}

fn xdg_config_home() -> Result<PathBuf, ConfigError> {
    if let Some(value) = env::var_os("XDG_CONFIG_HOME") {
        let path = PathBuf::from(value);
        if path.is_absolute() {
            return Ok(path);
        }
    }
    match env::var_os("HOME") {
        Some(home) => Ok(PathBuf::from(home).join(".config")),
        None => Err(ConfigError::new(
            "HOME is not set and XDG_CONFIG_HOME is not absolute",
        )),
    }
}

fn xdg_data_home() -> Result<PathBuf, ConfigError> {
    if let Some(value) = env::var_os("XDG_DATA_HOME") {
        let path = PathBuf::from(value);
        if path.is_absolute() {
            return Ok(path);
        }
    }
    match env::var_os("HOME") {
        Some(home) => Ok(PathBuf::from(home).join(".local").join("share")),
        None => Err(ConfigError::new(
            "HOME is not set and XDG_DATA_HOME is not absolute",
        )),
    }
}

pub fn load(cli_config: Option<&Path>) -> Result<Settings, ConfigError> {
    let path = resolve_config_path(cli_config)?;
    let text = fs::read_to_string(&path).map_err(|error| {
        ConfigError::new(format!(
            "cannot read config file {}: {}",
            path.display(),
            error
        ))
    })?;
    parse(&text).map_err(|error| ConfigError::new(format!("{}: {}", path.display(), error)))
}

pub fn parse(text: &str) -> Result<Settings, ConfigError> {
    let raw: RawConfig = toml::from_str(text)
        .map_err(|error| ConfigError::new(format!("invalid TOML: {}", error)))?;

    let active = raw
        .active_provider
        .ok_or_else(|| ConfigError::new("active_provider is required"))?;
    let name = ProviderName::parse_name(&active).ok_or_else(|| {
        ConfigError::new(format!(
            "active_provider must be deepseek or openrouter, got {}",
            active
        ))
    })?;

    let raw_provider = match name {
        ProviderName::DeepSeek => raw.deepseek,
        ProviderName::OpenRouter => raw.openrouter,
    }
    .ok_or_else(|| {
        ConfigError::new(format!(
            "section [{}] is required when active_provider is {}",
            name.as_str(),
            name.as_str()
        ))
    })?;

    let model = require_non_empty(raw_provider.model, &format!("{}.model", name.as_str()))?;
    let api_key = require_non_empty(raw_provider.api_key, &format!("{}.api_key", name.as_str()))?;
    let base_url = raw_provider
        .base_url
        .unwrap_or_else(|| name.default_base_url().to_string());
    reject_whitespace(&model, &format!("{}.model", name.as_str()))?;
    reject_control_chars(&api_key, &format!("{}.api_key", name.as_str()))?;
    reject_whitespace(&base_url, &format!("{}.base_url", name.as_str()))?;
    validate_base_url(&base_url, &format!("{}.base_url", name.as_str()))?;

    let data_dir = match raw.data_dir {
        Some(value) => {
            let path = PathBuf::from(&value);
            if !path.is_absolute() {
                return Err(ConfigError::new(format!(
                    "data_dir must be an absolute path, got {}",
                    value
                )));
            }
            path
        }
        None => xdg_data_home()?.join("ordis").join("sessions"),
    };

    let chat = raw.chat.unwrap_or(RawChat {
        timeout_secs: None,
        system_prompt: None,
    });
    let timeout_secs = chat.timeout_secs.unwrap_or(DEFAULT_TIMEOUT_SECS);
    if !(1..=600).contains(&timeout_secs) {
        return Err(ConfigError::new(format!(
            "chat.timeout_secs must be between 1 and 600, got {}",
            timeout_secs
        )));
    }
    let system_prompt = match chat.system_prompt {
        Some(prompt) if prompt.trim().is_empty() => {
            return Err(ConfigError::new("chat.system_prompt must not be blank"));
        }
        other => other,
    };

    Ok(Settings {
        data_dir,
        provider: Provider {
            name,
            base_url,
            model,
            api_key,
        },
        timeout_secs,
        system_prompt,
    })
}

fn require_non_empty(value: Option<String>, key: &str) -> Result<String, ConfigError> {
    match value {
        Some(value) if !value.trim().is_empty() => Ok(value),
        _ => Err(ConfigError::new(format!(
            "{} is required and must not be empty",
            key
        ))),
    }
}

fn reject_control_chars(value: &str, key: &str) -> Result<(), ConfigError> {
    if value.chars().any(char::is_control) {
        return Err(ConfigError::new(format!(
            "{} must not contain control characters",
            key
        )));
    }
    Ok(())
}

fn reject_whitespace(value: &str, key: &str) -> Result<(), ConfigError> {
    if value.chars().any(char::is_whitespace) {
        return Err(ConfigError::new(format!(
            "{} must not contain whitespace characters",
            key
        )));
    }
    Ok(())
}

fn validate_base_url(url: &str, key: &str) -> Result<(), ConfigError> {
    let (scheme, rest) = url.split_once("://").ok_or_else(|| {
        ConfigError::new(format!("{} must start with https://, got {}", key, url))
    })?;
    if rest.is_empty() {
        return Err(ConfigError::new(format!("{} has an empty host", key)));
    }
    let authority = rest.split('/').next().unwrap_or("");
    let host = if let Some(stripped) = authority.strip_prefix('[') {
        stripped.split(']').next().unwrap_or("")
    } else {
        authority.split(':').next().unwrap_or("")
    };
    match scheme {
        "https" => {
            if host.is_empty() {
                return Err(ConfigError::new(format!("{} has an empty host", key)));
            }
            Ok(())
        }
        "http" => {
            if matches!(host, "127.0.0.1" | "localhost" | "::1") {
                Ok(())
            } else {
                Err(ConfigError::new(format!(
                    "{} may use http only for 127.0.0.1, localhost or [::1], got {}",
                    key, url
                )))
            }
        }
        _ => Err(ConfigError::new(format!(
            "{} must use https, got {}",
            key, url
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_toml() -> String {
        String::from(
            r#"
data_dir = "/var/tmp/ordis-sessions"
active_provider = "deepseek"

[deepseek]
api_key = "key-deepseek"
model = "deepseek-chat"
"#,
        )
    }

    #[test]
    fn parses_minimal_config_with_defaults() {
        let settings = parse(&base_toml()).expect("valid config");
        assert_eq!(settings.data_dir, PathBuf::from("/var/tmp/ordis-sessions"));
        assert_eq!(settings.provider.name, ProviderName::DeepSeek);
        assert_eq!(settings.provider.base_url, DEFAULT_DEEPSEEK_BASE_URL);
        assert_eq!(settings.provider.model, "deepseek-chat");
        assert_eq!(settings.provider.api_key, "key-deepseek");
        assert_eq!(settings.timeout_secs, DEFAULT_TIMEOUT_SECS);
        assert_eq!(settings.system_prompt, None);
    }

    #[test]
    fn parses_openrouter_and_chat_options() {
        let text = r#"
data_dir = "/var/tmp/ordis-sessions"
active_provider = "openrouter"

[openrouter]
api_key = "key-openrouter"
model = "deepseek/deepseek-chat-v3-0324:free"

[chat]
timeout_secs = 30
system_prompt = "Be brief."
"#;
        let settings = parse(text).expect("valid config");
        assert_eq!(settings.provider.name, ProviderName::OpenRouter);
        assert_eq!(settings.provider.base_url, DEFAULT_OPENROUTER_BASE_URL);
        assert_eq!(settings.timeout_secs, 30);
        assert_eq!(settings.system_prompt.as_deref(), Some("Be brief."));
    }

    #[test]
    fn allows_http_only_for_local_hosts() {
        let text = base_toml().replace(
            "model = \"deepseek-chat\"",
            "model = \"deepseek-chat\"\nbase_url = \"http://127.0.0.1:8123\"",
        );
        let settings = parse(&text).expect("local mock is allowed");
        assert_eq!(settings.provider.base_url, "http://127.0.0.1:8123");

        let text = base_toml().replace(
            "model = \"deepseek-chat\"",
            "model = \"deepseek-chat\"\nbase_url = \"http://example.com\"",
        );
        assert!(parse(&text).is_err());
    }

    #[test]
    fn rejects_missing_provider_section() {
        let text = r#"
data_dir = "/var/tmp/x"
active_provider = "openrouter"
"#;
        let error = parse(text).expect_err("missing section");
        assert!(error.to_string().contains("[openrouter]"));
    }

    #[test]
    fn rejects_unknown_provider() {
        let text = base_toml().replace("deepseek", "unknown");
        assert!(parse(&text).is_err());
    }

    #[test]
    fn rejects_empty_api_key() {
        let text = base_toml().replace("key-deepseek", "");
        let error = parse(&text).expect_err("empty key");
        assert!(error.to_string().contains("deepseek.api_key"));
    }

    #[test]
    fn rejects_relative_data_dir() {
        let text = base_toml().replace("/var/tmp/ordis-sessions", "sessions");
        let error = parse(&text).expect_err("relative data_dir");
        assert!(error.to_string().contains("data_dir"));
    }

    #[test]
    fn rejects_out_of_range_timeout() {
        let text = base_toml().replace(
            "model = \"deepseek-chat\"",
            "model = \"deepseek-chat\"\n\n[chat]\ntimeout_secs = 0",
        );
        assert!(parse(&text).is_err());
    }

    #[test]
    fn rejects_unknown_keys() {
        let text = format!("{}\nunknown_key = 1\n", base_toml());
        assert!(parse(&text).is_err());
    }

    #[test]
    fn rejects_blank_system_prompt() {
        let text = base_toml().replace(
            "model = \"deepseek-chat\"",
            "model = \"deepseek-chat\"\n\n[chat]\nsystem_prompt = \"   \"",
        );
        assert!(parse(&text).is_err());
    }

    #[test]
    fn rejects_control_characters_in_credentials() {
        let text = base_toml().replace("key-deepseek", "key\\u0007deepseek");
        assert!(parse(&text).is_err());

        let text = base_toml().replace("model = \"deepseek-chat\"", "model = \"deepseek chat\"");
        assert!(parse(&text).is_err());
    }

    #[test]
    fn resolves_explicit_path_before_environment() {
        let path = resolve_config_path(Some(Path::new("/tmp/explicit.toml"))).expect("path");
        assert_eq!(path, PathBuf::from("/tmp/explicit.toml"));
    }
}
