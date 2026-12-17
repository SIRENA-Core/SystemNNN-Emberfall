//! Shared story driver: session construction, frame stepping, message plane
//! updates, audio pull, presentation and capture. Used by both the headless
//! loop and the winit event loop.

use std::path::{Path, PathBuf};
use std::time::Instant;

use emberfall::{
    AudioSettings, FrameState, Input, MessagePlane, MessagePlaneDesc, Runtime, Session,
    SessionOptions, SurfaceKind, Wait,
};
use emberfall_audio::AudioOutput;
use emberfall_gpu::{HeadlessPresenter, WindowPresenter};
use emberfall_text::{GameTextDecoder, PlaneBuffers, PlaneInput, TextPlaneRenderer};

use crate::png_out::{write_rgb_png, write_rgba_png};
use crate::wav::WavRecorder;

/// Presentation sink shared by the offscreen and window paths.
pub trait FramePresenter {
    fn present_rgb(&mut self, width: u32, height: u32, rgb: &[u8]) -> Result<(), String>;
    fn capture_rgba(&self) -> Result<Vec<u8>, String>;
}

impl FramePresenter for HeadlessPresenter {
    fn present_rgb(&mut self, width: u32, height: u32, rgb: &[u8]) -> Result<(), String> {
        HeadlessPresenter::present_rgb(self, width, height, rgb)
    }

    fn capture_rgba(&self) -> Result<Vec<u8>, String> {
        HeadlessPresenter::capture_rgba(self)
    }
}

impl FramePresenter for WindowPresenter {
    fn present_rgb(&mut self, width: u32, height: u32, rgb: &[u8]) -> Result<(), String> {
        WindowPresenter::present_rgb(self, width, height, rgb)
    }

    fn capture_rgba(&self) -> Result<Vec<u8>, String> {
        WindowPresenter::capture_rgba(self)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimingMode {
    /// Step with `frame_ms` per tick (parity with `nnn-scene-player`), 0 on
    /// the first frame.
    Virtual,
    /// Step with measured wall-clock deltas (capped at one second).
    Wall,
}

#[derive(Debug, Clone, Copy)]
pub enum DialogueHold {
    /// Advance once `n` full frames elapsed since the line was first seen.
    Frames(u32),
    Millis(u64),
}

#[derive(Debug, Clone)]
pub struct StoryOptions {
    pub game: PathBuf,
    pub entry: String,
    pub sample_rate: u32,
    /// Value written to `SessionOptions.audio.enabled`.
    pub audio_enabled: bool,
    /// Open a cpal output device.
    pub open_audio_device: bool,
    /// `(path, start_ms, duration_ms)`.
    pub wav: Option<(PathBuf, u32, u32)>,
    pub capture: Option<PathBuf>,
    pub frame_limit: Option<u64>,
    pub choice: u32,
    pub auto: bool,
    pub hold: DialogueHold,
    pub timing: TimingMode,
}

/// Result of one `tick`.
#[derive(Debug, Clone)]
pub struct Tick {
    pub wait: Wait,
    pub finished: bool,
    pub error: bool,
    pub reason: String,
    pub frames_run: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PlaneKey {
    script: Vec<u8>,
    word: u32,
    sequence: u64,
    selection: i32,
    options: usize,
    window_visible: bool,
}

struct LineLog {
    sequence: u64,
    script: String,
    word: u32,
    speaker: String,
    chars: usize,
    summary: String,
}

/// The running story session plus its text/message-plane and audio state.
pub struct Story {
    session: Session,
    runtime: Runtime,
    options: StoryOptions,
    decoder: GameTextDecoder,
    renderer: TextPlaneRenderer,
    plane: Option<MessagePlane>,
    plane_key: Option<PlaneKey>,
    audio_output: Option<AudioOutput>,
    wav: Option<WavRecorder>,
    audio_scratch: Vec<i16>,
    audio_remainder: u32,
    sample_rate: u32,
    audio_enabled: bool,
    capture: Option<PathBuf>,
    frame_limit: Option<u64>,
    auto: bool,
    auto_choice: u32,
    hold: DialogueHold,
    timing: TimingMode,
    frames: u64,
    frame_ms: u32,
    canvas: (u32, u32),
    last_wait: Wait,
    last_sequence: u64,
    last_remaining_frames: u32,
    last_selection: Option<usize>,
    last_place: Option<u32>,
    last_rgb: Vec<u8>,
    pending_advance: bool,
    pending_choice: Option<u32>,
    line_key: Option<(Vec<u8>, u32, u64)>,
    line_frames: u32,
    line_seen: Option<Instant>,
    pending_line: Option<LineLog>,
    pending_capture_sequence: Option<u64>,
    final_written: bool,
}

impl Story {
    pub fn new(options: &StoryOptions) -> Result<Self, String> {
        let runtime = Runtime::create(&options.game)
            .map_err(|error| format!("runtime create: {error}"))?;
        let session = Self::create_session(&runtime, options)?;
        let decoder = GameTextDecoder::load(&options.game)
            .map_err(|error| format!("text decoder: {error}"))?;
        let renderer = TextPlaneRenderer::new();
        for warning in renderer.warnings() {
            println!("[desktop] text warning: {warning}");
        }
        println!(
            "[desktop] font family={:?} sample_rate={} audio_enabled={}",
            renderer.font_family(),
            options.sample_rate,
            options.audio_enabled
        );

        let audio_output = if options.open_audio_device {
            match AudioOutput::start(options.sample_rate) {
                Ok(output) => {
                    if !output.requested_rate_supported() {
                        println!(
                            "[desktop] audio warning: device runs at {} Hz, session is {} Hz",
                            output.sample_rate(),
                            options.sample_rate
                        );
                    }
                    println!(
                        "[desktop] audio device rate={} channels={} format={:?}",
                        output.sample_rate(),
                        output.channels(),
                        output.sample_format()
                    );
                    Some(output)
                }
                Err(error) => {
                    println!("[desktop] audio disabled (no output): {error}");
                    None
                }
            }
        } else {
            None
        };

        let wav = options
            .wav
            .as_ref()
            .map(|(path, start, duration)| {
                WavRecorder::new(path.clone(), options.sample_rate, *start, *duration)
            });

        if let Some(dir) = &options.capture {
            std::fs::create_dir_all(dir)
                .map_err(|error| format!("create capture dir {}: {error}", dir.display()))?;
        }

        let mut story = Self {
            session,
            runtime,
            options: options.clone(),
            decoder,
            renderer,
            plane: None,
            plane_key: None,
            audio_output,
            wav,
            audio_scratch: Vec::new(),
            audio_remainder: 0,
            sample_rate: options.sample_rate,
            audio_enabled: options.audio_enabled,
            capture: options.capture.clone(),
            frame_limit: options.frame_limit,
            auto: options.auto,
            auto_choice: options.choice,
            hold: options.hold,
            timing: options.timing,
            frames: 0,
            frame_ms: 20,
            canvas: (1280, 720),
            last_wait: Wait::Running,
            last_sequence: 0,
            last_remaining_frames: 0,
            last_selection: None,
            last_place: None,
            last_rgb: Vec::new(),
            pending_advance: false,
            pending_choice: None,
            line_key: None,
            line_frames: 0,
            line_seen: None,
            pending_line: None,
            pending_capture_sequence: None,
            final_written: false,
        };
        // Prefer the engine's configured canvas over the fallback.
        story.sync_canvas();
        println!(
            "[desktop] session ready canvas={}x{} entry={}",
            story.canvas.0, story.canvas.1, options.entry
        );
        Ok(story)
    }

    /// Builds a session on `runtime` with the story's entry/audio options.
    fn create_session(runtime: &Runtime, options: &StoryOptions) -> Result<Session, String> {
        let mut session_options = SessionOptions::default();
        session_options.entry = options.entry.clone();
        session_options.standalone_script = false;
        let mut audio = AudioSettings::default();
        audio.sample_rate = options.sample_rate;
        audio.enabled = options.audio_enabled;
        session_options.audio = audio;
        session_options.queue_audio_events = false;
        let with_runtime = session_options.with_runtime(runtime);
        Session::create(&options.game, &with_runtime)
            .map_err(|error| format!("session create: {error}"))
    }

    /// Creates a fresh session sharing the live runtime context.
    fn create_shared_session(&self) -> Result<Session, String> {
        Self::create_session(&self.runtime, &self.options)
    }

    /// Clears desktop transfer state after the session is replaced. `last_rgb`
    /// is intentionally kept so `final.png` still holds the last story frame.
    fn reset_desktop_state(&mut self) {
        self.plane = None;
        self.plane_key = None;
        self.line_key = None;
        self.line_frames = 0;
        self.line_seen = None;
        self.pending_line = None;
        self.pending_capture_sequence = None;
        self.last_wait = Wait::Running;
        self.last_sequence = 0;
        self.last_remaining_frames = 0;
        self.last_selection = None;
        self.last_place = None;
        self.pending_advance = false;
        self.pending_choice = None;
        self.frames = 0;
        self.frame_ms = 20;
    }

    fn sync_canvas(&mut self) {
        if let Ok(view) = self.session.borrow_surface(SurfaceKind::Main) {
            if view.width > 0 && view.height > 0 {
                self.canvas = (view.width, view.height);
            }
        }
    }

    pub fn canvas_size(&self) -> (u32, u32) {
        self.canvas
    }

    pub fn frame_ms(&self) -> u32 {
        self.frame_ms
    }

    /// Serializes the last presented frame as a PC save (desktop slot data).
    pub fn export_desktop_save(&mut self) -> Result<Vec<u8>, String> {
        self.session
            .export_presented_pc_save()
            .map_err(|error| format!("export pc save: {error}"))
    }

    /// Restores a PC save into a fresh session on the shared runtime and resets
    /// desktop planes. On failure the current session is left untouched.
    pub fn load_pc_save_bytes(&mut self, bytes: &[u8]) -> Result<(), String> {
        let mut candidate = self.create_shared_session()?;
        candidate
            .load_pc_save_candidate(bytes, Some(&self.session))
            .map_err(|error| format!("restore pc save: {error}"))?;
        self.session = candidate;
        self.session.clear_message_plane();
        self.reset_desktop_state();
        self.sync_canvas();
        Ok(())
    }

    /// Starts a new game: replaces the session with a fresh one sharing the
    /// live runtime context (title-screen volume changes are preserved).
    pub fn reset_new(&mut self) -> Result<(), String> {
        let session = self.create_shared_session()?;
        self.session = session;
        self.reset_desktop_state();
        self.sync_canvas();
        Ok(())
    }

    pub fn list_saves(&self) -> Vec<crate::saves::SaveEntry> {
        crate::saves::list_saves(&self.options.game, &self.decoder)
    }

    pub fn latest_save(&self) -> Option<PathBuf> {
        crate::saves::latest_save(&self.options.game)
    }

    pub fn save_desktop_slot(&mut self) -> Result<PathBuf, String> {
        let bytes = self.export_desktop_save()?;
        let path = crate::saves::desktop_slot_path(&self.options.game);
        crate::saves::write_atomic(&path, &bytes)
            .map_err(|error| format!("write {}: {error}", path.display()))?;
        Ok(path)
    }

    pub fn load_save_path(&mut self, path: &Path) -> Result<(), String> {
        let bytes = std::fs::read(path)
            .map_err(|error| format!("read {}: {error}", path.display()))?;
        self.load_pc_save_bytes(&bytes)
    }

    /// Reads a runtime parameter (volume IDs 100/101/102/108).
    pub fn volume(&self, id: u32) -> i32 {
        self.runtime.get_parameter(id).unwrap_or(0)
    }

    /// Clamps to 0..100, updates the shared runtime and applies it live.
    pub fn set_volume(&mut self, id: u32, value: i32) -> Result<(), String> {
        let clamped = value.clamp(0, 100);
        if !self.runtime.set_parameter(id, clamped) {
            return Err(format!("unsupported runtime parameter {id}"));
        }
        let mut audio = self
            .session
            .audio()
            .map_err(|error| format!("audio handle: {error}"))?;
        audio
            .apply_runtime_parameters()
            .map_err(|error| format!("apply runtime parameters: {error}"))
    }

    /// Copies the currently composed main surface without advancing.
    pub fn copy_current_frame(&mut self) -> Result<(u32, u32, Vec<u8>), String> {
        let surface = self
            .session
            .copy_surface(SurfaceKind::Main)
            .map_err(|error| format!("copy surface: {error}"))?;
        Ok((surface.width, surface.height, surface.rgb))
    }

    pub fn request_advance(&mut self) {
        self.pending_advance = true;
    }

    pub fn request_choice(&mut self, choice: u32) {
        if choice > 0 {
            self.pending_choice = Some(choice);
        }
    }

    /// Advances the session one tick: virtual/wall time, input, audio pull,
    /// message plane refresh, presentation and capture.
    pub fn tick(
        &mut self,
        wall_elapsed_ms: u32,
        presenter: &mut dyn FramePresenter,
    ) -> Result<Tick, String> {
        if let Some(limit) = self.frame_limit {
            if self.frames >= limit {
                return Ok(Tick {
                    wait: self.last_wait,
                    finished: true,
                    error: false,
                    reason: format!("frame limit ({limit}) reached"),
                    frames_run: self.frames,
                });
            }
        }
        let base = match self.timing {
            TimingMode::Virtual => {
                if self.frames == 0 {
                    0
                } else {
                    self.frame_ms
                }
            }
            TimingMode::Wall => {
                if self.frames == 0 {
                    0
                } else {
                    wall_elapsed_ms.min(1000)
                }
            }
        };
        // Virtual timing mirrors `player.cpp`: skip pending Draw/Overlap
        // animations in one step so a headless run reaches story text quickly.
        let mut dt = base;
        if self.timing == TimingMode::Virtual
            && matches!(self.last_wait, Wait::Draw | Wait::Overlap)
            && self.last_remaining_frames > 0
        {
            dt = (self.last_remaining_frames as u64 * self.frame_ms.max(1) as u64)
                .min(u32::MAX as u64) as u32;
        }

        let mut input = Input::moving(150, 75);
        if let Some(choice) = self.pending_choice.take() {
            input.choice = choice;
        }
        if self.pending_advance {
            self.pending_advance = false;
            input.advance = true;
        }
        if self.auto {
            match self.last_wait {
                Wait::Dialogue => {
                    if self.advance_due() {
                        input.advance = true;
                    }
                }
                Wait::Choice => {
                    if input.choice == 0 {
                        if let Some(count) = self.last_selection {
                            input.choice = self.auto_choice.min(count as u32);
                        }
                    }
                }
                Wait::Place => {
                    if input.choice == 0 {
                        if let Some(place) = self.last_place {
                            input.choice = place;
                        }
                    }
                }
                _ => {}
            }
        }

        let animation = self
            .session
            .pace(dt)
            .map_err(|error| format!("pace: {error}"))?;
        // Pull the mixer for the animation budget the engine will actually
        // advance. With `elapsed == animation` (the normal window case, and
        // `player.cpp`) this is the same as pulling `elapsed`; when a virtual
        // step fast-forwards a fade, pacing clamps the animation budget and
        // pulling it keeps the mixer clock aligned with script time.
        self.pull_audio(animation)?;
        self.session
            .step_timing(dt, animation, Some(&input), None)
            .map_err(|error| format!("step: {error}"))?;
        self.frames += 1;
        self.frame_ms = self.session.frame_ms().unwrap_or(20).max(1);

        let state = self
            .session
            .state()
            .map_err(|error| format!("state: {error}"))?;
        self.last_wait = state.wait;
        self.last_sequence = state.dialogue.sequence;
        self.last_remaining_frames = state.remaining_frames;
        self.last_selection = state
            .selection
            .as_ref()
            .map(|selection| selection.options.len())
            .filter(|count| *count > 0);
        self.last_place = if state.wait == Wait::Place {
            self.session
                .places()
                .ok()
                .and_then(|places| {
                    places
                        .iter()
                        .position(|status| *status == 2)
                        .map(|index| index as u32 + 1)
                })
        } else {
            None
        };

        let (width, height) = {
            match self.session.borrow_surface(SurfaceKind::Main) {
                Ok(view) if view.width > 0 && view.height > 0 => (view.width, view.height),
                Ok(_) => self.canvas,
                Err(error) => return Err(format!("surface: {error}")),
            }
        };
        self.canvas = (width, height);

        self.update_plane(&state, width, height)?;

        let surface = self
            .session
            .copy_surface(SurfaceKind::Main)
            .map_err(|error| format!("copy surface: {error}"))?;
        presenter
            .present_rgb(surface.width, surface.height, &surface.rgb)
            .map_err(|error| format!("present: {error}"))?;
        self.session
            .after_present()
            .map_err(|error| format!("after_present: {error}"))?;

        if let Some(line) = self.pending_line.take() {
            println!(
                "[desktop] line {} script={} word={} speaker={:?} chars={} text={:?}",
                line.sequence, line.script, line.word, line.speaker, line.chars, line.summary
            );
        }
        if let Some(sequence) = self.pending_capture_sequence.take() {
            self.capture_line(presenter, &surface, sequence);
        }
        if self.capture.is_some() {
            self.last_rgb = surface.rgb;
        }

        self.update_line_hold(&state);

        let (finished, error, reason) = match state.wait {
            Wait::Ended => (true, false, format!("script ended ({:?})", state.end_reason)),
            Wait::Error => (true, true, format!("session error: {}", state.error)),
            Wait::Movie => (
                true,
                false,
                format!("unsupported wait: Movie (movie={})", state.movie),
            ),
            Wait::Modal => (
                true,
                false,
                "unsupported wait: Modal (menu/chart UI)".to_string(),
            ),
            Wait::NativePanel => (
                true,
                false,
                "unsupported wait: NativePanel".to_string(),
            ),
            _ => (false, false, String::new()),
        };
        Ok(Tick {
            wait: state.wait,
            finished,
            error,
            reason,
            frames_run: self.frames,
        })
    }

    fn update_plane(
        &mut self,
        state: &FrameState,
        width: u32,
        height: u32,
    ) -> Result<(), String> {
        let needs = self
            .session
            .needs_message_plane()
            .map_err(|error| format!("needs_message_plane: {error}"))?;
        if !needs || width == 0 || height == 0 {
            if self.plane.is_some() {
                self.session.clear_message_plane();
                self.plane = None;
                self.plane_key = None;
            }
            return Ok(());
        }
        let key = PlaneKey {
            script: state.script.clone(),
            word: state.word,
            sequence: state.dialogue.sequence,
            selection: state.selection.as_ref().map(|selection| selection.serial).unwrap_or(0),
            options: state
                .selection
                .as_ref()
                .map(|selection| selection.options.len())
                .unwrap_or(0),
            window_visible: state.dialogue.window_visible,
        };
        if self.plane_key.as_ref() == Some(&key) && self.plane.is_some() {
            return Ok(());
        }

        let speaker = decode_or_empty(&self.decoder, &state.dialogue.speaker);
        let body_bytes = if state.dialogue.display_bytes.is_empty() {
            &state.dialogue.raw_bytes
        } else {
            &state.dialogue.display_bytes
        };
        let body = decode_or_empty(&self.decoder, body_bytes);
        let mut options: Vec<String> = Vec::new();
        if let Some(selection) = &state.selection {
            for option in &selection.options {
                options.push(decode_or_empty(&self.decoder, option));
            }
        }
        let selected_option = if options.is_empty() {
            None
        } else {
            Some(
                (self.auto_choice as usize)
                    .saturating_sub(1)
                    .min(options.len() - 1),
            )
        };
        let input = PlaneInput {
            canvas_width: width,
            canvas_height: height,
            speaker: &speaker,
            body: &body,
            options: &options,
            selected_option,
            visible_chars: None,
            show_window: state.dialogue.window_visible,
        };
        let buffers: PlaneBuffers = self.renderer.render(&input);
        let desc = MessagePlaneDesc::new(buffers.width, buffers.height, &buffers.rgba_premultiplied);
        let plane = MessagePlane::new(&desc)
            .map_err(|error| format!("message plane create: {error}"))?;
        self.session
            .set_message_plane(&plane)
            .map_err(|error| format!("set message plane: {error}"))?;
        self.plane = Some(plane);
        self.plane_key = Some(key);

        if state.wait == Wait::Dialogue {
            let summary: String = body
                .chars()
                .take(48)
                .map(|character| if character == '\r' || character == '\n' { ' ' } else { character })
                .collect();
            self.pending_line = Some(LineLog {
                sequence: state.dialogue.sequence,
                script: String::from_utf8_lossy(&state.script).into_owned(),
                word: state.word,
                speaker,
                chars: body.chars().count(),
                summary,
            });
            if self.capture.is_some() {
                self.pending_capture_sequence = Some(state.dialogue.sequence);
            }
        }
        Ok(())
    }

    fn capture_line(
        &self,
        presenter: &dyn FramePresenter,
        surface: &emberfall::Surface,
        sequence: u64,
    ) {
        let Some(dir) = &self.capture else {
            return;
        };
        let path = dir.join(format!("line-{sequence}.png"));
        let result = match presenter.capture_rgba() {
            Ok(rgba) => write_rgba_png(&path, self.canvas.0, self.canvas.1, &rgba),
            Err(error) => {
                println!("[desktop] gpu readback unavailable ({error}); using the composed RGB frame");
                write_rgb_png(&path, surface.width, surface.height, &surface.rgb)
            }
        };
        match result {
            Ok(()) => println!("[desktop] captured {}", path.display()),
            Err(error) => println!("[desktop] capture failed: {error}"),
        }
    }

    fn update_line_hold(&mut self, state: &FrameState) {
        if state.wait != Wait::Dialogue {
            self.line_key = None;
            self.line_frames = 0;
            self.line_seen = None;
            return;
        }
        let key = (
            state.script.clone(),
            state.word,
            state.dialogue.sequence,
        );
        if self.line_key.as_ref() == Some(&key) {
            self.line_frames = self.line_frames.saturating_add(1);
        } else {
            self.line_key = Some(key);
            self.line_frames = 1;
            self.line_seen = Some(Instant::now());
        }
    }

    fn advance_due(&self) -> bool {
        match self.hold {
            DialogueHold::Frames(frames) => self.line_frames >= frames.max(1),
            DialogueHold::Millis(millis) => self
                .line_seen
                .map(|seen| seen.elapsed().as_millis() as u64 >= millis)
                .unwrap_or(false),
        }
    }

    fn pull_audio(&mut self, elapsed_ms: u32) -> Result<(), String> {
        if !self.audio_enabled || (self.audio_output.is_none() && self.wav.is_none()) {
            return Ok(());
        }
        let units = elapsed_ms as u64 * self.sample_rate as u64 + self.audio_remainder as u64;
        let mut frames = units / 1000;
        self.audio_remainder = (units % 1000) as u32;
        while frames > 0 {
            let chunk = frames.min(4096) as usize;
            self.audio_scratch.resize(chunk * 2, 0);
            {
                let mut audio = self
                    .session
                    .audio()
                    .map_err(|error| format!("audio handle: {error}"))?;
                audio
                    .pull(&mut self.audio_scratch, chunk)
                    .map_err(|error| format!("audio pull: {error}"))?;
            }
            if let Some(output) = &self.audio_output {
                output.push(&self.audio_scratch);
            }
            if let Some(wav) = &mut self.wav {
                wav.append(&self.audio_scratch, chunk as u64);
            }
            frames -= chunk as u64;
        }
        Ok(())
    }

    /// Writes `final.png` from the last presented frame (GPU readback first).
    pub fn write_final_capture(&mut self, presenter: &dyn FramePresenter) -> Result<(), String> {
        if self.final_written {
            return Ok(());
        }
        let Some(dir) = &self.capture else {
            return Ok(());
        };
        let path = dir.join("final.png");
        let result = match presenter.capture_rgba() {
            Ok(rgba) => write_rgba_png(&path, self.canvas.0, self.canvas.1, &rgba),
            Err(error) => {
                if self.last_rgb.is_empty() {
                    Err(error)
                } else {
                    write_rgb_png(&path, self.canvas.0, self.canvas.1, &self.last_rgb)
                }
            }
        };
        result?;
        self.final_written = true;
        println!("[desktop] captured {}", path.display());
        Ok(())
    }

    /// Writes `final.png` from the last story frame held in memory. Used when
    /// the window presenter holds a menu overlay so menus never overwrite the
    /// story capture; does nothing before any story frame was rendered.
    pub fn write_final_capture_story(&mut self) -> Result<(), String> {
        if self.final_written {
            return Ok(());
        }
        let Some(dir) = self.capture.clone() else {
            return Ok(());
        };
        if self.last_rgb.is_empty() {
            return Ok(());
        }
        let path = dir.join("final.png");
        write_rgb_png(&path, self.canvas.0, self.canvas.1, &self.last_rgb)?;
        self.final_written = true;
        println!("[desktop] captured {}", path.display());
        Ok(())
    }

    /// Finishes WAV export and prints the session/audio statistics.
    pub fn shutdown(&mut self) {
        if let Some(wav) = self.wav.take() {
            let path = wav.path().to_path_buf();
            match wav.finish() {
                Ok((path, complete)) => {
                    if !complete {
                        println!(
                            "[desktop] wav warning: session ended before the window; padded with silence ({})",
                            path.display()
                        );
                    }
                    println!("[desktop] wav written {}", path.display());
                }
                Err(error) => println!("[desktop] wav failed ({}): {error}", path.display()),
            }
        }
        if let Some(output) = &self.audio_output {
            let stats = output.stats();
            println!(
                "[desktop] audio pushed_frames={} played_frames={} underflow_frames={}",
                stats.pushed_frames, stats.popped_frames, stats.underflow_frames
            );
        }
        if let Ok(stats) = self.session.stats() {
            println!(
                "[desktop] session lines={} draws={} overlaps={} choices={} audio_events={} decodes={} warnings={}",
                self.last_sequence,
                stats.draws,
                stats.overlaps,
                stats.choices,
                stats.audio_events,
                stats.decodes,
                self.session.warnings().map(|list| list.len()).unwrap_or(0)
            );
        }
    }
}

fn decode_or_empty(decoder: &GameTextDecoder, bytes: &[u8]) -> String {
    match decoder.decode(bytes) {
        Ok(text) => text,
        Err(error) => {
            println!(
                "[desktop] text decode warning ({} bytes): {error}",
                bytes.len()
            );
            String::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEFAULT_GAME: &str =
        "/Volumes/HUAWEI-M2LITE/game/魔法少女消耗战线 死终Ω神盾/DeadEndAegis [zh]";

    fn test_game_root() -> Option<PathBuf> {
        let root = match std::env::var_os("EMBERFALL_TEST_GAME") {
            Some(value) => PathBuf::from(value),
            None => PathBuf::from(DEFAULT_GAME),
        };
        if root.join("spt").join("sys.spt").is_file() {
            Some(root)
        } else {
            eprintln!(
                "story: game directory {} not found; skipping real-game test",
                root.display()
            );
            None
        }
    }

    struct TestPresenter {
        frames: u32,
    }

    impl FramePresenter for TestPresenter {
        fn present_rgb(&mut self, width: u32, height: u32, rgb: &[u8]) -> Result<(), String> {
            assert_eq!(rgb.len(), width as usize * height as usize * 3);
            self.frames += 1;
            Ok(())
        }

        fn capture_rgba(&self) -> Result<Vec<u8>, String> {
            Err("no gpu readback in tests".to_string())
        }
    }

    fn story_options(game: PathBuf) -> StoryOptions {
        StoryOptions {
            game,
            entry: "sys.spt".to_string(),
            sample_rate: 44_100,
            audio_enabled: true,
            open_audio_device: false,
            wav: None,
            capture: None,
            frame_limit: None,
            choice: 1,
            auto: false,
            hold: DialogueHold::Frames(1),
            timing: TimingMode::Virtual,
        }
    }

    #[test]
    fn real_game_load_reset_and_runtime_lifecycle() {
        let Some(root) = test_game_root() else {
            return;
        };
        let options = story_options(root);
        let mut story = Story::new(&options).expect("story create");
        let mut presenter = TestPresenter { frames: 0 };
        let mut reached_dialogue = false;
        for _ in 0..120 {
            let tick = story.tick(0, &mut presenter).expect("tick");
            assert!(!tick.error, "story tick error: {}", tick.reason);
            assert!(!tick.finished, "story finished early: {}", tick.reason);
            if tick.wait == Wait::Dialogue {
                reached_dialogue = true;
                break;
            }
        }
        assert!(reached_dialogue, "story did not reach a dialogue");
        assert!(presenter.frames > 0);

        // (1) Export a desktop save from the first presented frames.
        let save_bytes = story.export_desktop_save().expect("export desktop save");
        assert!(!save_bytes.is_empty());

        // (2) Adjust a runtime volume before loading.
        story.set_volume(100, 55).expect("set volume 55");
        assert_eq!(story.volume(100), 55);

        // (3) Loading a save shares the runtime: volumes survive and later
        // adjustments apply to the live session.
        story
            .load_pc_save_bytes(&save_bytes)
            .expect("load pc save bytes");
        assert_eq!(story.volume(100), 55);
        story
            .set_volume(100, 70)
            .expect("set volume 70 after load");
        assert_eq!(story.volume(100), 70);
        let tick = story.tick(0, &mut presenter).expect("tick after load");
        assert!(!tick.error, "tick after load error: {}", tick.reason);

        // (4) A new game keeps the runtime (title-screen volumes survive).
        story.reset_new().expect("reset new");
        assert_eq!(story.volume(100), 70);
        let tick = story.tick(0, &mut presenter).expect("tick after reset");
        assert!(!tick.error, "tick after reset error: {}", tick.reason);

        // (5) A corrupt save is rejected and leaves the live session intact.
        let bad_path = std::env::temp_dir().join(format!(
            "emberfall-desktop-bad-save-{}.sav",
            std::process::id()
        ));
        std::fs::write(&bad_path, b"not a pc save").expect("write bad save");
        let error = story
            .load_save_path(&bad_path)
            .expect_err("corrupt save must be rejected");
        assert!(!error.is_empty());
        let _ = std::fs::remove_file(&bad_path);
        assert_eq!(story.volume(100), 70);
        let tick = story.tick(0, &mut presenter).expect("tick after failed load");
        assert!(!tick.error, "tick after failed load error: {}", tick.reason);
    }
}
