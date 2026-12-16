//! Shared story driver: session construction, frame stepping, message plane
//! updates, audio pull, presentation and capture. Used by both the headless
//! loop and the winit event loop.

use std::path::PathBuf;
use std::time::Instant;

use emberfall::{
    AudioSettings, FrameState, Input, MessagePlane, MessagePlaneDesc, Session, SessionOptions,
    SurfaceKind, Wait,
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
        let mut session_options = SessionOptions::default();
        session_options.entry = options.entry.clone();
        session_options.standalone_script = false;
        let mut audio = AudioSettings::default();
        audio.sample_rate = options.sample_rate;
        audio.enabled = options.audio_enabled;
        session_options.audio = audio;
        session_options.queue_audio_events = false;
        let session = Session::create(&options.game, &session_options)
            .map_err(|error| format!("session create: {error}"))?;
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
        if let Ok(view) = story.session.borrow_surface(SurfaceKind::Main) {
            if view.width > 0 && view.height > 0 {
                story.canvas = (view.width, view.height);
            }
        }
        println!(
            "[desktop] session ready canvas={}x{} entry={}",
            story.canvas.0, story.canvas.1, options.entry
        );
        Ok(story)
    }

    pub fn canvas_size(&self) -> (u32, u32) {
        self.canvas
    }

    pub fn frame_ms(&self) -> u32 {
        self.frame_ms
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
