use crate::hyprland::ActiveWindow;
use swar_core::{OutputMode, SwarError};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasteChord {
    CtrlV,
    CtrlShiftV,
}

/// Platform abstraction for Hyprland focus tracking, clipboard, and paste chord.
/// Put behind a trait so tests use a fake without a live Wayland compositor.
pub trait Platform: Send + Sync {
    /// Query currently focused window address & class (NEVER title).
    fn active_window(&self) -> Result<ActiveWindow, SwarError>;

    /// Copy UTF-8 text to the Wayland clipboard (`wl-copy`).
    fn copy_to_clipboard(&self, text: &str) -> Result<(), SwarError>;

    /// Send a paste key chord (`wtype`). NEVER presses Enter.
    fn send_paste_chord(&self, chord: PasteChord) -> Result<(), SwarError>;

    /// Detect Hyprland version string (e.g. "0.57.2").
    fn hyprland_version(&self) -> Option<String>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveryPlan {
    pub mode: OutputMode,
    pub target_window_address: Option<String>,
    pub terminal_paste_opt_in: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeliveryOutcome {
    Inserted { chord: PasteChord },
    CopiedOnly,
    FallbackCopied { reason: String },
    NeedsReview { reason: String },
}

/// Execute the exact insertion steps defined in `docs/PLAN.md`:
/// 1. `Review` mode -> return `NeedsReview` immediately without touching clipboard or paste.
/// 2. `Copy` mode -> `wl-copy` only; on failure return `NeedsReview`.
/// 3. `Insert` mode:
///    - Verify active window address matches `target_window_address`. If missing or changed -> `NeedsReview`.
///    - If target window is a terminal and `!terminal_paste_opt_in` -> `NeedsReview`.
///    - Put UTF-8 text on clipboard via `wl-copy`.
///    - Send `Ctrl+V` (or `Ctrl+Shift+V` for opted-in terminals) via `wtype`. NEVER press Enter.
///    - If `wtype` fails, keep text on clipboard and return `FallbackCopied`.
pub fn deliver_text(platform: &dyn Platform, text: &str, plan: &DeliveryPlan) -> DeliveryOutcome {
    if text.trim().is_empty() {
        return DeliveryOutcome::NeedsReview {
            reason: "No speech detected".to_string(),
        };
    }

    match plan.mode {
        OutputMode::Review => DeliveryOutcome::NeedsReview {
            reason: "Review mode is enabled.".to_string(),
        },
        OutputMode::Copy => match platform.copy_to_clipboard(text) {
            Ok(()) => DeliveryOutcome::CopiedOnly,
            Err(e) => DeliveryOutcome::NeedsReview {
                reason: format!("Clipboard copy failed: {e}"),
            },
        },
        OutputMode::Insert => {
            let Some(expected_addr) = plan.target_window_address.as_deref() else {
                return DeliveryOutcome::NeedsReview {
                    reason: "Could not verify target window, so nothing was pasted.".to_string(),
                };
            };

            let current = match platform.active_window() {
                Ok(win) => win,
                Err(_) => {
                    return DeliveryOutcome::NeedsReview {
                        reason: "Could not read active window, so nothing was pasted.".to_string(),
                    };
                }
            };

            if current.address != expected_addr {
                return DeliveryOutcome::NeedsReview {
                    reason: "Focus changed, so nothing was pasted.".to_string(),
                };
            }

            let chord = if current.is_terminal() {
                if !plan.terminal_paste_opt_in {
                    return DeliveryOutcome::NeedsReview {
                        reason: "Terminal paste is opt-in. Copy or insert from Review, or enable terminal paste in Settings.".to_string(),
                    };
                }
                PasteChord::CtrlShiftV
            } else {
                PasteChord::CtrlV
            };

            if let Err(e) = platform.copy_to_clipboard(text) {
                return DeliveryOutcome::NeedsReview {
                    reason: format!("Clipboard copy failed: {e}"),
                };
            }

            match platform.send_paste_chord(chord) {
                Ok(()) => DeliveryOutcome::Inserted { chord },
                Err(e) => DeliveryOutcome::FallbackCopied {
                    reason: format!("Paste failed ({e}); text is copied to clipboard."),
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct FakePlatform {
        active: Mutex<Result<ActiveWindow, SwarError>>,
        clipboard_fail: bool,
        paste_fail: bool,
        copied: Mutex<Vec<String>>,
        chords: Mutex<Vec<PasteChord>>,
    }

    impl FakePlatform {
        fn with_window(address: &str, class: &str) -> Self {
            Self {
                active: Mutex::new(Ok(ActiveWindow {
                    address: address.to_string(),
                    class: class.to_string(),
                })),
                clipboard_fail: false,
                paste_fail: false,
                copied: Mutex::new(Vec::new()),
                chords: Mutex::new(Vec::new()),
            }
        }
    }

    impl Platform for FakePlatform {
        fn active_window(&self) -> Result<ActiveWindow, SwarError> {
            self.active.lock().unwrap().clone()
        }

        fn copy_to_clipboard(&self, text: &str) -> Result<(), SwarError> {
            if self.clipboard_fail {
                return Err(SwarError::ClipboardFailed("wl-copy missing".into()));
            }
            self.copied.lock().unwrap().push(text.to_string());
            Ok(())
        }

        fn send_paste_chord(&self, chord: PasteChord) -> Result<(), SwarError> {
            if self.paste_fail {
                return Err(SwarError::PasteFailed("wtype failed".into()));
            }
            self.chords.lock().unwrap().push(chord);
            Ok(())
        }

        fn hyprland_version(&self) -> Option<String> {
            Some("0.57.2".to_string())
        }
    }

    #[test]
    fn inserts_bangla_when_focus_matches() {
        let fake = FakePlatform::with_window("0x1234", "firefox");
        let plan = DeliveryPlan {
            mode: OutputMode::Insert,
            target_window_address: Some("0x1234".into()),
            terminal_paste_opt_in: false,
        };
        let out = deliver_text(&fake, "আজকে সুন্দর দিন।", &plan);
        assert_eq!(
            out,
            DeliveryOutcome::Inserted {
                chord: PasteChord::CtrlV
            }
        );
        assert_eq!(fake.copied.lock().unwrap().as_slice(), &["আজকে সুন্দর দিন।"]);
        assert_eq!(fake.chords.lock().unwrap().as_slice(), &[PasteChord::CtrlV]);
    }

    #[test]
    fn opens_review_when_focus_changed() {
        let fake = FakePlatform::with_window("0x9999", "code");
        let plan = DeliveryPlan {
            mode: OutputMode::Insert,
            target_window_address: Some("0x1234".into()),
            terminal_paste_opt_in: false,
        };
        let out = deliver_text(&fake, "hello", &plan);
        assert!(matches!(out, DeliveryOutcome::NeedsReview { .. }));
        assert!(fake.copied.lock().unwrap().is_empty());
        assert!(fake.chords.lock().unwrap().is_empty());
    }

    #[test]
    fn terminal_requires_opt_in_and_uses_ctrl_shift_v() {
        let fake = FakePlatform::with_window("0x55", "kitty");
        let blocked = DeliveryPlan {
            mode: OutputMode::Insert,
            target_window_address: Some("0x55".into()),
            terminal_paste_opt_in: false,
        };
        assert!(matches!(
            deliver_text(&fake, "hello", &blocked),
            DeliveryOutcome::NeedsReview { .. }
        ));
        assert!(fake.chords.lock().unwrap().is_empty());

        let allowed = DeliveryPlan {
            mode: OutputMode::Insert,
            target_window_address: Some("0x55".into()),
            terminal_paste_opt_in: true,
        };
        assert_eq!(
            deliver_text(&fake, "hello", &allowed),
            DeliveryOutcome::Inserted {
                chord: PasteChord::CtrlShiftV
            }
        );
    }

    #[test]
    fn paste_failure_falls_back_to_clipboard() {
        let mut fake = FakePlatform::with_window("0x1", "code");
        fake.paste_fail = true;
        let plan = DeliveryPlan {
            mode: OutputMode::Insert,
            target_window_address: Some("0x1".into()),
            terminal_paste_opt_in: false,
        };
        let out = deliver_text(&fake, "kept text", &plan);
        assert!(matches!(out, DeliveryOutcome::FallbackCopied { .. }));
        assert_eq!(fake.copied.lock().unwrap().as_slice(), &["kept text"]);
    }

    #[test]
    fn copy_mode_never_sends_paste_chord() {
        let fake = FakePlatform::with_window("0x1", "firefox");
        let plan = DeliveryPlan {
            mode: OutputMode::Copy,
            target_window_address: None,
            terminal_paste_opt_in: false,
        };
        assert_eq!(
            deliver_text(&fake, "copied", &plan),
            DeliveryOutcome::CopiedOnly
        );
        assert!(fake.chords.lock().unwrap().is_empty());
    }
}
