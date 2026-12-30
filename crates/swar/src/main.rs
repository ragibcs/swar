mod daemon;
mod sys;
mod worker;

use clap::{Parser, Subcommand, ValueEnum};
use std::io::Write;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};
use swar_core::{
    ClientRequest, DaemonResponse, Language, PINNED_HF_REVISION, PINNED_TINYASR_COMMIT, SwarError,
    SwarPaths,
};
use swar_engine::{
    AsrEngine, AudioResampler, CaptureSession, ModelStore, format_srt, format_vtt,
    list_input_devices,
};
use swar_platform::{
    HYPRLAND_LEGACY_SNIPPET, HYPRLAND_LUA_SNIPPET, diagnose_platform, is_hyprland_lua_version,
};
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(
    name = "swar",
    version,
    about = "Offline Bangla & English voice typing for Arch Linux + Hyprland"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Start dictation via the running daemon
    Start {
        #[arg(long, short)]
        lang: Option<Language>,
    },
    /// Stop dictation and deliver recognized text
    Stop,
    /// Toggle dictation (start if idle, stop if recording)
    Toggle {
        #[arg(long, short)]
        lang: Option<Language>,
    },
    /// Cancel active dictation in any state
    Cancel,
    /// Show daemon status
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Run the background Swar control daemon
    Daemon,
    /// Run the isolated TinyASR inference worker (internal)
    #[command(hide = true)]
    Worker,
    /// Manage offline TinyASR and Silero VAD models
    Model {
        #[command(subcommand)]
        action: ModelAction,
    },
    /// Transcribe an audio file (WAV, FLAC, MP3, OGG) offline
    Transcribe {
        file: PathBuf,
        #[arg(long, short, default_value = "bn")]
        lang: Language,
        #[arg(long, default_value = "text")]
        format: OutputFormat,
        #[arg(long)]
        threads: Option<usize>,
    },
    /// Benchmark model load time, realtime factor, and peak RSS across thread counts
    Bench {
        file: PathBuf,
        #[arg(long, short, default_value = "bn")]
        lang: Language,
        #[arg(long, value_delimiter = ',', default_values_t = vec![1, 2, 4])]
        threads: Vec<usize>,
    },
    /// Live CLI microphone capture and streaming transcription preview
    MicPreview {
        #[arg(long, short, default_value = "bn")]
        lang: Language,
        #[arg(long, default_value_t = 10)]
        seconds: u64,
        #[arg(long)]
        device: Option<String>,
        #[arg(long)]
        threads: Option<usize>,
    },
    /// Inspect system readiness (Hyprland, wl-copy, wtype, audio, models, daemon)
    Doctor,
    /// Open the GTK4 Settings window
    Settings,
    /// Open the 5-step First Run onboarding wizard
    FirstRun,
    /// Shut down the running daemon cleanly
    Shutdown,
}

#[derive(Debug, Subcommand)]
enum ModelAction {
    /// List model status, sizes, and licenses
    List,
    /// Download, verify SHA-256, unpack, and smoke-test models
    Install {
        #[arg(long, short)]
        lang: Option<Language>,
    },
    /// Remove an installed language model
    Remove { lang: Language },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum OutputFormat {
    Text,
    Srt,
    Vtt,
    Json,
}

fn main() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn"));
    let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();

    let cli = Cli::parse();
    let paths = sys::resolve_paths();

    if let Err(err) = run(cli, paths) {
        eprintln!("swar: {err}");
        std::process::exit(1);
    }
}

fn run(cli: Cli, paths: SwarPaths) -> Result<(), SwarError> {
    match cli.command {
        Commands::Daemon => daemon::run_daemon(paths),
        Commands::Worker => worker::run_worker(),
        Commands::Start { lang } => {
            let resp =
                daemon::send_daemon_request(&paths, &ClientRequest::Start { language: lang })?;
            print_daemon_response(resp, false)
        }
        Commands::Stop => {
            let resp = daemon::send_daemon_request(&paths, &ClientRequest::Stop)?;
            print_daemon_response(resp, false)
        }
        Commands::Toggle { lang } => {
            let resp =
                daemon::send_daemon_request(&paths, &ClientRequest::Toggle { language: lang })?;
            print_daemon_response(resp, false)
        }
        Commands::Cancel => {
            let resp = daemon::send_daemon_request(&paths, &ClientRequest::Cancel)?;
            print_daemon_response(resp, false)
        }
        Commands::Shutdown => {
            let resp = daemon::send_daemon_request(&paths, &ClientRequest::Shutdown)?;
            print_daemon_response(resp, false)
        }
        Commands::Status { json } => {
            let resp = daemon::send_daemon_request(&paths, &ClientRequest::Status)?;
            print_daemon_response(resp, json)
        }
        Commands::Model { action } => run_model_cmd(action, &paths),
        Commands::Transcribe {
            file,
            lang,
            format,
            threads,
        } => {
            sys::lower_process_priority();
            let cfg = sys::load_config(&paths);
            let store = ModelStore::pinned(paths.models_dir());
            let (asr_path, vad_path) = store.resolve_paths(lang)?;
            let engine = AsrEngine::load(
                &asr_path,
                &vad_path,
                threads.unwrap_or(cfg.effective_threads()),
            )?;
            let result = engine.transcribe_file(&file, lang, &cfg.custom_dictionary)?;
            match format {
                OutputFormat::Text => println!("{}", result.text),
                OutputFormat::Srt => print!("{}", format_srt(&result.words)),
                OutputFormat::Vtt => print!("{}", format_vtt(&result.words)),
                OutputFormat::Json => {
                    let payload = serde_json::json!({
                        "language": lang.code(),
                        "text": result.text,
                        "audio_duration_secs": result.audio_duration_secs,
                        "words": result.words,
                    });
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&payload)
                            .map_err(|e| SwarError::Protocol(e.to_string()))?
                    );
                }
            }
            Ok(())
        }
        Commands::Bench {
            file,
            lang,
            threads,
        } => {
            let store = ModelStore::pinned(paths.models_dir());
            let (asr_path, vad_path) = store.resolve_paths(lang)?;
            let cpu = read_cpu_model();
            println!("CPU: {cpu}");
            println!("TinyASR commit: {PINNED_TINYASR_COMMIT}");
            println!("HF model revision: {PINNED_HF_REVISION}");
            println!("Language: {} | File: {}", lang.code(), file.display());
            println!(
                "{:<8} {:>10} {:>10} {:>10} {:>10} {:>10}",
                "Threads", "Load(ms)", "Audio(s)", "Decode(s)", "RTF", "PeakRSS"
            );
            for t in threads {
                let engine = AsrEngine::load(&asr_path, &vad_path, t)?;
                let res = engine.transcribe_file(&file, lang, &[])?;
                let x_rt = if res.rtf > 0.0 { 1.0 / res.rtf } else { 0.0 };
                println!(
                    "{:<8} {:>10} {:>10.2} {:>10.3} {:>6.3} ({:>4.1}x) {:>7.1} MiB",
                    res.threads,
                    res.load_duration.as_millis(),
                    res.audio_duration_secs,
                    res.decode_duration.as_secs_f64(),
                    res.rtf,
                    x_rt,
                    res.memory.peak_rss_mib()
                );
            }
            Ok(())
        }
        Commands::MicPreview {
            lang,
            seconds,
            device,
            threads,
        } => run_mic_preview(&paths, lang, seconds, device.as_deref(), threads),
        Commands::Doctor => run_doctor(&paths),
        Commands::Settings => launch_ui(&["--settings"]),
        Commands::FirstRun => launch_ui(&["--first-run"]),
    }
}

fn run_model_cmd(action: ModelAction, paths: &SwarPaths) -> Result<(), SwarError> {
    let cfg = sys::load_config(paths);
    let store = ModelStore::pinned(paths.models_dir());
    match action {
        ModelAction::List => {
            println!("Models directory: {}", store.models_dir().display());
            println!("Pinned HF revision: {PINNED_HF_REVISION}");
            println!(
                "{:<12} {:<18} {:<10} {:>10}  License",
                "ID", "File", "Status", "Size"
            );
            for m in store.list_status() {
                let mb = m.size_bytes as f64 / (1024.0 * 1024.0);
                let st = if m.installed { "installed" } else { "missing" };
                println!(
                    "{:<12} {:<18} {:<10} {:>7.1} MiB  {}",
                    m.id, m.filename, st, mb, m.license
                );
            }
            Ok(())
        }
        ModelAction::Install { lang } => {
            let mut last_pct = 255u8;
            let installed = store.install(lang, cfg.offline_mode, |p| {
                let pct = (p.downloaded_bytes * 100)
                    .checked_div(p.total_bytes)
                    .map_or(0, |v| v.min(100) as u8);
                if p.stage != "downloading" || pct != last_pct && pct % 10 == 0 {
                    last_pct = pct;
                    eprint!("\r{}: {} ({pct}%)   ", p.file, p.stage);
                    let _ = std::io::stderr().flush();
                    if p.stage == "done" || p.stage == "already_installed" {
                        eprintln!();
                    }
                }
            })?;
            println!("Installed {} model file(s).", installed.len());
            Ok(())
        }
        ModelAction::Remove { lang } => {
            store.remove_language(lang)?;
            println!("Removed {} model.", lang.english_name());
            Ok(())
        }
    }
}

fn run_mic_preview(
    paths: &SwarPaths,
    lang: Language,
    seconds: u64,
    device: Option<&str>,
    threads: Option<usize>,
) -> Result<(), SwarError> {
    let cfg = sys::load_config(paths);
    let store = ModelStore::pinned(paths.models_dir());
    let (asr_path, vad_path) = store.resolve_paths(lang)?;
    eprintln!("Loading {} model…", lang.english_name());
    let engine = AsrEngine::load(
        &asr_path,
        &vad_path,
        threads.unwrap_or(cfg.effective_threads()),
    )?;
    let mut session = engine.start_session(lang, cfg.low_cpu_mode(), &cfg.custom_dictionary)?;
    let (_cap, mut handle) = CaptureSession::start(device, 6)?;
    let mut resampler = AudioResampler::new(handle.sample_rate, 1)?;
    eprintln!(
        "Recording from '{}' at {} Hz for {}s… Speak now!",
        handle.device_name, handle.sample_rate, seconds
    );

    let deadline = Instant::now() + Duration::from_secs(seconds);
    let mut raw = Vec::with_capacity(2048);
    let mut pcm16 = Vec::with_capacity(2048);
    let mut buf = swar_core::TranscriptBuffer::new();

    while Instant::now() < deadline {
        if handle.metrics.disconnected() {
            return Err(SwarError::MicDisconnected);
        }
        raw.clear();
        while raw.len() < 1600 {
            match handle.consumer.pop() {
                Ok(s) => raw.push(s),
                Err(_) => break,
            }
        }
        if raw.is_empty() {
            std::thread::sleep(Duration::from_millis(15));
            continue;
        }
        pcm16.clear();
        resampler.push_mono(&raw, &mut pcm16)?;
        if !pcm16.is_empty() {
            for ev in session.push(&pcm16) {
                buf.apply(ev);
                eprint!("\r{}", buf.display_text());
                let _ = std::io::stderr().flush();
            }
        }
    }

    pcm16.clear();
    resampler.flush(&mut pcm16)?;
    if !pcm16.is_empty() {
        for ev in session.push(&pcm16) {
            buf.apply(ev);
        }
    }
    for ev in session.finish() {
        buf.apply(ev);
    }
    eprintln!();
    println!("{}", buf.final_text());
    Ok(())
}

fn run_doctor(paths: &SwarPaths) -> Result<(), SwarError> {
    let diag = diagnose_platform();
    let cfg = sys::load_config(paths);
    let store = ModelStore::pinned(paths.models_dir());

    println!("=== Swar Doctor ===");
    println!("CPU:              {}", read_cpu_model());
    println!("TinyASR commit:   {PINNED_TINYASR_COMMIT}");
    println!("HF revision:      {PINNED_HF_REVISION}");
    println!(
        "Wayland display:  {}",
        diag.wayland_display.as_deref().unwrap_or("NOT SET")
    );
    println!(
        "Hyprland session: {} (version: {})",
        if diag.hyprland_signature {
            "active"
        } else {
            "not detected"
        },
        diag.hyprland_version.as_deref().unwrap_or("unknown")
    );
    println!(
        "External tools:   hyprctl={}  wl-copy={}  wtype={}",
        ok_no(diag.has_hyprctl),
        ok_no(diag.has_wl_copy),
        ok_no(diag.has_wtype)
    );
    println!("Config file:      {}", paths.config_file().display());
    println!("Socket path:      {}", paths.socket_path().display());
    println!("Offline mode:     {}", cfg.offline_mode);

    let daemon_ok = daemon::send_daemon_request(paths, &ClientRequest::Status).is_ok();
    println!("Daemon running:   {}", ok_no(daemon_ok));

    println!("\nAudio input devices:");
    match list_input_devices() {
        Ok(devs) if !devs.is_empty() => {
            for d in devs {
                println!("  - {d}");
            }
        }
        Ok(_) => println!("  (none detected)"),
        Err(e) => println!("  (error enumerating devices: {e})"),
    }

    println!("\nModels ({}):", store.models_dir().display());
    for m in store.list_status() {
        println!(
            "  - {:<16} {} ({:.1} MiB)",
            m.filename,
            if m.installed { "OK" } else { "MISSING" },
            m.size_bytes as f64 / (1024.0 * 1024.0)
        );
    }

    println!("\nRecommended Hyprland bindings:");
    if is_hyprland_lua_version(diag.hyprland_version.as_deref()) {
        println!("{HYPRLAND_LUA_SNIPPET}");
    } else {
        println!("{HYPRLAND_LEGACY_SNIPPET}");
    }
    Ok(())
}

fn launch_ui(args: &[&str]) -> Result<(), SwarError> {
    let sibling = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("swar-ui")));
    let bin = sibling
        .filter(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from("swar-ui"));
    Command::new(bin)
        .args(args)
        .spawn()
        .map_err(|e| SwarError::Platform(format!("failed to launch swar-ui: {e}")))?;
    Ok(())
}

fn print_daemon_response(resp: DaemonResponse, json: bool) -> Result<(), SwarError> {
    if json {
        let out =
            serde_json::to_string_pretty(&resp).map_err(|e| SwarError::Protocol(e.to_string()))?;
        println!("{out}");
        return Ok(());
    }
    match resp {
        DaemonResponse::Ok { message } => {
            if let Some(m) = message {
                println!("{m}");
            }
            Ok(())
        }
        DaemonResponse::Status(s) => {
            println!(
                "state={} session={} lang={} worker={} loaded={} offline={}",
                s.state.as_str(),
                s.session_id,
                s.language.code(),
                if s.worker_running {
                    "running"
                } else {
                    "unloaded"
                },
                s.loaded_language.map_or("none", Language::code),
                s.offline_mode
            );
            Ok(())
        }
        DaemonResponse::Error { message, .. } => Err(SwarError::Platform(message)),
        other => {
            println!("{other:?}");
            Ok(())
        }
    }
}

fn ok_no(v: bool) -> &'static str {
    if v { "OK" } else { "MISSING" }
}

fn read_cpu_model() -> String {
    if let Ok(raw) = std::fs::read_to_string("/proc/cpuinfo") {
        for line in raw.lines() {
            if let Some(rest) = line.strip_prefix("model name")
                && let Some((_, val)) = rest.split_once(':')
            {
                return val.trim().to_string();
            }
        }
    }
    "unknown CPU".to_string()
}
