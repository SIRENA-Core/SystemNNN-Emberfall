//! 16-bit stereo WAV export for the pulled engine PCM.
//!
//! Mirrors `platform/scene/src/audio_export.cpp`: the recorder keeps a
//! `[start_ms, start_ms + duration_ms)` sample window (integer rate math) and
//! writes the covered frames on finish. A run shorter than the window is
//! padded with silence (the C++ player instead aborts; the desktop player
//! only warns so partial runs still produce comparable output).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub struct WavRecorder {
    path: PathBuf,
    sample_rate: u32,
    begin: u64,
    end: u64,
    elapsed: u64,
    samples: Vec<i16>,
}

impl WavRecorder {
    pub fn new(path: PathBuf, sample_rate: u32, start_ms: u32, duration_ms: u32) -> Self {
        let begin = sample_rate as u64 * start_ms as u64 / 1000;
        let end = sample_rate as u64 * (start_ms as u64 + duration_ms as u64) / 1000;
        let capacity = (end.saturating_sub(begin).min(1 << 24)) as usize;
        Self {
            path,
            sample_rate,
            begin,
            end,
            elapsed: 0,
            samples: Vec::with_capacity(capacity.saturating_mul(2)),
        }
    }

    /// Appends interleaved stereo frames; only the configured window is kept.
    pub fn append(&mut self, samples: &[i16], frames: u64) {
        let first = self.elapsed.max(self.begin);
        let last = (self.elapsed + frames).min(self.end);
        if first < last {
            let offset = ((first - self.elapsed) * 2) as usize;
            let length = ((last - first) * 2) as usize;
            if offset + length <= samples.len() {
                self.samples
                    .extend_from_slice(&samples[offset..offset + length]);
            }
        }
        self.elapsed += frames;
    }

    /// Writes the WAV (padding a short window with silence). Returns whether
    /// the full window was covered.
    pub fn finish(self) -> io::Result<(PathBuf, bool)> {
        let expected = (self.end.saturating_sub(self.begin)) as usize * 2;
        let complete = self.samples.len() >= expected;
        let mut samples = self.samples;
        samples.resize(expected, 0);
        if let Some(parent) = self.path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let data_bytes = (samples.len() * 2) as u32;
        let mut bytes = Vec::with_capacity(44 + samples.len() * 2);
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + data_bytes).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes()); // PCM
        bytes.extend_from_slice(&2u16.to_le_bytes()); // stereo
        bytes.extend_from_slice(&self.sample_rate.to_le_bytes());
        bytes.extend_from_slice(&(self.sample_rate * 4).to_le_bytes());
        bytes.extend_from_slice(&4u16.to_le_bytes());
        bytes.extend_from_slice(&16u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&data_bytes.to_le_bytes());
        for sample in samples {
            bytes.extend_from_slice(&(sample as u16).to_le_bytes());
        }
        fs::write(&self.path, bytes)?;
        Ok((self.path, complete))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_slicing_matches_audio_export_math() {
        let mut recorder = WavRecorder::new(PathBuf::from("/tmp/unused.wav"), 10, 100, 100);
        // begin = 10*100/1000 = 1, end = 10*200/1000 = 2; 5 frames pushed.
        assert_eq!((recorder.begin, recorder.end), (1, 2));
        recorder.append(&[0, 0, 2, 4, 6, 8, 10, 12, 14, 16], 5);
        assert_eq!(recorder.samples, vec![2, 4]);
    }

    #[test]
    fn appending_across_calls_keeps_window_order() {
        let mut recorder = WavRecorder::new(PathBuf::from("/tmp/unused.wav"), 1000, 2, 2);
        // begin = 2, end = 4.
        recorder.append(&[0, 1, 2, 3], 2); // frames 0..2
        recorder.append(&[4, 5, 6, 7], 2); // frames 2..4
        recorder.append(&[8, 9], 1); // frame 4, outside
        assert_eq!(recorder.samples, vec![4, 5, 6, 7]);
    }
}
