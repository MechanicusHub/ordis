use std::env;
use std::fmt;
use std::path::{Path, PathBuf};

pub const DEFAULT_TIMEOUT_SECS: u64 = 120;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Provider {
    pub base_url: String,
    pub model: String,
    pub api_key: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderSettings {
    pub provider: Provider,
    pub timeout_secs: u64,
    pub system_prompt: Option<String>,
}

/// Option values that override environment variables for the ask path.
#[derive(Debug, Default, Clone, Copy)]
pub struct ProviderOptions<'a> {
    pub base_url: Option<&'a str>,
    pub model: Option<&'a str>,
    pub system_prompt: Option<&'a str>,
    pub timeout: Option<&'a str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsError {
    message: String,
}

impl SettingsError {
    fn new(message: impl Into<String>) -> SettingsError {
        SettingsError {
            message: message.into(),
        }
    }
}

impl fmt::Display for SettingsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for SettingsError {}

fn env_value(key: &str) -> Option<String> {
    env::var_os(key).and_then(|value| {
        let text = value.to_string_lossy().into_owned();
        if text.is_empty() {
            None
        } else {
            Some(text)
        }
    })
}

fn xdg_data_home() -> Result<PathBuf, SettingsError> {
    if let Some(value) = env::var_os("XDG_DATA_HOME") {
        let path = PathBuf::from(value);
        if path.is_absolute() {
            return Ok(path);
        }
    }
    match env::var_os("HOME") {
        Some(home) => Ok(PathBuf::from(home).join(".local").join("share")),
        None => Err(SettingsError::new(
            "HOME is not set; set ORDIS_DATA_DIR or pass --data-dir",
        )),
    }
}

/// Resolve the session directory. Options take precedence over the environment.
pub fn data_dir(option: Option<&Path>) -> Result<PathBuf, SettingsError> {
    if let Some(path) = option {
        return Ok(path.to_path_buf());
    }
    if let Some(value) = env_value("ORDIS_DATA_DIR") {
        return Ok(PathBuf::from(value));
    }
    Ok(xdg_data_home()?.join("ordis").join("sessions"))
}

/// Resolve the provider settings. Empty values are treated as missing.
pub fn provider(options: &ProviderOptions) -> Result<ProviderSettings, SettingsError> {
    let base_url = required(options.base_url, "ORDIS_BASE_URL", "--base-url")?;
    let model = required(options.model, "ORDIS_MODEL", "--model")?;
    let api_key = env_value("ORDIS_API_KEY")
        .ok_or_else(|| SettingsError::new("missing ORDIS_API_KEY; set ORDIS_API_KEY"))?;
    let timeout_secs = timeout(options.timeout)?;
    let system_prompt = optional(options.system_prompt, "ORDIS_SYSTEM_PROMPT");
    Ok(ProviderSettings {
        provider: Provider {
            base_url,
            model,
            api_key,
        },
        timeout_secs,
        system_prompt,
    })
}

fn required(option: Option<&str>, env_key: &str, flag: &str) -> Result<String, SettingsError> {
    if let Some(value) = option {
        if !value.is_empty() {
            return Ok(value.to_string());
        }
    }
    if let Some(value) = env_value(env_key) {
        return Ok(value);
    }
    Err(SettingsError::new(format!(
        "missing {}; set {} or pass {}",
        env_key, env_key, flag
    )))
}

fn optional(option: Option<&str>, env_key: &str) -> Option<String> {
    if let Some(value) = option {
        if !value.is_empty() {
            return Some(value.to_string());
        }
    }
    env_value(env_key)
}

fn timeout(option: Option<&str>) -> Result<u64, SettingsError> {
    let raw = match option {
        Some(value) if !value.is_empty() => Some(value.to_string()),
        _ => env_value("ORDIS_TIMEOUT"),
    };
    match raw {
        None => Ok(DEFAULT_TIMEOUT_SECS),
        Some(text) => {
            let parsed = text.trim().parse::<u64>().map_err(|_| {
                SettingsError::new(format!(
                    "ORDIS_TIMEOUT must be a positive integer, got {}",
                    text
                ))
            })?;
            if parsed == 0 {
                return Err(SettingsError::new(
                    "ORDIS_TIMEOUT must be a positive integer",
                ));
            }
            Ok(parsed)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_dir_option_wins() {
        let path = data_dir(Some(Path::new("./sessions"))).expect("data dir");
        assert_eq!(path, PathBuf::from("./sessions"));
    }

    #[test]
    fn timeout_reads_option_value() {
        assert_eq!(timeout(Some("30")).expect("timeout"), 30);
    }

    #[test]
    fn timeout_rejects_zero_and_text() {
        assert!(timeout(Some("0")).is_err());
        assert!(timeout(Some("soon")).is_err());
    }
}
