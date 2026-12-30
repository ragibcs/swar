# TinyASR Engine Notes

Verified directly from upstream source on 2026-12-31.

## Pinned Upstream Versions

- **Code repository**: `https://github.com/dkaraush/tinyasr`
- **Pinned commit**: `c2e03f26442ab2e4b9e14c3919a85eede2f86d84` (after Apache-2.0 relicensing commit `ded454fb883c967cbb970a866170ada4b7f85fc9`)
- **Code license**: `Apache-2.0` (verified in `Cargo.toml` and `LICENSE`)
- **Rust edition**: `2024` (requires Rust >= 1.85), zero external crate dependencies (`[dependencies]` is empty), `#![deny(unsafe_code)]` at crate root.
- **Vendoring note**: Upstream commits ~1.2 GiB of `.tzf.gz` model blobs in `models/`. To avoid pulling 1.2 GiB during `cargo` git fetches, the pure-Rust crate source (`Cargo.toml`, `LICENSE`, `README.md`, `include/`, `src/`, 848 KiB total) is vendored verbatim under `third_party/tinyasr`.

## Pinned Model Revision & Files

- **HuggingFace repository**: `https://huggingface.co/TelegramMessenger/TinyASR`
- **Pinned revision**: `0b8ad96c026b90e3d47e20fa2b3d7b0c87a68239`
- **Model license**: `Apache-2.0` (recognizer `.tzf` models trained primarily on YODAS v3 CC BY 3.0); `silero_vad.onnx` is `MIT` (Silero VAD).

Required uncompressed model files (download `.gz`, verify SHA-256 of `.gz`, gunzip with size limit):

| Role | HF Path | `.gz` Size (bytes) | `.gz` SHA-256 | Unpacked filename |
| --- | --- | ---: | --- | --- |
| Bangla ASR (`bn`) | `models/bn.tzf.gz` | `35834382` | `acf676cdf33b97072f83224a5af7af105f1a4d86d7e448b6a4afc5d387cba791` | `bn.tzf` |
| English ASR (`en`) | `models/en-ru-uk.tzf.gz` | `33400935` | `5215d4e6c90b9c119f1267862d83833ba5b6ea9c28c5df4ebefe4265e26f2f53` | `en-ru-uk.tzf` |
| Silero VAD (required) | `models/silero_vad.onnx.gz` | `1936861` | `4f4fd094f7d05a852d037c5c190c91fd2c0b87047f4f788da63ad7322e7fbc13` | `silero_vad.onnx` |

Optional models (not downloaded in MVP):
- `models/tinypar.tpar.gz` (714,826 B) — paragraph splitting (left off in MVP).
- `models/tinylid.bin.gz` (3,877,996 B) — spoken language ID (deferred to post-0.3).

## Verified Rust API (`tinyasr` v0.1.0, library version `10`)

### Constants & Metadata
- `tinyasr::SAMPLE_RATE: u32 = 16_000` — mono `f32` PCM in `[-1.0, 1.0]`.
- `tinyasr::DEFAULT_BEAM: usize = 4` (beam `1` = greedy, fastest).
- `tinyasr::version() -> u32` returns `10`.

### Loading Models (`tinyasr::Models`)
- `Models::load_file(asr: impl AsRef<Path>, vad: impl AsRef<Path>) -> Result<Models, &'static str>`
  - **Preferred on desktop**: streams `.tzf` one tensor at a time so the raw file buffer is never held in RAM alongside the packed weights.
  - Both `.tzf` and `silero_vad.onnx` **must be uncompressed**; `.gz` files are rejected with an error string (never panics).
- `Models::load(Files { asr: &[u8], vad: &[u8] }) -> Result<Models, &'static str>`
- `models.set_threads(threads: usize)` — call after `load_file`, while no session/transcription is running. Uses an internal thread pool (`n - 1` extra threads spawned lazily on first parallel step, inheriting CPU affinity). Results are bit-identical across thread counts.
- `models.langs() -> Vec<&str>` — language codes declared by the `.tzf` file (e.g. `["bn"]` or `["en", "ru", "uk"]`).
- `models.chunk_ms() -> u32` — streaming chunk size in ms.
- `models.set_para_file(None)` — optional paragraph model; keep `None` in MVP so `Event::Replace` is never needed for paragraphing (still handled in `swar-core` for forward compatibility).

### Live Streaming (`tinyasr::Session<'m>`)
- `Session::new(m: &'m Models, lang: &str, opt: Options) -> Result<Session<'m>, String>`
  - **Strictly one language per session** (empty string, comma list, or unsupported code returns `Err(String)`). Switching language requires creating a new `Session`.
  - `Options { clock: Option<Box<dyn Fn() -> f64>>, decode_rtf: f32, beam: usize, low_cpu: bool }` (`Default`: `clock: None` which uses `std::time::Instant` on native Linux, `decode_rtf: 0.1`, `beam: 4`, `low_cpu: false`).
  - `low_cpu: true` runs mid-sentence live refreshes with greedy beam=1, reduces EOU window to 10s, and spaces re-decodes further apart — directly maps to Swar's "Low power" performance profile!
- `session.set_context_phrases(phrases: &[&str], score: f32)` — optional native hotword/dictionary biasing (Aho-Corasick over BPE tokens).
- `session.push(pcm: &[f32]) -> Vec<Event>` — accepts arbitrary chunk lengths (internally framed into 40 ms = 640-sample frames; Silero VAD runs in 512-sample = 32 ms chunks).
- `session.finish() -> Vec<Event>` — pads trailing partial frame, runs final full-context pass + EOU closing, emits final `Event::Commit`, and (only if `tinypar` is loaded) may emit `Event::Replace`.

### Events & Word Joining
```rust
pub struct Word {
    pub text: String,
    pub start: f32,
    pub end: f32,
    pub join: bool, // true => concatenate without inserting a space before this word
}

pub enum Event {
    Commit(Vec<Word>),                         // Final words appended to transcript
    Replace(Vec<Word>),                        // Replaces all committed words (only when tinypar is set)
    Partial { open: Vec<Word>, tail: Vec<Word> }, // Non-final words replacing previous Partial
    Eou { at: f32, p: f32 },                   // End-of-turn probability diagnostic
}
```
Note on `Word.join`: when rendering words to text, prepend a space only when the output is non-empty, does not end with whitespace/newline, and `!word.join`.

### File Transcription (`tinyasr::Transcription<'m>`)
- `Transcription::new(m: &'m Models, lang: &str, beam: usize) -> Result<Transcription<'m>, String>`
- `tr.push(pcm: &[f32])` — feed decoded 16 kHz mono chunks incrementally (bounded sliding window uses ~2–3 MiB audio RAM regardless of file length).
- `tr.finish()` — mark EOF.
- Implements `Iterator<Item = Vec<Word>>` — drain ready chunks after each `push` and drain until `None` after `finish`.
- `tr.duration() -> f32` and `tr.position() -> f32` for progress reporting.

## Threading & Safety Notes
- `Models` is read-only after setup (`set_threads` requires `&mut Models`).
- `Session` and `Transcription` are NOT thread-safe per object (`&mut self`); run each inside the dedicated worker thread/process.
- Audio capture callback must NEVER call into TinyASR or allocate; push raw samples into a lock-free `rtrb` ring buffer and resample/pipe to the worker process off the audio thread.
