use serde::{Deserialize, Serialize};

/// A recognized word mirroring `tinyasr::Word`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Word {
    pub text: String,
    pub start: f32,
    pub end: f32,
    pub join: bool,
}

impl Word {
    pub fn new(text: impl Into<String>, start: f32, end: f32, join: bool) -> Self {
        Self {
            text: text.into(),
            start,
            end,
            join,
        }
    }
}

/// Engine recognition events mirroring `tinyasr::Event`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AsrEvent {
    Commit { words: Vec<Word> },
    Replace { words: Vec<Word> },
    Partial { open: Vec<Word>, tail: Vec<Word> },
    Eou { at: f32, p: f32 },
}

/// Joins TinyASR words into clean UTF-8 text, respecting `Word.join` (no space before joined tokens).
pub fn join_words(words: &[Word]) -> String {
    let mut out = String::new();
    for w in words {
        if w.text.is_empty() {
            continue;
        }
        let needs_space = !out.is_empty()
            && !w.join
            && !out.ends_with(char::is_whitespace)
            && !w.text.starts_with(char::is_whitespace);
        if needs_space {
            out.push(' ');
        }
        out.push_str(&w.text);
    }
    out
}

/// Holds committed (final) words separately from the mutable partial tail.
///
/// Rules:
/// - `Commit` appends to committed words.
/// - `Partial` replaces ONLY the unfinished tail (`open` + `tail`).
/// - `Replace` replaces all committed words (used when paragraphing is enabled).
/// - Only committed words are safe for live insertion; mutable partials stay in the overlay.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TranscriptBuffer {
    committed: Vec<Word>,
    open: Vec<Word>,
    tail: Vec<Word>,
}

impl TranscriptBuffer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.committed.clear();
        self.open.clear();
        self.tail.clear();
    }

    pub fn apply(&mut self, event: AsrEvent) {
        match event {
            AsrEvent::Commit { words } => {
                self.committed.extend(words);
            }
            AsrEvent::Replace { words } => {
                self.committed = words;
            }
            AsrEvent::Partial { open, tail } => {
                self.open = open;
                self.tail = tail;
            }
            AsrEvent::Eou { .. } => {}
        }
    }

    pub fn clear_partial(&mut self) {
        self.open.clear();
        self.tail.clear();
    }

    pub fn committed_words(&self) -> &[Word] {
        &self.committed
    }

    pub fn committed_text(&self) -> String {
        join_words(&self.committed)
    }

    pub fn unfinished_text(&self) -> String {
        let mut combined = Vec::with_capacity(self.open.len() + self.tail.len());
        combined.extend_from_slice(&self.open);
        combined.extend_from_slice(&self.tail);
        join_words(&combined)
    }

    /// Full text currently visible to the user (committed + unfinished partial).
    pub fn display_text(&self) -> String {
        let committed = self.committed_text();
        let unfinished = self.unfinished_text();
        match (committed.is_empty(), unfinished.is_empty()) {
            (true, true) => String::new(),
            (false, true) => committed,
            (true, false) => unfinished,
            (false, false) => {
                let first_join = self
                    .open
                    .first()
                    .or_else(|| self.tail.first())
                    .is_some_and(|w| w.join);
                if first_join || committed.ends_with(char::is_whitespace) {
                    format!("{committed}{unfinished}")
                } else {
                    format!("{committed} {unfinished}")
                }
            }
        }
    }

    /// Final text safe to deliver to another application (committed words only; never partials).
    pub fn final_text(&self) -> String {
        self.committed_text().trim().to_string()
    }

    /// Recoverable text if a failure happens mid-session so the user never loses visible words.
    pub fn recoverable_text(&self) -> Option<String> {
        let text = self.display_text();
        let trimmed = text.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    }

    pub fn is_empty(&self) -> bool {
        self.committed.is_empty() && self.open.is_empty() && self.tail.is_empty()
    }
}

/// Optional conversion of ASCII digits to Bangla digits (০-৯) when dictating in Bangla.
pub fn apply_bangla_digits(input: &str) -> String {
    input
        .chars()
        .map(|c| match c {
            '0' => '০',
            '1' => '১',
            '2' => '২',
            '3' => '৩',
            '4' => '৪',
            '5' => '৫',
            '6' => '৬',
            '7' => '৭',
            '8' => '৮',
            '9' => '৯',
            other => other,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(text: &str) -> Word {
        Word::new(text, 0.0, 0.5, false)
    }

    fn wj(text: &str) -> Word {
        Word::new(text, 0.0, 0.5, true)
    }

    #[test]
    fn commit_appends_and_partial_replaces_tail_only() {
        let mut buf = TranscriptBuffer::new();
        buf.apply(AsrEvent::Commit {
            words: vec![w("আজ"), w("আমি")],
        });
        buf.apply(AsrEvent::Partial {
            open: vec![w("একটা")],
            tail: vec![w("ফাংশ")],
        });
        assert_eq!(buf.committed_text(), "আজ আমি");
        assert_eq!(buf.unfinished_text(), "একটা ফাংশ");
        assert_eq!(buf.display_text(), "আজ আমি একটা ফাংশ");
        // Final text must NEVER include partials
        assert_eq!(buf.final_text(), "আজ আমি");

        // Second partial replaces only the unfinished tail, keeping committed intact
        buf.apply(AsrEvent::Partial {
            open: vec![w("একটা"), w("নতুন")],
            tail: vec![w("ফাংশন")],
        });
        assert_eq!(buf.committed_text(), "আজ আমি");
        assert_eq!(buf.unfinished_text(), "একটা নতুন ফাংশন");
        assert_eq!(buf.display_text(), "আজ আমি একটা নতুন ফাংশন");
    }

    #[test]
    fn replace_swaps_all_committed_words() {
        let mut buf = TranscriptBuffer::new();
        buf.apply(AsrEvent::Commit {
            words: vec![w("Hello"), w("world.")],
        });
        buf.apply(AsrEvent::Commit {
            words: vec![w("Second"), w("line.")],
        });
        assert_eq!(buf.final_text(), "Hello world. Second line.");

        buf.apply(AsrEvent::Replace {
            words: vec![w("Hello"), w("world."), wj("\n\n"), w("Second"), w("line.")],
        });
        assert_eq!(buf.final_text(), "Hello world.\n\nSecond line.");
    }

    #[test]
    fn join_flag_prevents_extra_space() {
        let joined = join_words(&[w("Hello"), wj(","), w("world"), wj("!")]);
        assert_eq!(joined, "Hello, world!");
    }

    #[test]
    fn bangla_digit_conversion() {
        assert_eq!(apply_bangla_digits("সময় 12:30"), "সময় ১২:৩০");
    }
}
