//! Safe session options, audio settings and callback trampolines.

use std::cell::RefCell;
use std::ffi::{c_char, c_void, CStr, CString};
use std::ptr;

use nnn_sys as sys;

use crate::runtime::Runtime;
use crate::Error;

/// Default filename encoder: converts a UTF-8 filename component into the
/// original CP932 (Windows-31J / Shift_JIS) bytes.
///
/// Returns `None` when the input cannot be represented without substitution
/// (for example emoji); the facade treats that as an unrepresentable filename.
pub fn cp932_filename_encoder(utf8: &str) -> Option<Vec<u8>> {
    let (encoded, _, had_errors) = encoding_rs::SHIFT_JIS.encode(utf8);
    if had_errors {
        return None;
    }
    Some(encoded.into_owned())
}

/// Audio configuration mapped onto `ef_audio_settings` / `nnn::audio::Settings`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioSettings {
    pub sample_rate: u32,
    pub music_volume: i32,
    pub sound_volume: i32,
    pub voice_volume: i32,
    pub effect_voice_volume: i32,
    pub character_volume_step: i32,
    pub default_music_fade_in: i32,
    pub default_music_fade_out: i32,
    pub record_events: bool,
    pub cache_bytes: u64,
    pub master_volume: i32,
    pub system_sound_volume: i32,
    pub enabled: bool,
    pub directsound_gain: bool,
}

impl AudioSettings {
    fn from_raw(raw: &sys::ef_audio_settings) -> Self {
        Self {
            sample_rate: raw.sample_rate,
            music_volume: raw.music_volume,
            sound_volume: raw.sound_volume,
            voice_volume: raw.voice_volume,
            effect_voice_volume: raw.effect_voice_volume,
            character_volume_step: raw.character_volume_step,
            default_music_fade_in: raw.default_music_fade_in,
            default_music_fade_out: raw.default_music_fade_out,
            record_events: raw.record_events != 0,
            cache_bytes: raw.cache_bytes,
            master_volume: raw.master_volume,
            system_sound_volume: raw.system_sound_volume,
            enabled: raw.enabled != 0,
            directsound_gain: raw.directsound_gain != 0,
        }
    }

    fn write_raw(&self, raw: &mut sys::ef_audio_settings) {
        raw.sample_rate = self.sample_rate;
        raw.music_volume = self.music_volume;
        raw.sound_volume = self.sound_volume;
        raw.voice_volume = self.voice_volume;
        raw.effect_voice_volume = self.effect_voice_volume;
        raw.character_volume_step = self.character_volume_step;
        raw.default_music_fade_in = self.default_music_fade_in;
        raw.default_music_fade_out = self.default_music_fade_out;
        raw.record_events = self.record_events as i32;
        raw.cache_bytes = self.cache_bytes;
        raw.master_volume = self.master_volume;
        raw.system_sound_volume = self.system_sound_volume;
        raw.enabled = self.enabled as i32;
        raw.directsound_gain = self.directsound_gain as i32;
    }
}

impl Default for AudioSettings {
    fn default() -> Self {
        let mut options: sys::ef_session_options = unsafe { std::mem::zeroed() };
        // SAFETY: ef_session_options_init fills the struct with native defaults.
        unsafe { sys::ef_session_options_init(&mut options) };
        Self::from_raw(&options.audio)
    }
}

/// Rust callbacks stored inside a stable heap allocation (`Box`) for the
/// lifetime of the session that uses them.
pub struct CallbackState {
    /// UTF-8 filename component -> CP932 bytes; `None` rejects the name.
    /// Defaults to [`cp932_filename_encoder`].
    pub filename_encoder: Option<Box<dyn Fn(&str) -> Option<Vec<u8>>>>,
    /// Returns `(YYYYMMDD, milliseconds since midnight)` or `None`.
    pub local_clock: Option<Box<dyn Fn() -> Option<(i32, i32)>>>,
    /// Receives script debug output as original bytes.
    pub script_debug_output: Option<Box<dyn Fn(&[u8])>>,
}

impl Default for CallbackState {
    fn default() -> Self {
        Self {
            filename_encoder: Some(Box::new(cp932_filename_encoder)),
            local_clock: None,
            script_debug_output: None,
        }
    }
}

impl std::fmt::Debug for CallbackState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CallbackState")
            .field("filename_encoder", &self.filename_encoder.is_some())
            .field("local_clock", &self.local_clock.is_some())
            .field("script_debug_output", &self.script_debug_output.is_some())
            .finish()
    }
}

/// Safe session options mapped onto `ef_session_options`.
///
/// Defaults are read from `ef_session_options_init`. Callbacks are stored in a
/// `Box<CallbackState>` inside this value; a successful `Session::create`
/// moves that box into the session so its address stays stable until the
/// session is destroyed. Reusing the same options value for a second session
/// therefore requires installing callbacks again.
pub struct SessionOptions<'a> {
    pub width: i32,
    pub height: i32,
    pub frame_ms: u32,
    pub cache_bytes: u64,
    /// Entry script relative to the game root; empty or `"sys.spt"` selects
    /// the default.
    pub entry: String,
    pub standalone_script: bool,
    pub audio: AudioSettings,
    pub queue_audio_events: bool,
    /// Optional runtime borrowed for the duration of `Session::create`; the
    /// session retains a shared reference internally.
    pub runtime: Option<&'a Runtime>,
    /// Zero-based film labels of the entry script in playback order.
    pub replay_films: Vec<i32>,
    pub replay_hidden_layers: u32,
    /// Explicit script RNG seed; `None` keeps the PC initRandomSeed policy.
    pub random_seed: Option<u32>,
    pub analyze_executable: bool,
    /// Callback storage. Normally managed through the `with_*` / `set_*`
    /// builders; public so `..Default::default()` struct literals work.
    pub callbacks: RefCell<Option<Box<CallbackState>>>,
}

impl std::fmt::Debug for SessionOptions<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionOptions")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("frame_ms", &self.frame_ms)
            .field("cache_bytes", &self.cache_bytes)
            .field("entry", &self.entry)
            .field("standalone_script", &self.standalone_script)
            .field("audio", &self.audio)
            .field("queue_audio_events", &self.queue_audio_events)
            .field("runtime", &self.runtime.map(|r| r.as_raw()))
            .field("replay_films", &self.replay_films)
            .field("replay_hidden_layers", &self.replay_hidden_layers)
            .field("random_seed", &self.random_seed)
            .field("analyze_executable", &self.analyze_executable)
            .field(
                "callbacks",
                &self.callbacks.borrow().as_ref().map(|c| c.filename_encoder.is_some()),
            )
            .finish()
    }
}

impl<'a> Default for SessionOptions<'a> {
    fn default() -> Self {
        let mut raw: sys::ef_session_options = unsafe { std::mem::zeroed() };
        // SAFETY: ef_session_options_init fills the struct with native defaults.
        unsafe { sys::ef_session_options_init(&mut raw) };
        let entry = if raw.entry.is_null() {
            String::new()
        } else {
            // SAFETY: init points entry at a static string literal.
            unsafe { CStr::from_ptr(raw.entry) }
                .to_string_lossy()
                .into_owned()
        };
        Self {
            width: raw.width,
            height: raw.height,
            frame_ms: raw.frame_ms,
            cache_bytes: raw.cache_bytes,
            entry,
            standalone_script: raw.standalone_script != 0,
            audio: AudioSettings::from_raw(&raw.audio),
            queue_audio_events: raw.queue_audio_events != 0,
            runtime: None,
            replay_films: Vec::new(),
            replay_hidden_layers: raw.replay_hidden_layers,
            random_seed: (raw.has_random_seed != 0).then_some(raw.random_seed as u32),
            analyze_executable: raw.analyze_executable != 0,
            callbacks: RefCell::new(Some(Box::new(CallbackState::default()))),
        }
    }
}

impl<'a> SessionOptions<'a> {
    pub fn with_width(mut self, width: i32) -> Self {
        self.width = width;
        self
    }

    pub fn with_height(mut self, height: i32) -> Self {
        self.height = height;
        self
    }

    pub fn with_size(mut self, width: i32, height: i32) -> Self {
        self.width = width;
        self.height = height;
        self
    }

    pub fn with_frame_ms(mut self, frame_ms: u32) -> Self {
        self.frame_ms = frame_ms;
        self
    }

    pub fn with_cache_bytes(mut self, cache_bytes: u64) -> Self {
        self.cache_bytes = cache_bytes;
        self
    }

    pub fn with_entry(mut self, entry: impl Into<String>) -> Self {
        self.entry = entry.into();
        self
    }

    pub fn with_standalone_script(mut self, standalone: bool) -> Self {
        self.standalone_script = standalone;
        self
    }

    pub fn with_audio(mut self, audio: AudioSettings) -> Self {
        self.audio = audio;
        self
    }

    pub fn with_queue_audio_events(mut self, queue: bool) -> Self {
        self.queue_audio_events = queue;
        self
    }

    pub fn with_runtime(mut self, runtime: &'a Runtime) -> Self {
        self.runtime = Some(runtime);
        self
    }

    pub fn with_replay_films(mut self, films: Vec<i32>) -> Self {
        self.replay_films = films;
        self
    }

    pub fn with_replay_hidden_layers(mut self, hidden: u32) -> Self {
        self.replay_hidden_layers = hidden;
        self
    }

    pub fn with_random_seed(mut self, seed: u32) -> Self {
        self.random_seed = Some(seed);
        self
    }

    pub fn without_random_seed(mut self) -> Self {
        self.random_seed = None;
        self
    }

    pub fn with_analyze_executable(mut self, analyze: bool) -> Self {
        self.analyze_executable = analyze;
        self
    }

    fn ensure_callbacks(&mut self) -> &mut CallbackState {
        let slot = self.callbacks.get_mut();
        if slot.is_none() {
            *slot = Some(Box::new(CallbackState::default()));
        }
        slot.as_deref_mut().expect("callbacks just populated")
    }

    /// Installs a filename encoder; `None` from the closure rejects a name.
    pub fn set_filename_encoder<F>(&mut self, encoder: F)
    where
        F: Fn(&str) -> Option<Vec<u8>> + 'static,
    {
        self.ensure_callbacks().filename_encoder = Some(Box::new(encoder));
    }

    pub fn with_filename_encoder<F>(mut self, encoder: F) -> Self
    where
        F: Fn(&str) -> Option<Vec<u8>> + 'static,
    {
        self.set_filename_encoder(encoder);
        self
    }

    /// Removes the filename encoder (the native facade then uses its default
    /// no-op encoder).
    pub fn clear_filename_encoder(&mut self) {
        self.ensure_callbacks().filename_encoder = None;
    }

    pub fn without_filename_encoder(mut self) -> Self {
        self.clear_filename_encoder();
        self
    }

    pub fn set_local_clock<F>(&mut self, clock: F)
    where
        F: Fn() -> Option<(i32, i32)> + 'static,
    {
        self.ensure_callbacks().local_clock = Some(Box::new(clock));
    }

    pub fn with_local_clock<F>(mut self, clock: F) -> Self
    where
        F: Fn() -> Option<(i32, i32)> + 'static,
    {
        self.set_local_clock(clock);
        self
    }

    pub fn clear_local_clock(&mut self) {
        self.ensure_callbacks().local_clock = None;
    }

    pub fn with_script_debug_output<F>(mut self, output: F) -> Self
    where
        F: Fn(&[u8]) + 'static,
    {
        self.set_script_debug_output(output);
        self
    }

    pub fn set_script_debug_output<F>(&mut self, output: F)
    where
        F: Fn(&[u8]) + 'static,
    {
        self.ensure_callbacks().script_debug_output = Some(Box::new(output));
    }

    pub fn clear_script_debug_output(&mut self) {
        self.ensure_callbacks().script_debug_output = None;
    }

    pub(crate) fn take_callbacks(&self) -> Option<Box<CallbackState>> {
        self.callbacks.borrow_mut().take()
    }

    pub(crate) fn restore_callbacks(&self, callbacks: Option<Box<CallbackState>>) {
        if callbacks.is_some() && self.callbacks.borrow().is_none() {
            *self.callbacks.borrow_mut() = callbacks;
        }
    }

    /// Builds the native options struct. `entry` must stay alive for the
    /// duration of the create call; `callbacks` must keep the same Box address
    /// until the session is destroyed.
    pub(crate) fn to_raw(
        &self,
        entry: &CStr,
        callbacks: &mut Option<Box<CallbackState>>,
    ) -> sys::ef_session_options {
        let mut raw: sys::ef_session_options = unsafe { std::mem::zeroed() };
        // SAFETY: ef_session_options_init fills every field with defaults.
        unsafe { sys::ef_session_options_init(&mut raw) };
        raw.width = self.width;
        raw.height = self.height;
        raw.frame_ms = self.frame_ms;
        raw.cache_bytes = self.cache_bytes;
        raw.entry = entry.as_ptr();
        raw.standalone_script = self.standalone_script as i32;
        self.audio.write_raw(&mut raw.audio);
        raw.queue_audio_events = self.queue_audio_events as i32;
        raw.runtime = self
            .runtime
            .map(|runtime| runtime.as_raw())
            .unwrap_or(ptr::null_mut());
        raw.replay_films = if self.replay_films.is_empty() {
            ptr::null()
        } else {
            self.replay_films.as_ptr()
        };
        raw.replay_film_count = self.replay_films.len() as u32;
        raw.replay_hidden_layers = self.replay_hidden_layers;
        match self.random_seed {
            Some(seed) => {
                raw.random_seed = seed as i64;
                raw.has_random_seed = 1;
            }
            None => {
                raw.random_seed = 0;
                raw.has_random_seed = 0;
            }
        }
        raw.analyze_executable = self.analyze_executable as i32;
        raw.callbacks = callback_table(callbacks);
        raw
    }
}

fn callback_table(callbacks: &mut Option<Box<CallbackState>>) -> sys::ef_session_callbacks {
    match callbacks.as_deref_mut() {
        None => sys::ef_session_callbacks {
            filename_encoder: None,
            local_clock: None,
            script_debug_output: None,
            user: ptr::null_mut(),
        },
        Some(state) => {
            let user = state as *mut CallbackState as *mut c_void;
            sys::ef_session_callbacks {
                filename_encoder: if state.filename_encoder.is_some() {
                    Some(filename_encoder_trampoline)
                } else {
                    None
                },
                local_clock: if state.local_clock.is_some() {
                    Some(local_clock_trampoline)
                } else {
                    None
                },
                script_debug_output: if state.script_debug_output.is_some() {
                    Some(script_debug_output_trampoline)
                } else {
                    None
                },
                user,
            }
        }
    }
}

unsafe fn callback_state<'a>(user: *mut c_void) -> Option<&'a CallbackState> {
    if user.is_null() {
        None
    } else {
        Some(&*(user as *const CallbackState))
    }
}

/// Trampoline for `ef_filename_encoder_cb`. Implements the two-call contract:
/// returns the required byte length, or -1 when unrepresentable or on panic.
unsafe extern "C" fn filename_encoder_trampoline(
    user: *mut c_void,
    utf8: *const c_char,
    utf8_len: usize,
    out: *mut c_char,
    out_cap: usize,
) -> i32 {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Option<Vec<u8>> {
        let state = callback_state(user)?;
        let encoder = state.filename_encoder.as_ref()?;
        if utf8.is_null() && utf8_len != 0 {
            return None;
        }
        let input: &[u8] = if utf8_len == 0 {
            &[]
        } else {
            std::slice::from_raw_parts(utf8 as *const u8, utf8_len)
        };
        let text = std::str::from_utf8(input).ok()?;
        encoder(text)
    }));
    let encoded = match result {
        Ok(Some(encoded)) => encoded,
        _ => return -1,
    };
    if encoded.len() > i32::MAX as usize {
        return -1;
    }
    if !out.is_null() && out_cap >= encoded.len() && !encoded.is_empty() {
        std::ptr::copy_nonoverlapping(encoded.as_ptr(), out as *mut u8, encoded.len());
    }
    encoded.len() as i32
}

/// Trampoline for `ef_local_clock_cb`. Returns 1 on success, 0 on failure or
/// panic.
unsafe extern "C" fn local_clock_trampoline(
    user: *mut c_void,
    date: *mut i32,
    milliseconds: *mut i32,
) -> i32 {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(
        || -> Option<(i32, i32)> {
            let state = callback_state(user)?;
            let clock = state.local_clock.as_ref()?;
            clock()
        },
    ));
    match result {
        Ok(Some((value_date, value_ms))) => {
            if !date.is_null() {
                *date = value_date;
            }
            if !milliseconds.is_null() {
                *milliseconds = value_ms;
            }
            1
        }
        _ => 0,
    }
}

/// Trampoline for `ef_script_debug_output_cb`; panics are swallowed.
unsafe extern "C" fn script_debug_output_trampoline(
    user: *mut c_void,
    message: *const c_char,
    len: usize,
) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let Some(state) = callback_state(user) else {
            return;
        };
        let Some(output) = state.script_debug_output.as_ref() else {
            return;
        };
        if message.is_null() && len != 0 {
            return;
        }
        let bytes: &[u8] = if len == 0 {
            &[]
        } else {
            std::slice::from_raw_parts(message as *const u8, len)
        };
        output(bytes);
    }));
}

/// Validates the entry script C string and replay film list before crossing
/// the ABI boundary.
pub(crate) fn validate_entry_and_films(
    options: &SessionOptions<'_>,
) -> Result<CString, Error> {
    let entry = CString::new(options.entry.as_str())
        .map_err(|_| Error::invalid_argument("options.entry contains an interior NUL byte"))?;
    if options.replay_films.len() > u32::MAX as usize {
        return Err(Error::invalid_argument(
            "options.replay_films has too many entries",
        ));
    }
    if options.replay_films.iter().any(|&film| film < 0) {
        return Err(Error::invalid_argument(
            "options.replay_films contains a negative film label",
        ));
    }
    Ok(entry)
}
