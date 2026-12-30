use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Sample, SampleFormat, Stream, StreamConfig};
use rtrb::{Consumer, Producer, RingBuffer};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use swar_core::SwarError;

/// Lock-free atomic metrics shared between the audio callback and the daemon consumer.
#[derive(Debug, Default)]
pub struct CaptureMetrics {
    rms_bits: AtomicU32,
    overflowed: AtomicBool,
    dropped_samples: AtomicU64,
    disconnected: AtomicBool,
}

impl CaptureMetrics {
    pub fn rms(&self) -> f32 {
        f32::from_bits(self.rms_bits.load(Ordering::Relaxed))
    }

    pub fn overflowed(&self) -> bool {
        self.overflowed.load(Ordering::Relaxed)
    }

    pub fn dropped_samples(&self) -> u64 {
        self.dropped_samples.load(Ordering::Relaxed)
    }

    pub fn disconnected(&self) -> bool {
        self.disconnected.load(Ordering::Acquire)
    }

    #[inline]
    fn record_rms(&self, rms: f32) {
        self.rms_bits.store(rms.to_bits(), Ordering::Relaxed);
    }

    #[inline]
    fn record_drop(&self, count: u64) {
        self.overflowed.store(true, Ordering::Relaxed);
        self.dropped_samples.fetch_add(count, Ordering::Relaxed);
    }

    #[inline]
    fn mark_disconnected(&self) {
        self.disconnected.store(true, Ordering::Release);
    }
}

/// Consumer side of a live capture stream (lives on the daemon's audio pump thread).
pub struct CaptureHandle {
    pub consumer: Consumer<f32>,
    pub sample_rate: u32,
    pub device_name: String,
    pub metrics: Arc<CaptureMetrics>,
}

/// Active microphone stream. Dropping `CaptureSession` immediately closes the audio device.
pub struct CaptureSession {
    _stream: Stream,
}

/// List available input device names via PipeWire/ALSA (`cpal`).
pub fn list_input_devices() -> Result<Vec<String>, SwarError> {
    let host = cpal::default_host();
    let devices = host
        .input_devices()
        .map_err(|e| SwarError::AudioCapture(format!("failed to enumerate inputs: {e}")))?;
    let mut names = Vec::new();
    for dev in devices {
        if let Ok(name) = dev.name() {
            names.push(name);
        }
    }
    Ok(names)
}

impl CaptureSession {
    /// Start capturing mono audio into a preallocated lock-free ring buffer (`buffer_secs` seconds).
    ///
    /// Rules enforced in the audio callback:
    /// - NO heap allocation
    /// - NO locking
    /// - NO logging
    /// - NO I/O
    pub fn start(
        preferred_device: Option<&str>,
        buffer_secs: usize,
    ) -> Result<(Self, CaptureHandle), SwarError> {
        let host = cpal::default_host();
        let device = if let Some(wanted) = preferred_device.filter(|s| !s.is_empty()) {
            let mut found = None;
            if let Ok(devs) = host.input_devices() {
                for d in devs {
                    if d.name().ok().as_deref() == Some(wanted) {
                        found = Some(d);
                        break;
                    }
                }
            }
            found.ok_or(SwarError::MicDisconnected)?
        } else {
            host.default_input_device()
                .ok_or(SwarError::MicDisconnected)?
        };

        let device_name = device.name().unwrap_or_else(|_| "default".to_string());

        let supported = device
            .default_input_config()
            .map_err(|_| SwarError::MicDisconnected)?;

        let sample_rate = supported.sample_rate().0;
        let channels = supported.channels() as usize;
        let sample_format = supported.sample_format();
        let config: StreamConfig = supported.into();

        // Preallocate lock-free ring buffer large enough to hold audio while model loads.
        let capacity = (sample_rate as usize)
            .saturating_mul(buffer_secs.clamp(4, 30))
            .max(16_384);
        let (producer, consumer) = RingBuffer::<f32>::new(capacity);
        let metrics = Arc::new(CaptureMetrics::default());

        let stream = build_input_stream(
            &device,
            &config,
            sample_format,
            channels,
            producer,
            Arc::clone(&metrics),
        )?;

        stream
            .play()
            .map_err(|e| SwarError::AudioCapture(format!("failed to start audio stream: {e}")))?;

        let handle = CaptureHandle {
            consumer,
            sample_rate,
            device_name,
            metrics,
        };
        Ok((Self { _stream: stream }, handle))
    }
}

fn build_input_stream(
    device: &cpal::Device,
    config: &StreamConfig,
    format: SampleFormat,
    channels: usize,
    mut producer: Producer<f32>,
    metrics: Arc<CaptureMetrics>,
) -> Result<Stream, SwarError> {
    let err_metrics = Arc::clone(&metrics);
    let err_fn = move |_err| {
        // Real-time safe error flag only: zero locking, zero logging, zero allocation.
        err_metrics.mark_disconnected();
    };

    let ch = channels.max(1);
    let inv_ch = 1.0 / (ch as f32);

    let stream = match format {
        SampleFormat::F32 => device.build_input_stream(
            config,
            move |data: &[f32], _| {
                push_mono_slice(data, ch, inv_ch, &mut producer, &metrics, |s| s);
            },
            err_fn,
            None,
        ),
        SampleFormat::I16 => device.build_input_stream(
            config,
            move |data: &[i16], _| {
                push_mono_slice(data, ch, inv_ch, &mut producer, &metrics, |s| {
                    s.to_sample::<f32>()
                });
            },
            err_fn,
            None,
        ),
        SampleFormat::U16 => device.build_input_stream(
            config,
            move |data: &[u16], _| {
                push_mono_slice(data, ch, inv_ch, &mut producer, &metrics, |s| {
                    s.to_sample::<f32>()
                });
            },
            err_fn,
            None,
        ),
        SampleFormat::I32 => device.build_input_stream(
            config,
            move |data: &[i32], _| {
                push_mono_slice(data, ch, inv_ch, &mut producer, &metrics, |s| {
                    s.to_sample::<f32>()
                });
            },
            err_fn,
            None,
        ),
        other => {
            return Err(SwarError::AudioCapture(format!(
                "unsupported sample format: {other:?}"
            )));
        }
    }
    .map_err(|e| SwarError::AudioCapture(format!("failed to build input stream: {e}")))?;

    Ok(stream)
}

/// Strictly real-time safe inner loop: no allocation, no locks, no logging, no I/O.
#[inline]
fn push_mono_slice<T: Copy>(
    data: &[T],
    channels: usize,
    inv_channels: f32,
    producer: &mut Producer<f32>,
    metrics: &CaptureMetrics,
    to_f32: impl Fn(T) -> f32,
) {
    let mut sum_sq = 0.0_f32;
    let mut frames = 0_u32;
    let mut dropped = 0_u64;

    for frame in data.chunks_exact(channels) {
        let mut acc = 0.0_f32;
        for &s in frame {
            acc += to_f32(s);
        }
        let mono = acc * inv_channels;
        sum_sq += mono * mono;
        frames += 1;

        if producer.push(mono).is_err() {
            dropped += 1;
        }
    }

    if frames > 0 {
        let rms = (sum_sq / frames as f32).sqrt();
        metrics.record_rms(rms);
    }
    if dropped > 0 {
        metrics.record_drop(dropped);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_buffer_overflow_sets_metrics_without_panicking() {
        let (mut prod, mut cons) = RingBuffer::<f32>::new(4);
        let metrics = CaptureMetrics::default();
        let samples = [0.5_f32; 10];
        push_mono_slice(&samples, 1, 1.0, &mut prod, &metrics, |s| s);

        assert!(metrics.overflowed());
        assert_eq!(metrics.dropped_samples(), 6);
        assert!((metrics.rms() - 0.5).abs() < 1e-4);

        let mut drained = Vec::new();
        while let Ok(s) = cons.pop() {
            drained.push(s);
        }
        assert_eq!(drained.len(), 4);
    }
}
