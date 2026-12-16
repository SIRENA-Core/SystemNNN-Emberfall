//! Borrowed audio handle, audio events and audio statistics.

use std::marker::PhantomData;
use std::ptr;

use nnn_sys as sys;

use crate::ffi::{self, copy_borrowed_bytes, copied_i32_array};
use crate::session::Session;
use crate::state::SystemPayload;
use crate::Error;

/// One mirrored `nnn::SystemEvent` taken from the session queue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioEvent {
    pub script: Vec<u8>,
    pub word: u32,
    pub identify: u32,
    pub opcode: u32,
    pub payload: SystemPayload,
    pub primary: i32,
    pub trailing: Option<i32>,
    pub text: Option<Vec<u8>>,
    pub parameters: Vec<i32>,
}

/// Options for [`Audio::load_snapshot`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AudioSnapshotOptions {
    pub keep_music_position: bool,
    /// `None` passes `std::nullopt`; `Some(mask)` selects the jump voice mask.
    pub jump_voice_mask: Option<u32>,
    pub finish_script_fades: bool,
    pub restart_music: bool,
}

/// Scalar audio mixer statistics (`ef_audio_stats`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AudioStats {
    pub events: u64,
    pub plays: u64,
    pub controls: u64,
    pub decoded: u64,
    pub cache_hits: u64,
    pub missing: u64,
    pub errors: u64,
    pub output_frames: u64,
    pub nonzero_frames: u64,
    pub clipped_frames: u64,
    pub music_frames: u64,
    pub voice_frames: u64,
    pub sound_frames: u64,
    pub overlapping_frames: u64,
    pub music_segment_changes: u64,
    pub music_loops: u64,
    pub peak: i32,
}

/// Borrowed audio handle owned by the caller and released with
/// `ef_audio_release` on drop. Its lifetime is tied to the `Session` it was
/// created from; the session must outlive it.
pub struct Audio<'a> {
    raw: *mut sys::ef_audio,
    _session: PhantomData<&'a Session>,
}

impl Session {
    /// Returns a borrowed audio handle for this session.
    pub fn audio(&self) -> Result<Audio<'_>, Error> {
        let mut raw: *mut sys::ef_audio = ptr::null_mut();
        // SAFETY: self.raw is a live session and raw points to a writable local.
        let status = unsafe { sys::ef_session_audio(self.raw, &mut raw) };
        ffi::check(status)?;
        if raw.is_null() {
            return Err(Error::unknown("ef_session_audio returned a null handle"));
        }
        Ok(Audio {
            raw,
            _session: PhantomData,
        })
    }

    /// Takes and clears all queued audio events from the session.
    pub fn take_audio_events(&mut self) -> Result<Vec<AudioEvent>, Error> {
        let mut dto = ffi::AudioEventArrayDto::zeroed();
        // SAFETY: self.raw is live; dto is owned by the guard and released by
        // ef_audio_event_array_free.
        let status = unsafe { sys::ef_session_take_audio_events(self.raw, &mut dto.0) };
        ffi::check(status)?;
        let array = &dto.0;
        if array.items.is_null() || array.count == 0 {
            return Ok(Vec::new());
        }
        // SAFETY: on success items points to count ef_audio_event values.
        let items = unsafe { std::slice::from_raw_parts(array.items, array.count as usize) };
        let mut events = Vec::with_capacity(items.len());
        for item in items {
            // SAFETY: each ef_bytes span belongs to the DTO and is copied
            // before the guard frees it.
            let event = unsafe {
                AudioEvent {
                    script: copy_borrowed_bytes(&item.script),
                    word: item.word,
                    identify: item.identify,
                    opcode: item.opcode,
                    payload: SystemPayload::from_i32(item.payload),
                    primary: item.primary,
                    trailing: (item.has_trailing != 0).then_some(item.trailing),
                    text: (item.has_text != 0).then(|| copy_borrowed_bytes(&item.text)),
                    parameters: copied_i32_array(item.parameters, item.parameter_count),
                }
            };
            events.push(event);
        }
        Ok(events)
    }
}

impl Audio<'_> {
    /// Pulls `frames` interleaved stereo PCM16 frames into `stereo`.
    ///
    /// `stereo` must hold at least `frames * 2` samples; a short buffer is
    /// rejected before reaching the facade.
    pub fn pull(&mut self, stereo: &mut [i16], frames: usize) -> Result<(), Error> {
        let samples = frames
            .checked_mul(2)
            .ok_or_else(|| Error::invalid_argument("frame count overflows sample count"))?;
        if stereo.len() < samples {
            return Err(Error::invalid_argument(
                "stereo buffer is smaller than frames * 2 samples",
            ));
        }
        // SAFETY: self.raw is live; stereo provides at least frames * 2
        // writable samples, which is what ef_audio_pull writes.
        let status = unsafe { sys::ef_audio_pull(self.raw, stereo.as_mut_ptr(), frames) };
        ffi::check(status)
    }

    /// Pulls as many stereo frames as fit in `stereo` (which must contain an
    /// even number of samples) and returns the number of frames pulled.
    pub fn pull_interleaved(&mut self, stereo: &mut [i16]) -> Result<usize, Error> {
        if stereo.len() % 2 != 0 {
            return Err(Error::invalid_argument(
                "interleaved stereo buffer must contain an even number of samples",
            ));
        }
        let frames = stereo.len() / 2;
        self.pull(stereo, frames)?;
        Ok(frames)
    }

    pub fn sample_rate(&self) -> Result<u32, Error> {
        let raw = self.raw;
        ffi::u32_out(|out| unsafe { sys::ef_audio_sample_rate(raw, out) })
    }

    /// Live category volume settings, clamped to 0..=100 by the native side.
    pub fn set_volumes(
        &mut self,
        music: i32,
        sound: i32,
        voice: i32,
        effect_voice: i32,
    ) -> Result<(), Error> {
        // SAFETY: self.raw is a live audio handle.
        let status = unsafe {
            sys::ef_audio_set_volumes(self.raw, music, sound, voice, effect_voice)
        };
        ffi::check(status)
    }

    pub fn set_master_volume(&mut self, volume: i32) -> Result<(), Error> {
        // SAFETY: self.raw is a live audio handle.
        let status = unsafe { sys::ef_audio_set_master_volume(self.raw, volume) };
        ffi::check(status)
    }

    pub fn set_character_volume(
        &mut self,
        index: u32,
        steps: i32,
        enabled: bool,
    ) -> Result<(), Error> {
        // SAFETY: self.raw is a live audio handle.
        let status = unsafe {
            sys::ef_audio_set_character_volume(self.raw, index, steps, enabled as i32)
        };
        ffi::check(status)
    }

    pub fn set_system_voice_selection(&mut self, index: u32) -> Result<(), Error> {
        // SAFETY: self.raw is a live audio handle.
        let status = unsafe { sys::ef_audio_set_system_voice_selection(self.raw, index) };
        ffi::check(status)
    }

    pub fn set_voice_off(&mut self, flags: &[u32; 32]) -> Result<(), Error> {
        // SAFETY: self.raw is live and flags is exactly 32 u32 values.
        let status = unsafe { sys::ef_audio_set_voice_off(self.raw, flags.as_ptr()) };
        ffi::check(status)
    }

    /// Re-applies RuntimeContext parameters (volumes, switches) to the mixer.
    pub fn apply_runtime_parameters(&mut self) -> Result<(), Error> {
        // SAFETY: self.raw is a live audio handle.
        let status = unsafe { sys::ef_audio_apply_runtime_parameters(self.raw) };
        ffi::check(status)
    }

    pub fn stats(&self) -> Result<AudioStats, Error> {
        let mut dto: sys::ef_audio_stats = unsafe { std::mem::zeroed() };
        // SAFETY: self.raw is live and dto is a writable local struct.
        let status = unsafe { sys::ef_audio_get_stats(self.raw, &mut dto) };
        ffi::check(status)?;
        Ok(AudioStats {
            events: dto.events,
            plays: dto.plays,
            controls: dto.controls,
            decoded: dto.decoded,
            cache_hits: dto.cache_hits,
            missing: dto.missing,
            errors: dto.errors,
            output_frames: dto.output_frames,
            nonzero_frames: dto.nonzero_frames,
            clipped_frames: dto.clipped_frames,
            music_frames: dto.music_frames,
            voice_frames: dto.voice_frames,
            sound_frames: dto.sound_frames,
            overlapping_frames: dto.overlapping_frames,
            music_segment_changes: dto.music_segment_changes,
            music_loops: dto.music_loops,
            peak: dto.peak,
        })
    }

    /// Saves the mixer snapshot payload (`GameAudio::save_snapshot`).
    pub fn save_snapshot(&self) -> Result<Vec<u8>, Error> {
        let raw = self.raw;
        ffi::bytes_out(|out| unsafe { sys::ef_audio_save_snapshot(raw, out) })
    }

    /// Restores a mixer snapshot payload saved by [`Audio::save_snapshot`].
    pub fn load_snapshot(
        &mut self,
        bytes: &[u8],
        options: &AudioSnapshotOptions,
    ) -> Result<(), Error> {
        // SAFETY: self.raw is live; bytes stays alive for the call (an empty
        // slice still yields a non-null pointer).
        let status = unsafe {
            sys::ef_audio_load_snapshot(
                self.raw,
                bytes.as_ptr(),
                bytes.len(),
                options.keep_music_position as i32,
                options.jump_voice_mask.is_some() as i32,
                options.jump_voice_mask.unwrap_or(0),
                options.finish_script_fades as i32,
                options.restart_music as i32,
            )
        };
        ffi::check(status)
    }

    /// Validates an audio snapshot payload without a live mixer.
    pub fn inspect_snapshot(bytes: &[u8]) -> Result<(), Error> {
        // SAFETY: bytes stays alive for the call and is non-null even when
        // empty; the facade only borrows it.
        let status = unsafe { sys::ef_audio_inspect_snapshot(bytes.as_ptr(), bytes.len()) };
        ffi::check(status)
    }
}

impl Drop for Audio<'_> {
    fn drop(&mut self) {
        // SAFETY: self.raw was returned by ef_session_audio and is released
        // exactly once here; ef_audio_release only deletes the wrapper.
        unsafe { sys::ef_audio_release(self.raw) };
        self.raw = ptr::null_mut();
    }
}

impl std::fmt::Debug for Audio<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Audio").field("raw", &self.raw).finish()
    }
}
