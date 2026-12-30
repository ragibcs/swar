use swar_core::Word;
use swar_core::transcript::join_words;

const MAX_CUE_WORDS: usize = 12;
const MAX_CUE_GAP_SECS: f32 = 1.2;

struct Cue {
    start: f32,
    end: f32,
    text: String,
}

fn group_cues(words: &[Word]) -> Vec<Cue> {
    let mut cues = Vec::new();
    let mut chunk: Vec<Word> = Vec::new();

    for w in words {
        let gap_exceeded = chunk
            .last()
            .is_some_and(|prev| (w.start - prev.end) > MAX_CUE_GAP_SECS);
        let len_exceeded = chunk.len() >= MAX_CUE_WORDS;

        if !chunk.is_empty() && (gap_exceeded || len_exceeded) {
            push_cue(&mut cues, &chunk);
            chunk.clear();
        }
        chunk.push(w.clone());

        if w.text.ends_with(['.', '?', '!', '।']) {
            push_cue(&mut cues, &chunk);
            chunk.clear();
        }
    }

    if !chunk.is_empty() {
        push_cue(&mut cues, &chunk);
    }
    cues
}

fn push_cue(out: &mut Vec<Cue>, chunk: &[Word]) {
    let Some(first) = chunk.first() else {
        return;
    };
    let Some(last) = chunk.last() else {
        return;
    };
    let text = join_words(chunk).trim().to_string();
    if text.is_empty() {
        return;
    }
    out.push(Cue {
        start: first.start.max(0.0),
        end: last.end.max(first.start + 0.1),
        text,
    });
}

fn fmt_time(secs: f32, decimal_sep: char) -> String {
    let total_ms = (secs.max(0.0) * 1000.0).round() as u64;
    let hours = total_ms / 3_600_000;
    let mins = (total_ms % 3_600_000) / 60_000;
    let s = (total_ms % 60_000) / 1_000;
    let ms = total_ms % 1_000;
    format!("{hours:02}:{mins:02}:{s:02}{decimal_sep}{ms:03}")
}

pub fn format_srt(words: &[Word]) -> String {
    let cues = group_cues(words);
    let mut out = String::new();
    for (idx, cue) in cues.iter().enumerate() {
        out.push_str(&format!(
            "{}\n{} --> {}\n{}\n\n",
            idx + 1,
            fmt_time(cue.start, ','),
            fmt_time(cue.end, ','),
            cue.text
        ));
    }
    out
}

pub fn format_vtt(words: &[Word]) -> String {
    let cues = group_cues(words);
    let mut out = String::from("WEBVTT\n\n");
    for cue in cues {
        out.push_str(&format!(
            "{} --> {}\n{}\n\n",
            fmt_time(cue.start, '.'),
            fmt_time(cue.end, '.'),
            cue.text
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_srt_and_vtt() {
        let words = vec![
            Word::new("Hello", 0.25, 0.75, false),
            Word::new("world.", 0.8, 1.4, false),
        ];
        let srt = format_srt(&words);
        assert!(srt.contains("00:00:00,250 --> 00:00:01,400"));
        assert!(srt.contains("Hello world."));

        let vtt = format_vtt(&words);
        assert!(vtt.starts_with("WEBVTT\n\n"));
        assert!(vtt.contains("00:00:00.250 --> 00:00:01.400"));
    }
}
