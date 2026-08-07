//! Local config under `$XDG_CONFIG_HOME/javinfo` (fallback `~/.config/javinfo`).

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use color_eyre::eyre::{bail, eyre, Context, Result};
use serde::{Deserialize, Serialize};

const ENV_API_KEY: &str = "JAVINFO_API_KEY";
const CONFIG_FILE: &str = "config.toml";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Config {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,

    /// Override API base URL (default: https://api.javinfo.dev).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,

    /// Video clients discovered at `javinfo login` (id → executable path).
    /// Used by `javinfo open --with <id>`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub players: BTreeMap<String, String>,
}

impl Config {
    pub fn config_dir() -> Result<PathBuf> {
        directories::ProjectDirs::from("", "", "javinfo")
            .map(|d| d.config_dir().to_path_buf())
            .ok_or_else(|| {
                eyre!("could not find a config directory — is HOME (or XDG_CONFIG_HOME) set?")
            })
    }

    pub fn config_path() -> Result<PathBuf> {
        Ok(Self::config_dir()?.join(CONFIG_FILE))
    }

    /// Load from disk. Missing file → empty config (not an error).
    pub fn load() -> Result<Self> {
        let path = Self::config_path()?;
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(&path).with_context(|| {
            format!(
                "could not read config at {} — check permissions",
                path.display()
            )
        })?;
        let cfg: Self = toml::from_str(&raw).with_context(|| {
            format!(
                "config at {} is not valid TOML — fix it or delete the file and run `javinfo login`",
                path.display()
            )
        })?;
        Ok(cfg)
    }

    pub fn save(&self) -> Result<PathBuf> {
        let dir = Self::config_dir()?;
        fs::create_dir_all(&dir).with_context(|| {
            format!("could not create config directory {}", dir.display())
        })?;
        let path = dir.join(CONFIG_FILE);
        let raw = toml::to_string_pretty(self).context("could not serialize config")?;
        fs::write(&path, raw).with_context(|| {
            format!("could not write config to {} — check permissions", path.display())
        })?;
        set_private_mode(&path)?;
        Ok(path)
    }

    /// Env `JAVINFO_API_KEY` wins over the file.
    pub fn resolve_api_key(&self) -> Result<String> {
        if let Ok(key) = std::env::var(ENV_API_KEY) {
            let key = key.trim().to_string();
            if !key.is_empty() {
                return Ok(key);
            }
        }
        match self.api_key.as_deref().map(str::trim).filter(|k| !k.is_empty()) {
            Some(key) => Ok(key.to_string()),
            None => bail!(
                "no API key set — run `javinfo login` or export {ENV_API_KEY} (get a key at https://app.javinfo.dev)"
            ),
        }
    }

    pub fn base_url(&self) -> String {
        self.base_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(crate::api::DEFAULT_BASE_URL)
            .trim_end_matches('/')
            .to_string()
    }
}

#[cfg(unix)]
fn set_private_mode(path: &std::path::Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let perms = fs::Permissions::from_mode(0o600);
    fs::set_permissions(path, perms).with_context(|| {
        format!(
            "could not set private permissions (0600) on {}",
            path.display()
        )
    })?;
    Ok(())
}

#[cfg(not(unix))]
fn set_private_mode(_path: &std::path::Path) -> Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_minimal_toml() {
        let cfg: Config = toml::from_str(r#"api_key = "jvi_test""#).unwrap();
        assert_eq!(cfg.api_key.as_deref(), Some("jvi_test"));
        assert!(cfg.players.is_empty());
    }

    #[test]
    fn parse_players_table() {
        let cfg: Config = toml::from_str(
            r#"
api_key = "jvi_test"
[players]
vlc = "/usr/bin/vlc"
mpv = "/usr/bin/mpv"
"#,
        )
        .unwrap();
        assert_eq!(cfg.players.get("vlc").map(String::as_str), Some("/usr/bin/vlc"));
        assert_eq!(cfg.players.get("mpv").map(String::as_str), Some("/usr/bin/mpv"));
    }
}
