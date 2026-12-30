use crate::lang::Language;
use thiserror::Error;

/// Typed errors across Swar. Never embed transcript text, audio samples, or window titles.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum SwarError {
    #[error("microphone is missing or disconnected")]
    MicDisconnected,

    #[error("audio capture error: {0}")]
    AudioCapture(String),

    #[error("model for {0} is not installed")]
    ModelMissing(Language),

    #[error("VAD model (silero_vad.onnx) is not installed")]
    VadMissing,

    #[error("model file is damaged: {0}")]
    ModelCorrupt(String),

    #[error("offline mode is enabled; downloads are blocked")]
    OfflineModeBlocked,

    #[error("download failed: {0}")]
    DownloadFailed(String),

    #[error("no speech detected")]
    NoSpeech,

    #[error("audio queue overflow; part of the recording was missed")]
    AudioQueueOverflow,

    #[error("worker processing failed: {0}")]
    WorkerFailed(String),

    #[error("worker timed out")]
    WorkerTimeout,

    #[error("session is already active")]
    SessionAlreadyActive,

    #[error("no active session")]
    NoActiveSession,

    #[error("invalid state transition from {from} on {action}")]
    InvalidTransition {
        from: &'static str,
        action: &'static str,
    },

    #[error("protocol error: {0}")]
    Protocol(String),

    #[error("clipboard error: {0}")]
    ClipboardFailed(String),

    #[error("paste error: {0}")]
    PasteFailed(String),

    #[error("window focus changed before insertion")]
    FocusChanged,

    #[error("platform error: {0}")]
    Platform(String),

    #[error("storage error: {0}")]
    Storage(String),

    #[error("config error: {0}")]
    Config(String),
}

impl SwarError {
    /// Machine-readable error code safe for logs and IPC.
    pub const fn code(&self) -> &'static str {
        match self {
            SwarError::MicDisconnected => "mic_disconnected",
            SwarError::AudioCapture(_) => "audio_capture",
            SwarError::ModelMissing(_) => "model_missing",
            SwarError::VadMissing => "vad_missing",
            SwarError::ModelCorrupt(_) => "model_corrupt",
            SwarError::OfflineModeBlocked => "offline_mode_blocked",
            SwarError::DownloadFailed(_) => "download_failed",
            SwarError::NoSpeech => "no_speech",
            SwarError::AudioQueueOverflow => "audio_queue_overflow",
            SwarError::WorkerFailed(_) => "worker_failed",
            SwarError::WorkerTimeout => "worker_timeout",
            SwarError::SessionAlreadyActive => "session_already_active",
            SwarError::NoActiveSession => "no_active_session",
            SwarError::InvalidTransition { .. } => "invalid_transition",
            SwarError::Protocol(_) => "protocol",
            SwarError::ClipboardFailed(_) => "clipboard_failed",
            SwarError::PasteFailed(_) => "paste_failed",
            SwarError::FocusChanged => "focus_changed",
            SwarError::Platform(_) => "platform",
            SwarError::Storage(_) => "storage",
            SwarError::Config(_) => "config",
        }
    }
}
