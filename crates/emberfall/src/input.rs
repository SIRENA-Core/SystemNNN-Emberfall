//! Safe input state mapped onto `ef_input` / `emberfall::scene::InputState`.

use nnn_sys as sys;

/// Per-frame host input. Defaults match `ef_input_init` and the native
/// `InputState` defaults (`expire_choices = true`, everything else zeroed).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Input {
    pub mouse_x: i32,
    pub mouse_y: i32,
    pub advance: bool,
    pub held: bool,
    /// One-based selection index; `0` leaves a pending selection untouched.
    pub choice: u32,
    /// Explicit skip command; `None` leaves the Core's actual mode alone.
    pub skip: Option<bool>,
    pub play_movies: bool,
    pub expire_choices: bool,
    pub legacy_calculations: bool,
    pub recorded_clock: bool,
    /// Explicit `(date = YYYYMMDD, milliseconds since midnight)` clock sample.
    pub clock: Option<(i32, i32)>,
}

impl Default for Input {
    fn default() -> Self {
        let mut raw: sys::ef_input = unsafe { std::mem::zeroed() };
        // SAFETY: ef_input_init fills the struct and has no preconditions.
        unsafe { sys::ef_input_init(&mut raw) };
        Self::from_raw(&raw)
    }
}

impl Input {
    /// Input with the pointer at `(x, y)` and all other fields at defaults.
    pub fn moving(x: i32, y: i32) -> Self {
        Self {
            mouse_x: x,
            mouse_y: y,
            ..Self::default()
        }
    }

    pub fn with_advance(mut self, advance: bool) -> Self {
        self.advance = advance;
        self
    }

    pub fn with_held(mut self, held: bool) -> Self {
        self.held = held;
        self
    }

    pub fn with_choice(mut self, choice: u32) -> Self {
        self.choice = choice;
        self
    }

    pub fn with_skip(mut self, skip: Option<bool>) -> Self {
        self.skip = skip;
        self
    }

    pub fn with_clock(mut self, clock: Option<(i32, i32)>) -> Self {
        self.clock = clock;
        self
    }

    pub(crate) fn from_raw(raw: &sys::ef_input) -> Self {
        Self {
            mouse_x: raw.mouse_x,
            mouse_y: raw.mouse_y,
            advance: raw.advance != 0,
            held: raw.held != 0,
            choice: raw.choice,
            skip: (raw.has_skip != 0).then_some(raw.skip != 0),
            play_movies: raw.play_movies != 0,
            expire_choices: raw.expire_choices != 0,
            legacy_calculations: raw.legacy_calculations != 0,
            recorded_clock: raw.recorded_clock != 0,
            clock: (raw.has_clock_sample != 0)
                .then_some((raw.clock_date, raw.clock_milliseconds)),
        }
    }

    pub(crate) fn to_raw(&self) -> sys::ef_input {
        sys::ef_input {
            struct_size: std::mem::size_of::<sys::ef_input>() as u32,
            mouse_x: self.mouse_x,
            mouse_y: self.mouse_y,
            advance: self.advance as i32,
            held: self.held as i32,
            choice: self.choice,
            has_skip: self.skip.is_some() as i32,
            skip: self.skip.unwrap_or(false) as i32,
            play_movies: self.play_movies as i32,
            expire_choices: self.expire_choices as i32,
            legacy_calculations: self.legacy_calculations as i32,
            recorded_clock: self.recorded_clock as i32,
            has_clock_sample: self.clock.is_some() as i32,
            clock_date: self.clock.map(|(date, _)| date).unwrap_or(0),
            clock_milliseconds: self.clock.map(|(_, ms)| ms).unwrap_or(0),
        }
    }
}
