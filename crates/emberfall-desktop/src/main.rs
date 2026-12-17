//! Phase 6 desktop story player (macOS first): winit window + cpal audio +
//! cosmic-text message plane over the C++ engine session.

mod cli;
mod menu;
mod png_out;
mod saves;
mod story;
mod ui_smoke;
mod wav;
mod window_app;

use std::process::ExitCode;

use emberfall_audio::default_output_sample_rate;
use emberfall_gpu::HeadlessPresenter;

use story::{DialogueHold, Story, StoryOptions, TimingMode};

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().collect();
    let options = match cli::parse(&arguments) {
        Ok(options) => options,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(2);
        }
    };
    match run(&options) {
        Ok(code) => ExitCode::from(code as u8),
        Err(message) => {
            eprintln!("[desktop] fatal: {message}");
            ExitCode::from(1)
        }
    }
}

fn run(options: &cli::Options) -> Result<i32, String> {
    if !options.game.is_dir() {
        return Err(format!(
            "game directory not found: {}",
            options.game.display()
        ));
    }
    if !options.game.join("spt").join("sys.spt").is_file() {
        return Err(format!(
            "{} does not look like a DeadEndAegis root (spt/sys.spt missing)",
            options.game.display()
        ));
    }
    let sample_rate = options
        .sample_rate
        .or_else(default_output_sample_rate)
        .unwrap_or(44_100);
    let audio_enabled = !options.no_audio || options.wav.is_some();
    let wav = options
        .wav
        .as_ref()
        .map(|path| (path.clone(), options.wav_start_ms, options.wav_ms));
    let story_options = StoryOptions {
        game: options.game.clone(),
        entry: options.entry.clone(),
        sample_rate,
        audio_enabled,
        open_audio_device: !options.no_audio,
        wav,
        capture: options.capture.clone(),
        frame_limit: options.frames,
        choice: options.choice,
        auto: options.auto,
        hold: if options.headless {
            DialogueHold::Frames(1)
        } else {
            DialogueHold::Millis(700)
        },
        timing: if options.headless {
            TimingMode::Virtual
        } else {
            TimingMode::Wall
        },
    };
    println!(
        "[desktop] game={} entry={} mode={} auto={} sample_rate={} audio={}",
        options.game.display(),
        options.entry,
        if options.headless { "headless" } else { "window" },
        options.auto,
        sample_rate,
        if options.no_audio { "off" } else { "device" }
    );
    let mut story = Story::new(&story_options)?;
    if let Some(dir) = &options.ui_capture {
        return match ui_smoke::run(&mut story, dir) {
            Ok(()) => Ok(0),
            Err(error) => {
                eprintln!("[desktop] ui capture failed: {error}");
                Ok(1)
            }
        };
    }
    if options.headless {
        run_headless(story)
    } else {
        Ok(window_app::run(story, !options.no_title))
    }
}

fn run_headless(mut story: Story) -> Result<i32, String> {
    let (width, height) = story.canvas_size();
    let mut presenter = HeadlessPresenter::new(width, height)?;
    println!("[desktop] headless presenter {}x{}", width, height);
    let mut exit_code = 0;
    loop {
        match story.tick(0, &mut presenter) {
            Ok(tick) => {
                if tick.finished {
                    println!(
                        "[desktop] stop after {} frames at {:?}: {}",
                        tick.frames_run, tick.wait, tick.reason
                    );
                    if tick.error {
                        exit_code = 1;
                    }
                    if let Err(error) = story.write_final_capture(&presenter) {
                        println!("[desktop] final capture failed: {error}");
                        exit_code = 1;
                    }
                    break;
                }
            }
            Err(error) => {
                eprintln!("[desktop] frame failed: {error}");
                let _ = story.write_final_capture(&presenter);
                exit_code = 1;
                break;
            }
        }
    }
    story.shutdown();
    Ok(exit_code)
}
