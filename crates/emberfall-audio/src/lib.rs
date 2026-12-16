//! Desktop audio output (Phase 6): a cpal stream whose callback drains a ring
//! buffer filled by the game thread from `emberfall::Audio::pull`.
//!
//! The engine mixer runs at the session sample rate. [`AudioOutput::start`]
//! asks the default output device for the same rate when its supported
//! configuration ranges allow it; otherwise it falls back to the device
//! default (reported through [`AudioOutput::sample_rate`] and
//! [`AudioOutput::requested_rate_supported`]). No `emberfall` dependency: the
//! desktop crate pushes `i16` stereo frames it pulled itself, so WAV export
//! works with `--no-audio` and no device.

mod ring;

pub use ring::{PcmRing, RingStats};

use std::fmt;
use std::sync::Arc;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, StreamConfig, SupportedStreamConfig};

/// Audio output errors.
#[derive(Debug)]
pub enum AudioError {
    /// The host exposes no default output device.
    NoOutputDevice,
    /// cpal backend failure.
    Cpal(cpal::Error),
    /// The device has no stereo configuration this crate can write.
    NoStereoConfig,
}

impl fmt::Display for AudioError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoOutputDevice => write!(f, "no default audio output device"),
            Self::Cpal(error) => write!(f, "audio backend error: {error}"),
            Self::NoStereoConfig => write!(f, "no stereo output configuration"),
        }
    }
}

impl std::error::Error for AudioError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Cpal(error) => Some(error),
            _ => None,
        }
    }
}

impl From<cpal::Error> for AudioError {
    fn from(error: cpal::Error) -> Self {
        Self::Cpal(error)
    }
}

/// Returns the sample rate of the default output device's preferred
/// configuration, if a device exists. Used to pick `SessionOptions`'
/// `audio.sample_rate` before opening the stream.
pub fn default_output_sample_rate() -> Option<u32> {
    let host = cpal::default_host();
    let device = host.default_output_device()?;
    let config = device.default_output_config().ok()?;
    Some(config.sample_rate())
}

/// Open output stream plus the ring buffer fed by [`AudioOutput::push`].
pub struct AudioOutput {
    // Dropping the stream stops the device callback.
    _stream: cpal::Stream,
    ring: Arc<PcmRing>,
    sample_rate: u32,
    requested_rate: u32,
    channels: u16,
    sample_format: SampleFormat,
}

impl fmt::Debug for AudioOutput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AudioOutput")
            .field("sample_rate", &self.sample_rate)
            .field("requested_rate", &self.requested_rate)
            .field("channels", &self.channels)
            .field("sample_format", &self.sample_format)
            .finish()
    }
}

impl AudioOutput {
    /// Opens the default output device and starts a stream at `requested_rate`
    /// when supported (one second of ring buffer).
    pub fn start(requested_rate: u32) -> Result<Self, AudioError> {
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .ok_or(AudioError::NoOutputDevice)?;
        let (config, sample_format, actual_rate) = choose_config(&device, requested_rate)?;
        let channels = config.channels;
        let ring = Arc::new(PcmRing::new(actual_rate as usize));
        let stream = match sample_format {
            SampleFormat::F32 => build_stream::<f32>(&device, &config, ring.clone())?,
            SampleFormat::I16 => build_stream::<i16>(&device, &config, ring.clone())?,
            SampleFormat::U16 => build_stream::<u16>(&device, &config, ring.clone())?,
            other => {
                return Err(AudioError::Cpal(cpal::Error::with_message(
                    cpal::ErrorKind::UnsupportedConfig,
                    format!("unsupported output sample format {other:?}"),
                )))
            }
        };
        stream.play()?;
        Ok(Self {
            _stream: stream,
            ring,
            sample_rate: actual_rate,
            requested_rate,
            channels,
            sample_format,
        })
    }

    /// Interleaved stereo frames written by the game thread.
    pub fn push(&self, samples: &[i16]) {
        self.ring.push(samples);
    }

    /// Device sample rate actually opened.
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// The rate requested at [`AudioOutput::start`].
    pub fn requested_rate(&self) -> u32 {
        self.requested_rate
    }

    /// `true` when the device runs at the requested rate.
    pub fn requested_rate_supported(&self) -> bool {
        self.sample_rate == self.requested_rate
    }

    pub fn channels(&self) -> u16 {
        self.channels
    }

    pub fn sample_format(&self) -> SampleFormat {
        self.sample_format
    }

    pub fn stats(&self) -> RingStats {
        self.ring.stats()
    }

    /// Pauses/resumes the device callback (fallible on some backends).
    pub fn set_paused(&self, paused: bool) -> Result<(), AudioError> {
        if paused {
            self._stream.pause()?;
        } else {
            self._stream.play()?;
        }
        Ok(())
    }
}

/// Picks a stereo configuration: requested rate first, then the device
/// default, then any supported stereo configuration.
fn choose_config(
    device: &cpal::Device,
    requested_rate: u32,
) -> Result<(StreamConfig, SampleFormat, u32), AudioError> {
    let candidates: Vec<cpal::SupportedStreamConfigRange> =
        device.supported_output_configs()?.collect();
    for format in [SampleFormat::F32, SampleFormat::I16, SampleFormat::U16] {
        for candidate in candidates.iter().filter(|candidate| {
            candidate.channels() >= 2
                && candidate.sample_format() == format
                && candidate.contains_rate(requested_rate)
        }) {
            let chosen: SupportedStreamConfig = candidate.clone().with_sample_rate(requested_rate);
            return Ok((chosen.config(), chosen.sample_format(), chosen.sample_rate()));
        }
    }
    if let Ok(default) = device.default_output_config() {
        if default.channels() >= 2
            && matches!(
                default.sample_format(),
                SampleFormat::F32 | SampleFormat::I16 | SampleFormat::U16
            )
        {
            return Ok((
                default.config(),
                default.sample_format(),
                default.sample_rate(),
            ));
        }
    }
    for format in [SampleFormat::F32, SampleFormat::I16, SampleFormat::U16] {
        if let Some(candidate) = candidates
            .iter()
            .find(|candidate| candidate.channels() >= 2 && candidate.sample_format() == format)
        {
            let chosen = candidate.clone().with_max_sample_rate();
            return Ok((chosen.config(), chosen.sample_format(), chosen.sample_rate()));
        }
    }
    Err(AudioError::NoStereoConfig)
}

fn build_stream<S>(
    device: &cpal::Device,
    config: &StreamConfig,
    ring: Arc<PcmRing>,
) -> Result<cpal::Stream, AudioError>
where
    S: cpal::SizedSample + cpal::FromSample<i16>,
{
    let channels = config.channels as usize;
    let mut frame = [0i16; 2];
    let stream = device.build_output_stream(
        config.clone(),
        move |data: &mut [S], _info| {
            for slot in data.chunks_mut(channels) {
                let _ = ring.pop_frame(&mut frame);
                for (index, sample) in slot.iter_mut().enumerate() {
                    *sample = match index {
                        0 => S::from_sample(frame[0]),
                        1 => S::from_sample(frame[1]),
                        _ => <S as cpal::Sample>::EQUILIBRIUM,
                    };
                }
            }
        },
        move |error| eprintln!("emberfall-audio: output stream error: {error}"),
        None,
    )?;
    Ok(stream)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_capacity_one_second_for_device_rate() {
        let ring = PcmRing::new(48_000);
        assert!(ring.is_empty());
        assert_eq!(ring.stats().pushed_frames, 0);
    }

    #[test]
    fn audio_error_display_is_stable() {
        let error = AudioError::Cpal(cpal::Error::with_message(
            cpal::ErrorKind::DeviceNotAvailable,
            "gone",
        ));
        assert!(error.to_string().starts_with("audio backend error"));
        assert_eq!(AudioError::NoOutputDevice.to_string(), "no default audio output device");
    }
}
