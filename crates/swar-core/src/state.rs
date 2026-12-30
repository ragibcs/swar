use crate::error::SwarError;
use crate::lang::Language;
use crate::transcript::{AsrEvent, TranscriptBuffer};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub struct SessionId(pub u64);

impl SessionId {
    pub fn next(self) -> Self {
        Self(self.0.wrapping_add(1).max(1))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SessionState {
    #[default]
    Idle,
    Preparing,
    Recording,
    Finalizing,
    Ready,
    Delivering,
}

impl SessionState {
    pub const fn as_str(self) -> &'static str {
        match self {
            SessionState::Idle => "idle",
            SessionState::Preparing => "preparing",
            SessionState::Recording => "recording",
            SessionState::Finalizing => "finalizing",
            SessionState::Ready => "ready",
            SessionState::Delivering => "delivering",
        }
    }

    pub const fn is_active(self) -> bool {
        !matches!(self, SessionState::Idle)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionSnapshot {
    pub session_id: SessionId,
    pub state: SessionState,
    pub language: Language,
    pub target_window: Option<String>,
    pub committed_text: String,
    pub unfinished_text: String,
    pub final_text: String,
    pub incomplete: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransitionOutcome {
    Accepted,
    DroppedStale,
    NoSpeech,
    ReadyForDelivery { text: String, incomplete: bool },
}

/// Core dictation session state machine. Pure logic, zero I/O.
///
/// State flow:
/// `Idle -> Preparing -> Recording -> Finalizing -> Ready -> Delivering -> Idle`
/// `cancel()` works in any state and invalidates the current session ID.
#[derive(Debug, Default)]
pub struct StateMachine {
    last_id: SessionId,
    active_id: Option<SessionId>,
    state: SessionState,
    language: Language,
    target_window: Option<String>,
    transcript: TranscriptBuffer,
    incomplete: bool,
}

impl StateMachine {
    pub fn new(default_language: Language) -> Self {
        Self {
            last_id: SessionId(0),
            active_id: None,
            state: SessionState::Idle,
            language: default_language,
            target_window: None,
            transcript: TranscriptBuffer::new(),
            incomplete: false,
        }
    }

    pub fn state(&self) -> SessionState {
        self.state
    }

    pub fn active_session_id(&self) -> Option<SessionId> {
        self.active_id
    }

    pub fn language(&self) -> Language {
        self.language
    }

    pub fn target_window(&self) -> Option<&str> {
        self.target_window.as_deref()
    }

    pub fn incomplete(&self) -> bool {
        self.incomplete
    }

    pub fn transcript(&self) -> &TranscriptBuffer {
        &self.transcript
    }

    pub fn snapshot(&self) -> SessionSnapshot {
        SessionSnapshot {
            session_id: self.active_id.unwrap_or(self.last_id),
            state: self.state,
            language: self.language,
            target_window: self.target_window.clone(),
            committed_text: self.transcript.committed_text(),
            unfinished_text: self.transcript.unfinished_text(),
            final_text: self.transcript.final_text(),
            incomplete: self.incomplete,
        }
    }

    /// Start a new dictation session. Rejects duplicate starts while active.
    pub fn start(
        &mut self,
        language: Language,
        target_window: Option<String>,
    ) -> Result<SessionId, SwarError> {
        if self.state != SessionState::Idle {
            return Err(SwarError::SessionAlreadyActive);
        }
        let id = self.last_id.next();
        self.last_id = id;
        self.active_id = Some(id);
        self.state = SessionState::Preparing;
        self.language = language;
        self.target_window = target_window;
        self.transcript.clear();
        self.incomplete = false;
        Ok(id)
    }

    /// Worker is loaded and ready to stream PCM. Drops stale session events.
    pub fn mark_recording(&mut self, id: SessionId) -> TransitionOutcome {
        if self.active_id != Some(id) {
            return TransitionOutcome::DroppedStale;
        }
        if self.state == SessionState::Preparing {
            self.state = SessionState::Recording;
            TransitionOutcome::Accepted
        } else {
            TransitionOutcome::DroppedStale
        }
    }

    /// Apply an ASR event from the worker. Events from old/cancelled sessions are dropped.
    pub fn apply_asr_event(&mut self, id: SessionId, event: AsrEvent) -> TransitionOutcome {
        if self.active_id != Some(id) {
            return TransitionOutcome::DroppedStale;
        }
        match self.state {
            SessionState::Preparing | SessionState::Recording | SessionState::Finalizing => {
                self.transcript.apply(event);
                TransitionOutcome::Accepted
            }
            _ => TransitionOutcome::DroppedStale,
        }
    }

    /// Mark that the audio ring buffer overflowed during this session.
    pub fn mark_audio_overflow(&mut self, id: SessionId) -> TransitionOutcome {
        if self.active_id != Some(id) {
            return TransitionOutcome::DroppedStale;
        }
        if matches!(
            self.state,
            SessionState::Preparing | SessionState::Recording | SessionState::Finalizing
        ) {
            self.incomplete = true;
            TransitionOutcome::Accepted
        } else {
            TransitionOutcome::DroppedStale
        }
    }

    /// Stop recording and flush the worker.
    pub fn stop(&mut self) -> Result<SessionId, SwarError> {
        let id = self.active_id.ok_or(SwarError::NoActiveSession)?;
        match self.state {
            SessionState::Preparing | SessionState::Recording => {
                self.state = SessionState::Finalizing;
                Ok(id)
            }
            other => Err(SwarError::InvalidTransition {
                from: other.as_str(),
                action: "stop",
            }),
        }
    }

    /// Worker finished final pass for `id`.
    pub fn finish_finalizing(&mut self, id: SessionId) -> TransitionOutcome {
        if self.active_id != Some(id) || self.state != SessionState::Finalizing {
            return TransitionOutcome::DroppedStale;
        }
        self.transcript.clear_partial();
        let text = self.transcript.final_text();
        if text.is_empty() {
            self.reset_to_idle();
            TransitionOutcome::NoSpeech
        } else {
            self.state = SessionState::Ready;
            TransitionOutcome::ReadyForDelivery {
                text,
                incomplete: self.incomplete,
            }
        }
    }

    /// Begin delivering the finalized text (copy / insert).
    pub fn begin_delivery(&mut self, id: SessionId) -> Result<(), SwarError> {
        if self.active_id != Some(id) {
            return Err(SwarError::NoActiveSession);
        }
        if self.state != SessionState::Ready {
            return Err(SwarError::InvalidTransition {
                from: self.state.as_str(),
                action: "begin_delivery",
            });
        }
        self.state = SessionState::Delivering;
        Ok(())
    }

    /// Complete delivery and return to Idle.
    pub fn complete_delivery(&mut self, id: SessionId) -> TransitionOutcome {
        if self.active_id != Some(id) || self.state != SessionState::Delivering {
            return TransitionOutcome::DroppedStale;
        }
        self.reset_to_idle();
        TransitionOutcome::Accepted
    }

    /// Cancel works in ANY state. Immediately invalidates session ID so late worker events drop.
    pub fn cancel(&mut self) -> Option<SessionId> {
        let prev = self.active_id;
        self.reset_to_idle();
        prev
    }

    /// Handle a fatal session error: returns any recognized text so nothing is lost, then resets to Idle.
    /// Never transitions into Delivering (no auto-paste after error or crash).
    pub fn fail_session(&mut self, id: SessionId) -> Option<String> {
        if self.active_id != Some(id) {
            return None;
        }
        let recovered = self.transcript.recoverable_text();
        self.reset_to_idle();
        recovered
    }

    fn reset_to_idle(&mut self) {
        self.active_id = None;
        self.state = SessionState::Idle;
        self.target_window = None;
        self.transcript.clear();
        self.incomplete = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcript::Word;

    fn w(text: &str) -> Word {
        Word::new(text, 0.0, 0.4, false)
    }

    #[test]
    fn happy_path_lifecycle() {
        let mut sm = StateMachine::new(Language::Bn);
        assert_eq!(sm.state(), SessionState::Idle);

        let id = sm.start(Language::Bn, Some("0xabc".into())).unwrap();
        assert_eq!(sm.state(), SessionState::Preparing);

        assert_eq!(sm.mark_recording(id), TransitionOutcome::Accepted);
        assert_eq!(sm.state(), SessionState::Recording);

        assert_eq!(
            sm.apply_asr_event(
                id,
                AsrEvent::Commit {
                    words: vec![w("হ্যালো")]
                }
            ),
            TransitionOutcome::Accepted
        );
        assert_eq!(sm.stop(), Ok(id));
        assert_eq!(sm.state(), SessionState::Finalizing);

        let outcome = sm.finish_finalizing(id);
        assert_eq!(
            outcome,
            TransitionOutcome::ReadyForDelivery {
                text: "হ্যালো".into(),
                incomplete: false
            }
        );
        assert_eq!(sm.state(), SessionState::Ready);

        sm.begin_delivery(id).unwrap();
        assert_eq!(sm.state(), SessionState::Delivering);

        assert_eq!(sm.complete_delivery(id), TransitionOutcome::Accepted);
        assert_eq!(sm.state(), SessionState::Idle);
    }

    #[test]
    fn duplicate_start_rejected() {
        let mut sm = StateMachine::new(Language::En);
        sm.start(Language::En, None).unwrap();
        assert_eq!(
            sm.start(Language::En, None),
            Err(SwarError::SessionAlreadyActive)
        );
    }

    #[test]
    fn cancel_works_in_every_state_and_drops_stale_events() {
        let mut sm = StateMachine::new(Language::En);

        // Cancel in Preparing
        let s1 = sm.start(Language::En, None).unwrap();
        assert_eq!(sm.cancel(), Some(s1));
        assert_eq!(sm.state(), SessionState::Idle);

        // Stale events from s1 must be dropped
        assert_eq!(sm.mark_recording(s1), TransitionOutcome::DroppedStale);
        assert_eq!(
            sm.apply_asr_event(
                s1,
                AsrEvent::Commit {
                    words: vec![w("stale")]
                }
            ),
            TransitionOutcome::DroppedStale
        );

        // Start s2, verify s1 events still dropped
        let s2 = sm.start(Language::Bn, None).unwrap();
        assert_ne!(s1, s2);
        assert_eq!(
            sm.apply_asr_event(
                s1,
                AsrEvent::Commit {
                    words: vec![w("old")]
                }
            ),
            TransitionOutcome::DroppedStale
        );
        assert_eq!(sm.transcript().display_text(), "");

        // Cancel in Recording, Finalizing, Ready, Delivering
        sm.mark_recording(s2);
        assert_eq!(sm.cancel(), Some(s2));
        assert_eq!(sm.state(), SessionState::Idle);

        let s3 = sm.start(Language::En, None).unwrap();
        sm.mark_recording(s3);
        sm.apply_asr_event(
            s3,
            AsrEvent::Commit {
                words: vec![w("hello")],
            },
        );
        sm.stop().unwrap();
        assert_eq!(sm.cancel(), Some(s3));
        assert_eq!(sm.finish_finalizing(s3), TransitionOutcome::DroppedStale);
    }

    #[test]
    fn failure_preserves_recognized_text_and_never_enters_delivering() {
        let mut sm = StateMachine::new(Language::Bn);
        let id = sm.start(Language::Bn, Some("0x123".into())).unwrap();
        sm.mark_recording(id);
        sm.apply_asr_event(
            id,
            AsrEvent::Commit {
                words: vec![w("আজ")],
            },
        );
        sm.apply_asr_event(
            id,
            AsrEvent::Partial {
                open: vec![w("বৃষ্টি")],
                tail: vec![],
            },
        );

        let recovered = sm.fail_session(id);
        assert_eq!(recovered.as_deref(), Some("আজ বৃষ্টি"));
        assert_eq!(sm.state(), SessionState::Idle);
        assert!(sm.begin_delivery(id).is_err());
    }

    #[test]
    fn no_speech_returns_to_idle() {
        let mut sm = StateMachine::new(Language::En);
        let id = sm.start(Language::En, None).unwrap();
        sm.mark_recording(id);
        sm.stop().unwrap();
        assert_eq!(sm.finish_finalizing(id), TransitionOutcome::NoSpeech);
        assert_eq!(sm.state(), SessionState::Idle);
    }

    #[test]
    fn overflow_marks_result_incomplete() {
        let mut sm = StateMachine::new(Language::En);
        let id = sm.start(Language::En, None).unwrap();
        sm.mark_recording(id);
        sm.mark_audio_overflow(id);
        sm.apply_asr_event(
            id,
            AsrEvent::Commit {
                words: vec![w("hello")],
            },
        );
        sm.stop().unwrap();
        assert_eq!(
            sm.finish_finalizing(id),
            TransitionOutcome::ReadyForDelivery {
                text: "hello".into(),
                incomplete: true
            }
        );
    }
}
