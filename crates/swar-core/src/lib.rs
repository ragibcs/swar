pub mod config;
pub mod error;
pub mod i18n;
pub mod lang;
pub mod manifest;
pub mod protocol;
pub mod state;
pub mod transcript;

pub use config::{Config, OutputMode, PerformanceProfile, SwarPaths, UiLocale};
pub use error::SwarError;
pub use lang::Language;
pub use manifest::{ModelArtifact, ModelManifest, PINNED_HF_REVISION, PINNED_TINYASR_COMMIT};
pub use protocol::{
    ClientRequest, DaemonEvent, DaemonResponse, DaemonStatus, ModelStatus, PROTOCOL_VERSION,
    WireEnvelope, decode_frame, encode_frame,
};
pub use state::{SessionId, SessionSnapshot, SessionState, StateMachine, TransitionOutcome};
pub use transcript::{AsrEvent, TranscriptBuffer, Word};
