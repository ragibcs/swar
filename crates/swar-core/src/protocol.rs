use crate::config::{Config, OutputMode};
use crate::error::SwarError;
use crate::lang::Language;
use crate::state::SessionState;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::io::{Read, Write};

pub const PROTOCOL_VERSION: u32 = 1;
/// Hard cap on IPC frame size (1 MiB) to guard against malformed/hostile local messages.
pub const MAX_FRAME_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WireEnvelope<T> {
    pub version: u32,
    pub payload: T,
}

impl<T> WireEnvelope<T> {
    pub fn new(payload: T) -> Self {
        Self {
            version: PROTOCOL_VERSION,
            payload,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum ClientRequest {
    Start {
        language: Option<Language>,
    },
    Stop,
    Toggle {
        language: Option<Language>,
    },
    Cancel,
    Status,
    Subscribe,
    SetLanguage {
        language: Language,
    },
    Deliver {
        session_id: u64,
        text: String,
        mode: OutputMode,
    },
    Discard {
        session_id: u64,
    },
    GetConfig,
    UpdateConfig {
        config: Config,
    },
    ListModels,
    InstallModel {
        language: Option<Language>,
    },
    RemoveModel {
        language: Language,
    },
    Shutdown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DaemonStatus {
    pub state: SessionState,
    pub session_id: u64,
    pub language: Language,
    pub worker_running: bool,
    pub loaded_language: Option<Language>,
    pub offline_mode: bool,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelStatus {
    pub id: String,
    pub language: Option<Language>,
    pub filename: String,
    pub installed: bool,
    pub size_bytes: u64,
    pub license: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum DaemonResponse {
    Ok { message: Option<String> },
    Status(DaemonStatus),
    Config(Config),
    Models { models: Vec<ModelStatus> },
    Subscribed,
    Error { code: String, message: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum DaemonEvent {
    StateChanged {
        session_id: u64,
        state: SessionState,
        language: Language,
        elapsed_ms: u64,
    },
    TranscriptUpdated {
        session_id: u64,
        committed: String,
        unfinished: String,
        incomplete: bool,
    },
    AudioLevel {
        session_id: u64,
        rms: f32,
        elapsed_ms: u64,
    },
    Delivered {
        session_id: u64,
        mode: OutputMode,
        message: String,
    },
    NeedsReview {
        session_id: u64,
        text: String,
        reason: String,
        incomplete: bool,
        #[serde(default)]
        already_inserted: bool,
    },
    Error {
        session_id: Option<u64>,
        code: String,
        message: String,
        recoverable_text: Option<String>,
    },
    ModelProgress {
        file: String,
        downloaded_bytes: u64,
        total_bytes: u64,
        stage: String,
    },
}

/// Encode a versioned payload into a length-prefixed frame: `[u32 BE len][JSON bytes]`.
pub fn encode_frame<T: Serialize>(payload: &T) -> Result<Vec<u8>, SwarError> {
    let env = WireEnvelope::new(payload);
    let body = serde_json::to_vec(&env).map_err(|e| SwarError::Protocol(e.to_string()))?;
    if body.len() > MAX_FRAME_BYTES {
        return Err(SwarError::Protocol(format!(
            "frame too large: {} bytes (max {})",
            body.len(),
            MAX_FRAME_BYTES
        )));
    }
    let len = body.len() as u32;
    let mut out = Vec::with_capacity(4 + body.len());
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(&body);
    Ok(out)
}

/// Decode a length-prefixed frame from a byte slice (used by tests & fuzzers).
pub fn decode_frame<T: DeserializeOwned>(mut bytes: &[u8]) -> Result<T, SwarError> {
    read_frame(&mut bytes)
}

/// Write a single length-prefixed frame to any writer.
pub fn write_frame<W: Write, T: Serialize>(writer: &mut W, payload: &T) -> Result<(), SwarError> {
    let frame = encode_frame(payload)?;
    writer
        .write_all(&frame)
        .map_err(|e| SwarError::Protocol(format!("write failed: {e}")))?;
    writer
        .flush()
        .map_err(|e| SwarError::Protocol(format!("flush failed: {e}")))?;
    Ok(())
}

/// Read a single length-prefixed frame from any reader, rejecting invalid versions and oversized lengths.
pub fn read_frame<R: Read, T: DeserializeOwned>(reader: &mut R) -> Result<T, SwarError> {
    let mut len_buf = [0u8; 4];
    reader
        .read_exact(&mut len_buf)
        .map_err(|e| SwarError::Protocol(format!("read length failed: {e}")))?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > MAX_FRAME_BYTES {
        return Err(SwarError::Protocol(format!(
            "invalid frame length {len} (allowed 1..={MAX_FRAME_BYTES})"
        )));
    }
    let mut body = vec![0u8; len];
    reader
        .read_exact(&mut body)
        .map_err(|e| SwarError::Protocol(format!("read body failed: {e}")))?;
    let env: WireEnvelope<T> =
        serde_json::from_slice(&body).map_err(|e| SwarError::Protocol(e.to_string()))?;
    if env.version != PROTOCOL_VERSION {
        return Err(SwarError::Protocol(format!(
            "unsupported protocol version {} (expected {})",
            env.version, PROTOCOL_VERSION
        )));
    }
    Ok(env.payload)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_request_and_event() {
        let req = ClientRequest::Start {
            language: Some(Language::Bn),
        };
        let frame = encode_frame(&req).unwrap();
        let decoded: ClientRequest = decode_frame(&frame).unwrap();
        assert_eq!(req, decoded);

        let evt = DaemonEvent::TranscriptUpdated {
            session_id: 7,
            committed: "আজ".into(),
            unfinished: "বৃষ্টি".into(),
            incomplete: false,
        };
        let eframe = encode_frame(&evt).unwrap();
        let edecoded: DaemonEvent = decode_frame(&eframe).unwrap();
        assert_eq!(evt, edecoded);

        let review = DaemonEvent::NeedsReview {
            session_id: 7,
            text: "final".into(),
            reason: "Focus changed".into(),
            incomplete: false,
            already_inserted: true,
        };
        let frame = encode_frame(&review).unwrap();
        let decoded: DaemonEvent = decode_frame(&frame).unwrap();
        assert_eq!(review, decoded);
    }

    #[test]
    fn older_review_event_defaults_to_no_prior_insertion() {
        let body = br#"{"version":1,"payload":{"event":"needs_review","session_id":7,"text":"text","reason":"focus","incomplete":false}}"#;
        let mut frame = (body.len() as u32).to_be_bytes().to_vec();
        frame.extend_from_slice(body);
        let decoded: DaemonEvent = decode_frame(&frame).unwrap();
        assert!(matches!(
            decoded,
            DaemonEvent::NeedsReview {
                already_inserted: false,
                ..
            }
        ));
    }

    #[test]
    fn rejects_oversized_and_zero_frames() {
        let zero = [0u8; 4];
        assert!(decode_frame::<ClientRequest>(&zero).is_err());

        let huge = ((MAX_FRAME_BYTES as u32) + 1).to_be_bytes();
        assert!(decode_frame::<ClientRequest>(&huge).is_err());
    }

    #[test]
    fn rejects_wrong_protocol_version() {
        let body = br#"{"version":99,"payload":{"cmd":"status"}}"#;
        let mut frame = (body.len() as u32).to_be_bytes().to_vec();
        frame.extend_from_slice(body);
        let err = decode_frame::<ClientRequest>(&frame).unwrap_err();
        assert!(err.to_string().contains("unsupported protocol version"));
    }

    #[test]
    fn fuzz_like_arbitrary_bytes_never_panic() {
        let samples: &[&[u8]] = &[
            &[],
            &[0, 0, 0, 1, b'{'],
            &[0, 0, 0, 2, b'{', b'}'],
            &[0xff, 0xff, 0xff, 0xff],
            &[0, 0, 0, 5, 0xff, 0xfe, 0xfd, 0xfc, 0xfb],
        ];
        for s in samples {
            let _ = decode_frame::<ClientRequest>(s);
            let _ = decode_frame::<DaemonEvent>(s);
        }

        // Deterministic malformed-frame corpus: length headers, truncated bodies,
        // invalid UTF-8, and malformed JSON all reach the same public decoder.
        let mut seed = 0x51a2_7c39_u32;
        for len in 0..512 {
            let mut frame = vec![0_u8; len];
            for byte in &mut frame {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                *byte = seed as u8;
            }
            let _ = decode_frame::<ClientRequest>(&frame);
            let _ = decode_frame::<DaemonEvent>(&frame);
        }
    }
}
