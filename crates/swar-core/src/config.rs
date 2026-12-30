use crate::error::SwarError;
use crate::lang::Language;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum OutputMode {
    Review,
    Copy,
    #[default]
    Insert,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PerformanceProfile {
    LowPower,
    #[default]
    Balanced,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum UiLocale {
    #[default]
    En,
    Bn,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub default_language: Language,
    pub output_mode: OutputMode,
    pub autostart: bool,
    pub microphone: Option<String>,
    pub offline_mode: bool,
    pub terminal_paste_opt_in: bool,
    pub performance_profile: PerformanceProfile,
    pub threads: usize,
    pub unload_idle_secs: u64,
    pub keep_both_languages_loaded: bool,
    pub history_enabled: bool,
    pub history_retention_days: u32,
    pub ui_locale: UiLocale,
    pub custom_dictionary: Vec<String>,
    pub bangla_digits: bool,
    pub first_run_completed: bool,
    pub clipboard_warning_dismissed: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            default_language: Language::Bn,
            output_mode: OutputMode::Insert,
            autostart: false,
            microphone: None,
            offline_mode: false,
            terminal_paste_opt_in: false,
            performance_profile: PerformanceProfile::Balanced,
            threads: 2,
            unload_idle_secs: 300,
            keep_both_languages_loaded: false,
            history_enabled: false,
            history_retention_days: 7,
            ui_locale: UiLocale::En,
            custom_dictionary: Vec::new(),
            bangla_digits: true,
            first_run_completed: false,
            clipboard_warning_dismissed: false,
        }
    }
}

impl Config {
    pub fn from_toml_str(raw: &str) -> Result<Self, SwarError> {
        let mut cfg: Config = toml::from_str(raw).map_err(|e| SwarError::Config(e.to_string()))?;
        cfg.sanitize();
        Ok(cfg)
    }

    pub fn to_toml_string(&self) -> Result<String, SwarError> {
        toml::to_string_pretty(self).map_err(|e| SwarError::Config(e.to_string()))
    }

    pub fn sanitize(&mut self) {
        self.threads = self.threads.clamp(1, 16);
        self.unload_idle_secs = self.unload_idle_secs.clamp(30, 86_400);
        self.history_retention_days = self.history_retention_days.clamp(1, 365);
    }

    pub fn effective_threads(&self) -> usize {
        match self.performance_profile {
            PerformanceProfile::LowPower => 1,
            PerformanceProfile::Balanced => self.threads.clamp(1, 16),
        }
    }

    pub fn low_cpu_mode(&self) -> bool {
        self.performance_profile == PerformanceProfile::LowPower
    }
}

/// Pure XDG directory calculation for Swar. No filesystem I/O occurs here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwarPaths {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    pub state_dir: PathBuf,
    pub runtime_dir: PathBuf,
}

impl SwarPaths {
    pub fn resolve(
        home: Option<&str>,
        xdg_config: Option<&str>,
        xdg_data: Option<&str>,
        xdg_state: Option<&str>,
        xdg_runtime: Option<&str>,
        uid: u32,
    ) -> Self {
        let home_base = PathBuf::from(home.filter(|s| !s.is_empty()).unwrap_or("/tmp"));
        let config_dir = xdg_config
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home_base.join(".config"))
            .join("swar");
        let data_dir = xdg_data
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home_base.join(".local/share"))
            .join("swar");
        let state_dir = xdg_state
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home_base.join(".local/state"))
            .join("swar");
        let runtime_dir = xdg_runtime
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(format!("/run/user/{uid}")))
            .join("swar");

        Self {
            config_dir,
            data_dir,
            state_dir,
            runtime_dir,
        }
    }

    pub fn config_file(&self) -> PathBuf {
        self.config_dir.join("config.toml")
    }

    pub fn models_dir(&self) -> PathBuf {
        self.data_dir.join("models")
    }

    pub fn socket_path(&self) -> PathBuf {
        self.runtime_dir.join("swar.sock")
    }

    pub fn history_file(&self) -> PathBuf {
        self.state_dir.join("history.jsonl")
    }

    pub fn logs_dir(&self) -> PathBuf {
        self.state_dir.join("logs")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_roundtrip_and_defaults() {
        let cfg = Config::default();
        assert_eq!(cfg.default_language, Language::Bn);
        assert_eq!(cfg.threads, 2);
        assert!(!cfg.history_enabled);
        assert!(!cfg.terminal_paste_opt_in);
        let serialized = cfg.to_toml_string().unwrap();
        let parsed = Config::from_toml_str(&serialized).unwrap();
        assert_eq!(cfg, parsed);
    }

    #[test]
    fn xdg_paths_respect_overrides_and_fallbacks() {
        let paths = SwarPaths::resolve(
            Some("/home/alice"),
            None,
            Some("/custom/data"),
            None,
            Some("/run/user/1000"),
            1000,
        );
        assert_eq!(
            paths.config_file(),
            PathBuf::from("/home/alice/.config/swar/config.toml")
        );
        assert_eq!(
            paths.models_dir(),
            PathBuf::from("/custom/data/swar/models")
        );
        assert_eq!(
            paths.state_dir,
            PathBuf::from("/home/alice/.local/state/swar")
        );
        assert_eq!(
            paths.socket_path(),
            PathBuf::from("/run/user/1000/swar/swar.sock")
        );
    }
}
