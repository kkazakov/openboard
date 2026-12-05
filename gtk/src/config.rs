//! Machine-local settings, kept outside the repository: which repository to open, its optional
//! remote and branch, poll interval, and appearance. `OPENBOARD_CONFIG` overrides the location for
//! isolated test runs.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub repo: Option<String>,
    pub remote: String,
    pub branch: String,
    pub appearance: String,
    pub density: String,
    pub poll_seconds: u64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            repo: None,
            remote: String::new(),
            branch: String::new(),
            appearance: "system".into(),
            density: "comfortable".into(),
            poll_seconds: 10,
        }
    }
}

impl Config {
    pub fn path() -> PathBuf {
        if let Ok(path) = std::env::var("OPENBOARD_CONFIG")
            && !path.trim().is_empty()
        {
            return PathBuf::from(path);
        }
        let base = std::env::var("XDG_CONFIG_HOME")
            .ok()
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var("HOME")
                    .ok()
                    .map(|home| PathBuf::from(home).join(".config"))
            })
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("OpenBoard").join("config.json")
    }

    pub fn load() -> Self {
        let path = Self::path();
        let mut config = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<Config>(&text).ok())
            .unwrap_or_default();
        if let Ok(appearance) = std::env::var("OPENBOARD_APPEARANCE")
            && matches!(appearance.as_str(), "light" | "dark" | "system")
        {
            config.appearance = appearance;
        }
        config
    }

    pub fn save(&self) -> Result<(), String> {
        let path = Self::path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("Could not create {}: {error}", parent.display()))?;
        }
        let text = serde_json::to_string_pretty(self).map_err(|error| error.to_string())?;
        std::fs::write(&path, format!("{text}\n"))
            .map_err(|error| format!("Could not write {}: {error}", path.display()))
    }

    pub fn suggested_repo() -> String {
        let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
        PathBuf::from(home)
            .join("OpenBoard")
            .to_string_lossy()
            .into_owned()
    }
}
