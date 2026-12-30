use crate::resample::AudioResampler;
use crate::rss::{MemoryUsage, current_memory_usage};
use std::fs::File;
use std::path::Path;
use std::time::{Duration, Instant};
use swar_core::{AsrEvent, Language, SwarError, Word};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{CODEC_TYPE_NULL, DecoderOptions};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

/// Loaded TinyASR engine (owns packed INT4 model + Silero VAD).
pub struct AsrEngine {
    models: tinyasr::Models,
    load_duration: Duration,
    threads: usize,
}

impl AsrEngine {
    /// Stream-load `.tzf` + `silero_vad.onnx` directly from disk and configure threads.
    pub fn load(asr_path: &Path, vad_path: &Path, threads: usize) -> Result<Self, SwarError> {
        let t0 = Instant::now();
        let mut models = tinyasr::Models::load_file(asr_path, vad_path)
            .map_err(|e| SwarError::ModelCorrupt(e.to_string()))?;
        let threads = threads.clamp(1, 16);
        models.set_threads(threads);
        Ok(Self {
            models,
            load_duration: t0.elapsed(),
            threads,
        })
    }

    pub fn load_duration(&self) -> Duration {
        self.load_duration
    }

    pub fn threads(&self) -> usize {
        self.threads
    }

    pub fn langs(&self) -> Vec<String> {
        self.models
            .langs()
            .into_iter()
            .map(ToString::to_string)
            .collect()
    }

    /// Start a live dictation session for exactly one language.
    pub fn start_session(
        &self,
        lang: Language,
        low_cpu: bool,
        hotwords: &[String],
    ) -> Result<LiveSession<'_>, SwarError> {
        let opts = tinyasr::Options {
            clock: None,
            decode_rtf: 0.1,
            beam: tinyasr::DEFAULT_BEAM,
            low_cpu,
        };
        let mut session = tinyasr::Session::new(&self.models, lang.code(), opts)
            .map_err(SwarError::WorkerFailed)?;
        if !hotwords.is_empty() {
            let refs: Vec<&str> = hotwords.iter().map(String::as_str).collect();
            session.set_context_phrases(&refs, tinyasr::DEFAULT_CONTEXT_SCORE);
        }
        Ok(LiveSession { session })
    }

    /// Stream-decode an audio file (WAV, FLAC, MP3, OGG) chunk-by-chunk and transcribe it.
    /// Never holds the entire file as PCM in RAM.
    pub fn transcribe_file(
        &self,
        path: &Path,
        lang: Language,
        hotwords: &[String],
    ) -> Result<FileTranscriptionResult, SwarError> {
        let file = File::open(path)
            .map_err(|e| SwarError::AudioCapture(format!("cannot open audio file: {e}")))?;
        let mss = MediaSourceStream::new(Box::new(file), Default::default());

        let mut hint = Hint::new();
        if let Some(ext) = path.extension().and_then(|s| s.to_str()) {
            hint.with_extension(ext);
        }

        let probed = symphonia::default::get_probe()
            .format(
                &hint,
                mss,
                &FormatOptions::default(),
                &MetadataOptions::default(),
            )
            .map_err(|e| SwarError::AudioCapture(format!("unsupported audio format: {e}")))?;

        let mut format = probed.format;
        let track = format
            .tracks()
            .iter()
            .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
            .ok_or_else(|| SwarError::AudioCapture("no audio track found".into()))?;
        let track_id = track.id;

        let mut decoder = symphonia::default::get_codecs()
            .make(&track.codec_params, &DecoderOptions::default())
            .map_err(|e| SwarError::AudioCapture(format!("audio codec init failed: {e}")))?;

        let mut transcription =
            tinyasr::Transcription::new(&self.models, lang.code(), tinyasr::DEFAULT_BEAM)
                .map_err(SwarError::WorkerFailed)?;
        if !hotwords.is_empty() {
            let refs: Vec<&str> = hotwords.iter().map(String::as_str).collect();
            transcription.set_context_phrases(&refs, tinyasr::DEFAULT_CONTEXT_SCORE);
        }

        let decode_start = Instant::now();
        let mut resampler: Option<AudioResampler> = None;
        let mut sample_buf: Option<SampleBuffer<f32>> = None;
        let mut resampled_chunk: Vec<f32> = Vec::with_capacity(16_384);
        let mut words: Vec<Word> = Vec::new();
        let mut total_16k_samples: u64 = 0;

        loop {
            let packet = match format.next_packet() {
                Ok(p) => p,
                Err(SymphoniaError::IoError(e))
                    if e.kind() == std::io::ErrorKind::UnexpectedEof =>
                {
                    break;
                }
                Err(SymphoniaError::ResetRequired) => {
                    decoder.reset();
                    continue;
                }
                Err(e) => {
                    return Err(SwarError::AudioCapture(format!("audio read error: {e}")));
                }
            };

            if packet.track_id() != track_id {
                continue;
            }

            let decoded = match decoder.decode(&packet) {
                Ok(d) => d,
                Err(SymphoniaError::DecodeError(_)) => continue,
                Err(e) => {
                    return Err(SwarError::AudioCapture(format!("audio decode error: {e}")));
                }
            };

            let spec = *decoded.spec();
            let channels = spec.channels.count();
            let rate = spec.rate;

            if resampler.is_none() {
                resampler = Some(AudioResampler::new(rate, channels)?);
            }

            let sbuf = sample_buf
                .get_or_insert_with(|| SampleBuffer::<f32>::new(decoded.capacity() as u64, spec));
            sbuf.copy_interleaved_ref(decoded);

            resampled_chunk.clear();
            if let Some(r) = resampler.as_mut() {
                r.push_interleaved(sbuf.samples(), &mut resampled_chunk)?;
            }

            if !resampled_chunk.is_empty() {
                total_16k_samples += resampled_chunk.len() as u64;
                transcription.push(&resampled_chunk);
                for piece in transcription.by_ref() {
                    words.extend(piece.into_iter().map(convert_word));
                }
            }
        }

        resampled_chunk.clear();
        if let Some(r) = resampler.as_mut() {
            r.flush(&mut resampled_chunk)?;
        }
        if !resampled_chunk.is_empty() {
            total_16k_samples += resampled_chunk.len() as u64;
            transcription.push(&resampled_chunk);
        }
        transcription.finish();
        for piece in transcription {
            words.extend(piece.into_iter().map(convert_word));
        }

        let decode_duration = decode_start.elapsed();
        let audio_duration_secs = total_16k_samples as f64 / tinyasr::SAMPLE_RATE as f64;
        let rtf = if audio_duration_secs > 0.0 {
            decode_duration.as_secs_f64() / audio_duration_secs
        } else {
            0.0
        };
        let text = swar_core::transcript::join_words(&words);
        let memory = current_memory_usage();

        Ok(FileTranscriptionResult {
            text,
            words,
            audio_duration_secs,
            load_duration: self.load_duration,
            decode_duration,
            rtf,
            threads: self.threads,
            memory,
        })
    }
}

pub struct LiveSession<'m> {
    session: tinyasr::Session<'m>,
}

impl LiveSession<'_> {
    pub fn push(&mut self, pcm_16k: &[f32]) -> Vec<AsrEvent> {
        self.session
            .push(pcm_16k)
            .into_iter()
            .map(convert_event)
            .collect()
    }

    pub fn finish(&mut self) -> Vec<AsrEvent> {
        self.session
            .finish()
            .into_iter()
            .map(convert_event)
            .collect()
    }
}

#[derive(Debug, Clone)]
pub struct FileTranscriptionResult {
    pub text: String,
    pub words: Vec<Word>,
    pub audio_duration_secs: f64,
    pub load_duration: Duration,
    pub decode_duration: Duration,
    pub rtf: f64,
    pub threads: usize,
    pub memory: MemoryUsage,
}

fn convert_word(w: tinyasr::Word) -> Word {
    Word {
        text: w.text,
        start: w.start,
        end: w.end,
        join: w.join,
    }
}

fn convert_event(e: tinyasr::Event) -> AsrEvent {
    match e {
        tinyasr::Event::Commit(words) => AsrEvent::Commit {
            words: words.into_iter().map(convert_word).collect(),
        },
        tinyasr::Event::Replace(words) => AsrEvent::Replace {
            words: words.into_iter().map(convert_word).collect(),
        },
        tinyasr::Event::Partial { open, tail } => AsrEvent::Partial {
            open: open.into_iter().map(convert_word).collect(),
            tail: tail.into_iter().map(convert_word).collect(),
        },
        tinyasr::Event::Eou { at, p } => AsrEvent::Eou { at, p },
    }
}
