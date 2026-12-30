mod ipc;
mod overlay;
mod review;
mod settings;
mod style;
mod wizard;

use clap::Parser;
use gtk4::glib;
use gtk4::prelude::*;
use swar_core::{Config, SwarPaths};
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(name = "swar-ui", about = "Swar GTK4 overlay, review, and settings UI")]
struct Cli {
    /// Open the Settings window instead of the recording overlay
    #[arg(long)]
    settings: bool,

    /// Open the 5-step First Run onboarding wizard
    #[arg(long)]
    first_run: bool,

    /// Open the Review window directly with pre-populated text
    #[arg(long)]
    review: bool,

    /// Session ID for direct Review mode
    #[arg(long, default_value_t = 0)]
    session_id: u64,

    /// Reason message for direct Review mode
    #[arg(long, default_value = "")]
    reason: String,

    /// Transcript text for direct Review mode
    #[arg(long, default_value = "")]
    text: String,

    /// Stay alive even when idle (useful for debugging)
    #[arg(long)]
    stay_alive: bool,
}

pub fn resolve_paths() -> SwarPaths {
    let uid = unsafe { libc::geteuid() };
    SwarPaths::resolve(
        std::env::var("HOME").ok().as_deref(),
        std::env::var("XDG_CONFIG_HOME").ok().as_deref(),
        std::env::var("XDG_DATA_HOME").ok().as_deref(),
        std::env::var("XDG_STATE_HOME").ok().as_deref(),
        std::env::var("XDG_RUNTIME_DIR").ok().as_deref(),
        uid,
    )
}

pub fn load_config_fallback(paths: &SwarPaths) -> Config {
    // The daemon persists accepted config updates. Read the small local file
    // so opening the overlay never waits on a busy daemon socket.
    if let Ok(raw) = std::fs::read_to_string(paths.config_file())
        && let Ok(cfg) = Config::from_toml_str(&raw)
    {
        return cfg;
    }
    Config::default()
}

fn main() -> glib::ExitCode {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();

    let cli = Cli::parse();
    let app_id = if cli.settings {
        "io.github.ragibcs.swar.settings"
    } else if cli.first_run {
        "io.github.ragibcs.swar.firstrun"
    } else if cli.review {
        "io.github.ragibcs.swar.review"
    } else {
        "io.github.ragibcs.swar.overlay"
    };

    let app = gtk4::Application::builder()
        .application_id(app_id)
        .flags(gtk4::gio::ApplicationFlags::NON_UNIQUE)
        .build();

    let mode_settings = cli.settings;
    let mode_first_run = cli.first_run;
    let mode_review = cli.review;
    let stay_alive = cli.stay_alive;
    let review_sid = cli.session_id;
    let review_reason = cli.reason;
    let review_text = cli.text;

    app.connect_activate(move |app| {
        style::install_css();
        let paths = resolve_paths();
        let cfg = load_config_fallback(&paths);

        if mode_settings {
            settings::open_settings_window(app, paths, cfg);
        } else if mode_first_run {
            wizard::open_first_run_window(app, paths, cfg);
        } else if mode_review {
            review::open_review_window(
                app,
                paths,
                cfg.ui_locale,
                cfg.default_language,
                cfg.bangla_digits,
                review_sid,
                review_text.clone(),
                review_reason.clone(),
                false,
                false,
            );
        } else {
            overlay::open_overlay_window(app, paths, cfg, stay_alive);
        }
    });

    app.run_with_args::<&str>(&[])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn overlay_reads_local_language_without_daemon() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!("swar-config-{}-{stamp}", std::process::id()));
        let paths = SwarPaths {
            config_dir: dir.clone(),
            data_dir: dir.clone(),
            state_dir: dir.clone(),
            runtime_dir: dir.clone(),
        };
        assert!(std::fs::create_dir_all(&dir).is_ok());
        let config = Config {
            default_language: swar_core::Language::En,
            ..Config::default()
        };
        let toml = match config.to_toml_string() {
            Ok(raw) => raw,
            Err(err) => panic!("config serialization failed: {err}"),
        };
        assert!(std::fs::write(paths.config_file(), toml).is_ok());
        assert_eq!(
            load_config_fallback(&paths).default_language,
            swar_core::Language::En
        );
        let _ = std::fs::remove_file(paths.config_file());
        let _ = std::fs::remove_dir(dir);
    }
}
