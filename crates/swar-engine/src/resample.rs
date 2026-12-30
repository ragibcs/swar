use rubato::{FftFixedInOut, Resampler};
use swar_core::SwarError;

pub const TARGET_SAMPLE_RATE: u32 = tinyasr::SAMPLE_RATE;

/// Stateful, preallocated mono resampler targeting TinyASR's 16 kHz mono f32 input.
pub struct AudioResampler {
    input_rate: u32,
    channels: usize,
    resampler: Option<FftFixedInOut<f32>>,
    pending_mono: Vec<f32>,
    in_buf: Vec<Vec<f32>>,
    out_buf: Vec<Vec<f32>>,
    chunk_size: usize,
}

impl AudioResampler {
    pub fn new(input_rate: u32, channels: usize) -> Result<Self, SwarError> {
        if input_rate == 0 || channels == 0 {
            return Err(SwarError::AudioCapture(format!(
                "invalid audio format: rate={input_rate}, channels={channels}"
            )));
        }

        if input_rate == TARGET_SAMPLE_RATE {
            return Ok(Self {
                input_rate,
                channels,
                resampler: None,
                pending_mono: Vec::with_capacity(2048),
                in_buf: Vec::new(),
                out_buf: Vec::new(),
                chunk_size: 0,
            });
        }

        // Choose a chunk size around ~20ms at input_rate for low latency.
        let desired = ((input_rate as usize) / 50).clamp(160, 2048);
        let resampler =
            FftFixedInOut::<f32>::new(input_rate as usize, TARGET_SAMPLE_RATE as usize, desired, 1)
                .map_err(|e| SwarError::AudioCapture(format!("resampler init failed: {e}")))?;

        let chunk_size = resampler.input_frames_next();
        let in_buf = resampler.input_buffer_allocate(true);
        let out_buf = resampler.output_buffer_allocate(true);

        Ok(Self {
            input_rate,
            channels,
            resampler: Some(resampler),
            pending_mono: Vec::with_capacity(chunk_size * 4),
            in_buf,
            out_buf,
            chunk_size,
        })
    }

    pub fn input_rate(&self) -> u32 {
        self.input_rate
    }

    /// Push interleaved multi-channel PCM and append 16 kHz mono samples into `dst`.
    pub fn push_interleaved(
        &mut self,
        interleaved: &[f32],
        dst: &mut Vec<f32>,
    ) -> Result<(), SwarError> {
        if interleaved.is_empty() {
            return Ok(());
        }
        if self.channels == 1 {
            self.push_mono(interleaved, dst)
        } else {
            let inv = 1.0 / (self.channels as f32);
            if self.resampler.is_none() {
                for frame in interleaved.chunks_exact(self.channels) {
                    let sum: f32 = frame.iter().copied().sum();
                    dst.push(sum * inv);
                }
                Ok(())
            } else {
                for frame in interleaved.chunks_exact(self.channels) {
                    let sum: f32 = frame.iter().copied().sum();
                    self.pending_mono.push(sum * inv);
                }
                self.drain_resampler(dst)
            }
        }
    }

    /// Push already-mono PCM at `input_rate` and append 16 kHz mono samples into `dst`.
    pub fn push_mono(&mut self, mono: &[f32], dst: &mut Vec<f32>) -> Result<(), SwarError> {
        if mono.is_empty() {
            return Ok(());
        }
        if self.resampler.is_none() {
            dst.extend_from_slice(mono);
            return Ok(());
        }
        self.pending_mono.extend_from_slice(mono);
        self.drain_resampler(dst)
    }

    /// Flush remaining buffered samples at end-of-stream (zero-padded to complete the last block).
    pub fn flush(&mut self, dst: &mut Vec<f32>) -> Result<(), SwarError> {
        let Some(resampler) = self.resampler.as_mut() else {
            return Ok(());
        };
        if self.pending_mono.is_empty() {
            return Ok(());
        }
        let valid_in = self.pending_mono.len();
        let needed = self.chunk_size.max(resampler.input_frames_next());
        self.in_buf[0].clear();
        self.in_buf[0].extend_from_slice(&self.pending_mono[..valid_in.min(needed)]);
        self.in_buf[0].resize(needed, 0.0);
        self.pending_mono.clear();

        let (_in_used, out_len) = resampler
            .process_into_buffer(&self.in_buf, &mut self.out_buf, None)
            .map_err(|e| SwarError::AudioCapture(format!("resampler flush failed: {e}")))?;

        let expected_out = ((valid_in as u64 * TARGET_SAMPLE_RATE as u64)
            .div_ceil(self.input_rate as u64)) as usize;
        let emit = out_len.min(expected_out);
        dst.extend_from_slice(&self.out_buf[0][..emit]);
        Ok(())
    }

    fn drain_resampler(&mut self, dst: &mut Vec<f32>) -> Result<(), SwarError> {
        let Some(resampler) = self.resampler.as_mut() else {
            return Ok(());
        };
        while self.pending_mono.len() >= self.chunk_size {
            self.in_buf[0].clear();
            self.in_buf[0].extend_from_slice(&self.pending_mono[..self.chunk_size]);
            self.pending_mono.drain(..self.chunk_size);

            let (_in_used, out_len) = resampler
                .process_into_buffer(&self.in_buf, &mut self.out_buf, None)
                .map_err(|e| SwarError::AudioCapture(format!("resampler step failed: {e}")))?;
            dst.extend_from_slice(&self.out_buf[0][..out_len]);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resamples_48khz_stereo_to_16khz_mono() {
        let mut r = AudioResampler::new(48_000, 2).unwrap();
        let mut stereo = Vec::with_capacity(48_000 * 2);
        for i in 0..48_000 {
            let t = i as f32 / 48_000.0;
            let sample = (2.0 * std::f32::consts::PI * 440.0 * t).sin() * 0.5;
            stereo.push(sample);
            stereo.push(sample);
        }
        let mut out = Vec::new();
        r.push_interleaved(&stereo, &mut out).unwrap();
        r.flush(&mut out).unwrap();

        // Expect ~16,000 samples (within FFT block latency tolerance)
        assert!(
            (15_500..=16_500).contains(&out.len()),
            "unexpected output length: {}",
            out.len()
        );
        // Peak amplitude should remain near 0.5
        let peak = out.iter().map(|s| s.abs()).fold(0.0_f32, f32::max);
        assert!(peak > 0.35 && peak < 0.65, "unexpected peak: {peak}");
    }

    #[test]
    fn passthrough_16khz_mono_is_exact() {
        let mut r = AudioResampler::new(16_000, 1).unwrap();
        let input = vec![0.1, -0.2, 0.3, -0.4];
        let mut out = Vec::new();
        r.push_mono(&input, &mut out).unwrap();
        assert_eq!(out, input);
    }
}
