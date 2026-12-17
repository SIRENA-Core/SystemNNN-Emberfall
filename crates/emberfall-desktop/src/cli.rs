//! Command line options (parsed by hand; no clap dependency).

use std::path::PathBuf;

pub const DEFAULT_GAME: &str =
    "/Volumes/HUAWEI-M2LITE/game/魔法少女消耗战线 死终Ω神盾/DeadEndAegis [zh]";

#[derive(Debug, Clone)]
pub struct Options {
    pub game: PathBuf,
    pub entry: String,
    /// Maximum number of session steps; `None` runs until script end/exit.
    pub frames: Option<u64>,
    pub headless: bool,
    pub auto: bool,
    pub capture: Option<PathBuf>,
    pub no_audio: bool,
    pub wav: Option<PathBuf>,
    pub wav_start_ms: u32,
    pub wav_ms: u32,
    pub sample_rate: Option<u32>,
    pub choice: u32,
    /// Window mode starts in the story directly (skips the title menu).
    pub no_title: bool,
    /// Headless capture of the menu overlays into this directory.
    pub ui_capture: Option<PathBuf>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            game: PathBuf::from(DEFAULT_GAME),
            entry: "sys.spt".to_string(),
            frames: None,
            headless: false,
            auto: false,
            capture: None,
            no_audio: false,
            wav: None,
            wav_start_ms: 0,
            wav_ms: 3_000,
            sample_rate: None,
            choice: 1,
            no_title: false,
            ui_capture: None,
        }
    }
}

pub const USAGE: &str = "\
emberfall-desktop --game PATH [--entry sys.spt] [--frames N] [--headless]
                  [--auto] [--capture DIR] [--no-audio] [--no-title] [--ui-capture DIR]
                  [--wav FILE] [--wav-start-ms N] [--wav-ms N]
                  [--sample-rate HZ] [--choice N]

  --game PATH       Game root containing spt/sys.spt (required)
  --entry FILE      Entry script relative to the game root (default sys.spt)
  --frames N        Stop after N session steps (default: until script end)
  --headless        Offscreen wgpu rendering, no window (auto is implied)
  --auto            Advance dialogues automatically (700 ms in window mode,
                    next frame in headless mode); choices use --choice
  --capture DIR     Write line-<n>.png per presented dialogue and final.png
  --no-audio        Do not open the audio device (WAV export still works)
  --wav FILE        Write pulled PCM as 16-bit stereo WAV
  --wav-start-ms N  WAV window start (default 0)
  --wav-ms N        WAV window length (default 3000)
  --sample-rate HZ  Session sample rate (default: device rate, else 44100)
  --choice N        Auto/manual choice index to submit (default 1)
  --no-title        Window mode: skip the title menu and start the story
  --ui-capture DIR  Headless: write title/sysmenu/load/settings/story PNGs and exit";

fn value_for(arguments: &[String], index: &mut usize, key: &str) -> Result<String, String> {
    *index += 1;
    arguments
        .get(*index)
        .cloned()
        .ok_or_else(|| format!("missing value for {key}"))
}

fn number<T: std::str::FromStr>(text: &str, key: &str) -> Result<T, String> {
    text.parse::<T>()
        .map_err(|_| format!("invalid value {text:?} for {key}"))
}

/// Parses `std::env::args()` (the first element is the program name).
pub fn parse(arguments: &[String]) -> Result<Options, String> {
    let mut options = Options::default();
    let mut index = 1usize;
    while index < arguments.len() {
        let key = arguments[index].as_str();
        match key {
            "--game" => options.game = PathBuf::from(value_for(arguments, &mut index, key)?),
            "--entry" => options.entry = value_for(arguments, &mut index, key)?,
            "--frames" => {
                let value: u64 = number(&value_for(arguments, &mut index, key)?, key)?;
                if value == 0 {
                    return Err("--frames must be positive".to_string());
                }
                options.frames = Some(value);
            }
            "--headless" => options.headless = true,
            "--auto" => options.auto = true,
            "--capture" => options.capture = Some(PathBuf::from(value_for(arguments, &mut index, key)?)),
            "--no-audio" => options.no_audio = true,
            "--wav" => options.wav = Some(PathBuf::from(value_for(arguments, &mut index, key)?)),
            "--wav-start-ms" => {
                options.wav_start_ms = number(&value_for(arguments, &mut index, key)?, key)?
            }
            "--wav-ms" => options.wav_ms = number(&value_for(arguments, &mut index, key)?, key)?,
            "--sample-rate" => {
                options.sample_rate = Some(number(&value_for(arguments, &mut index, key)?, key)?)
            }
            "--choice" => {
                let value: u32 = number(&value_for(arguments, &mut index, key)?, key)?;
                if value == 0 {
                    return Err("--choice must be positive".to_string());
                }
                options.choice = value;
            }
            "--help" | "-h" => return Err(USAGE.to_string()),
            "--no-title" => options.no_title = true,
            "--ui-capture" => {
                options.ui_capture = Some(PathBuf::from(value_for(arguments, &mut index, key)?));
            }
            other => return Err(format!("unknown option: {other}\n\n{USAGE}")),
        }
        index += 1;
    }
    if options.entry.trim().is_empty() {
        return Err("--entry must not be empty".to_string());
    }
    if options.wav_ms == 0 && options.wav.is_some() {
        return Err("--wav-ms must be positive".to_string());
    }
    // UI capture renders offscreen, so it always runs headless.
    if options.ui_capture.is_some() {
        options.headless = true;
    }
    // Headless runs cannot wait for user input.
    if options.headless {
        options.auto = true;
    }
    Ok(options)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        std::iter::once("emberfall-desktop".to_string())
            .chain(list.iter().map(|item| (*item).to_string()))
            .collect()
    }

    #[test]
    fn parses_the_documented_flags() {
        let options = parse(&args(&[
            "--game",
            "/tmp/game",
            "--frames",
            "600",
            "--headless",
            "--no-audio",
            "--capture",
            "build/desktop",
            "--sample-rate",
            "44100",
            "--choice",
            "2",
            "--wav",
            "/tmp/out.wav",
            "--wav-ms",
            "3000",
        ]))
        .expect("parse");
        assert_eq!(options.game, PathBuf::from("/tmp/game"));
        assert_eq!(options.frames, Some(600));
        assert!(options.headless && options.auto);
        assert_eq!(options.sample_rate, Some(44_100));
        assert_eq!(options.choice, 2);
        assert_eq!(options.wav, Some(PathBuf::from("/tmp/out.wav")));
        assert_eq!(options.wav_ms, 3_000);
    }

    #[test]
    fn rejects_unknown_and_missing_values() {
        assert!(parse(&args(&["--frames"])).expect_err("missing").contains("missing value"));
        assert!(parse(&args(&["--bogus"]))
            .expect_err("unknown")
            .contains("unknown option"));
        assert!(parse(&args(&["--frames", "0"])).expect_err("zero").contains("positive"));
        assert!(parse(&args(&["--choice", "0"])).expect_err("choice").contains("positive"));
    }

    #[test]
    fn ui_capture_implies_headless_and_auto() {
        let options = parse(&args(&["--ui-capture", "build/ui"])).expect("parse");
        assert_eq!(options.ui_capture, Some(PathBuf::from("build/ui")));
        assert!(options.headless);
        assert!(options.auto);
        assert!(USAGE.contains("[--no-title] [--ui-capture DIR]"));
    }
}
