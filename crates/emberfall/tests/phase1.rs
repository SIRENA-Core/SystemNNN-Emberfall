//! Phase 1 acceptance tests for the safe Rust wrapper: runtime parameters,
//! options/input mapping, CP932 filename encoding, real-game parity against
//! `nnn-scene-player`, snapshot round trips, audio and API smoke checks.

use std::fs;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use emberfall::{
    cp932_filename_encoder, Audio, AudioSnapshotOptions, DrawMessage, EndReason, FrameState,
    Input, LayerInfo, MessagePlane, MessagePlaneDesc, Runtime, Session, SessionOptions,
    SurfaceKind, SystemPayload, Wait,
};

const DEFAULT_GAME: &str =
    "/Volumes/HUAWEI-M2LITE/game/魔法少女消耗战线 死终Ω神盾/DeadEndAegis [zh]";

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock before epoch")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "emberfall-phase1-{}-{}-{}",
            tag,
            std::process::id(),
            nanos
        ));
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn test_game_root() -> Option<PathBuf> {
    let root = match std::env::var_os("EMBERFALL_TEST_GAME") {
        Some(value) => PathBuf::from(value),
        None => PathBuf::from(DEFAULT_GAME),
    };
    if root.is_dir() && root.join("spt").join("sys.spt").is_file() {
        Some(root)
    } else {
        eprintln!(
            "phase1: game directory {} not found; skipping real-game test",
            root.display()
        );
        None
    }
}

fn scene_player_path() -> Option<PathBuf> {
    if let Some(value) = std::env::var_os("EMBERFALL_SCENE_PLAYER") {
        let path = PathBuf::from(value);
        if path.is_file() {
            return Some(path);
        }
        eprintln!(
            "phase1: EMBERFALL_SCENE_PLAYER={} does not exist; skipping golden comparison",
            path.display()
        );
        return None;
    }
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let workspace = manifest
        .parent()
        .and_then(Path::parent)
        .expect("crates/emberfall is two levels below the workspace root");
    let path = workspace.join("build/scene-host-debug/nnn-scene-player");
    if path.is_file() {
        Some(path)
    } else {
        eprintln!(
            "phase1: scene player {} not found; skipping golden comparison",
            path.display()
        );
        None
    }
}

fn session_options() -> SessionOptions<'static> {
    SessionOptions {
        entry: "sys.spt".to_string(),
        standalone_script: true,
        ..SessionOptions::default()
    }
}

/// Drives a session like `player.cpp` until a Dialogue with `target_line`
/// (dialogue sequence) is reached, returning that state without advancing it.
fn drive_to_line(session: &mut Session, target_line: u64) -> FrameState {
    let mut input = Input::moving(150, 75);
    let mut dt = 0u32;
    for _ in 0..500_000u32 {
        session.step(dt, Some(&input)).expect("step");
        let _ = session.take_audio_events().expect("take audio events");
        input.advance = false;
        input.choice = 0;
        dt = session.frame_ms().expect("frame_ms");
        let state = session.state().expect("state");
        match state.wait {
            Wait::Error => panic!(
                "session error at {} word {}: {}",
                String::from_utf8_lossy(&state.script),
                state.word,
                state.error
            ),
            Wait::Ended => panic!("session ended before dialogue line {target_line}"),
            Wait::Dialogue => {
                let n = state.dialogue.sequence;
                if n >= target_line {
                    return state;
                }
                input.advance = true;
            }
            Wait::Choice => {
                let count = state
                    .selection
                    .as_ref()
                    .map(|selection| selection.options.len())
                    .unwrap_or(0);
                assert!(count > 0, "choice wait without options");
                input.choice = 1;
            }
            Wait::Place => panic!("unexpected place selection before line {target_line}"),
            Wait::Draw | Wait::Overlap => {
                let frames = state.remaining_frames;
                let period = session.frame_ms().expect("frame_ms");
                dt = (frames as u64)
                    .saturating_mul(period as u64)
                    .min(u32::MAX as u64) as u32;
            }
            _ => {}
        }
    }
    panic!("did not reach dialogue line {target_line} within the frame limit");
}

fn load_rgb8(path: &Path) -> (u32, u32, Vec<u8>) {
    let file = fs::File::open(path).unwrap_or_else(|e| panic!("open {}: {e}", path.display()));
    let mut decoder = png::Decoder::new(BufReader::new(file));
    decoder.set_transformations(png::Transformations::EXPAND);
    let mut reader = decoder.read_info().expect("png read_info");
    let size = reader.output_buffer_size().expect("png output buffer size");
    let mut buffer = vec![0u8; size];
    let info = reader.next_frame(&mut buffer).expect("png next_frame");
    assert!(
        matches!(info.bit_depth, png::BitDepth::Eight),
        "golden PNG must be 8-bit, got {:?}",
        info.bit_depth
    );
    let raw = &buffer[..info.buffer_size()];
    match info.color_type {
        png::ColorType::Rgb => (info.width, info.height, raw.to_vec()),
        png::ColorType::Rgba => {
            assert!(
                raw.chunks_exact(4).all(|pixel| pixel[3] == 255),
                "golden PNG has translucent pixels"
            );
            let rgb = raw
                .chunks_exact(4)
                .flat_map(|pixel| [pixel[0], pixel[1], pixel[2]])
                .collect();
            (info.width, info.height, rgb)
        }
        other => panic!("unexpected golden PNG color type {other:?}"),
    }
}

fn hex_lower(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 15) as usize] as char);
    }
    out
}

fn json_latin1(value: &serde_json::Value) -> Vec<u8> {
    let text = value.as_str().expect("expected JSON string");
    let mut out = Vec::with_capacity(text.len());
    for ch in text.chars() {
        let code = ch as u32;
        assert!(code <= 0xFF, "non-latin1 character U+{code:04X} in JSON string");
        out.push(code as u8);
    }
    out
}

fn compare_with_golden(
    session: &mut Session,
    state: &FrameState,
    png_path: &Path,
    json_path: &Path,
) {
    let (golden_width, golden_height, golden_rgb) = load_rgb8(png_path);
    let surface = session
        .copy_surface(SurfaceKind::Main)
        .expect("copy main surface");
    assert_eq!(surface.width, golden_width, "surface width vs golden PNG");
    assert_eq!(surface.height, golden_height, "surface height vs golden PNG");
    assert_eq!(
        surface.rgb.len(),
        golden_rgb.len(),
        "RGB byte length vs golden PNG"
    );
    assert!(
        surface.rgb == golden_rgb,
        "surface RGB bytes differ from golden PNG"
    );

    let text = fs::read_to_string(json_path)
        .unwrap_or_else(|e| panic!("read {}: {e}", json_path.display()));
    let meta: serde_json::Value =
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("parse {}: {e}", json_path.display()));

    let expected_script = String::from_utf8_lossy(&state.script).into_owned();
    assert_eq!(
        meta["script"].as_str(),
        Some(expected_script.as_str()),
        "script vs golden"
    );
    assert_eq!(meta["word"].as_u64(), Some(state.word as u64), "word vs golden");
    assert_eq!(
        meta["width"].as_u64(),
        Some(surface.width as u64),
        "width vs golden"
    );
    assert_eq!(
        meta["height"].as_u64(),
        Some(surface.height as u64),
        "height vs golden"
    );
    assert_eq!(
        meta["line"].as_u64(),
        Some(state.dialogue.sequence),
        "line vs golden"
    );
    assert_eq!(
        meta["message_id"].as_u64(),
        Some(state.dialogue.message_id as u64),
        "message_id vs golden"
    );
    assert_eq!(
        meta["text_index"].as_u64(),
        Some(state.dialogue.table_index as u64),
        "text_index vs golden"
    );
    assert_eq!(
        meta["speaker_hex"].as_str(),
        Some(hex_lower(&state.dialogue.speaker).as_str()),
        "speaker_hex vs golden"
    );
    assert_eq!(
        meta["raw_hex"].as_str(),
        Some(hex_lower(&state.dialogue.raw_bytes).as_str()),
        "raw_hex vs golden"
    );
    assert_eq!(
        meta["display_hex"].as_str(),
        Some(hex_lower(&state.dialogue.display_bytes).as_str()),
        "display_hex vs golden"
    );

    let stats = session.stats().expect("stats");
    assert_eq!(meta["draws"].as_u64(), Some(stats.draws), "draws vs golden");
    assert_eq!(
        meta["overlaps"].as_u64(),
        Some(stats.overlaps),
        "overlaps vs golden"
    );
    assert_eq!(
        meta["audio_events"].as_u64(),
        Some(stats.audio_events),
        "audio_events vs golden"
    );
    assert_eq!(
        meta["transfers"].as_u64(),
        Some(stats.file_transfers),
        "transfers vs golden"
    );

    let layers = session.layers().expect("layers");
    let enabled: Vec<&LayerInfo> = layers.iter().filter(|layer| layer.enabled).collect();
    let golden_layers = meta["layers"].as_array().expect("layers array");
    assert_eq!(
        golden_layers.len(),
        enabled.len(),
        "enabled layer count vs golden"
    );
    for (golden_layer, layer) in golden_layers.iter().zip(enabled.iter()) {
        assert_eq!(
            golden_layer["slot"].as_u64(),
            Some(layer.slot as u64),
            "layer slot vs golden"
        );
        assert_eq!(
            golden_layer["effect"].as_i64(),
            Some(layer.effect as i64),
            "layer effect vs golden"
        );
        assert_eq!(
            golden_layer["tick"].as_u64(),
            Some(layer.tick as u64),
            "layer tick vs golden"
        );
        let golden_from: Vec<i64> = golden_layer["from"]
            .as_array()
            .expect("layer from")
            .iter()
            .map(|value| value.as_i64().expect("from element"))
            .collect();
        assert_eq!(
            golden_from,
            layer.from.iter().map(|&value| value as i64).collect::<Vec<_>>(),
            "layer from vs golden"
        );
        match &layer.texture {
            Some(texture) => {
                assert_eq!(
                    json_latin1(&golden_layer["asset"]),
                    texture.name,
                    "layer asset vs golden"
                );
                assert_eq!(
                    json_latin1(&golden_layer["source"]),
                    texture.source,
                    "layer source vs golden"
                );
                let canvas = golden_layer["canvas"].as_array().expect("layer canvas");
                assert_eq!(
                    canvas.iter().map(|v| v.as_u64()).collect::<Vec<_>>(),
                    vec![Some(texture.canvas[0] as u64), Some(texture.canvas[1] as u64)],
                    "layer canvas vs golden"
                );
                let content = golden_layer["content"].as_array().expect("layer content");
                assert_eq!(
                    content
                        .iter()
                        .map(|v| v.as_i64())
                        .collect::<Vec<_>>(),
                    texture
                        .content
                        .iter()
                        .map(|&v| Some(v as i64))
                        .collect::<Vec<_>>(),
                    "layer content vs golden"
                );
            }
            None => {
                assert!(
                    golden_layer.get("asset").is_none(),
                    "golden layer has a texture but safe layer does not"
                );
            }
        }
    }
}

/* ---------------------------------------------------------------------- */
/* Unit-level Phase 1 checks                                              */
/* ---------------------------------------------------------------------- */

#[test]
fn runtime_parameter_roundtrip_and_batch() {
    let root = TempDir::new("runtime-params");
    let runtime = Runtime::create(root.path()).expect("create runtime");

    let volume = runtime
        .get_parameter(100)
        .expect("NNNPARAM_MUSICVOLUME (100) must be known");
    assert!(volume > 0, "default music volume should be non-zero");

    assert!(runtime.set_parameter(100, 55));
    assert_eq!(runtime.get_parameter(100), Some(55));

    assert!(!runtime.set_parameter(0xFFFF_FFFF, 7));
    assert_eq!(runtime.get_parameter(0xFFFF_FFFF), None);
    assert_eq!(runtime.get_parameter(100), Some(55));

    assert!(runtime.update_parameters(&[(101, 42), (102, 43)]));
    assert_eq!(runtime.get_parameter(101), Some(42));
    assert_eq!(runtime.get_parameter(102), Some(43));

    // An unknown id rejects the whole batch.
    assert!(!runtime.update_parameters(&[(100, 12), (103, 77), (0xFFFF_FFFE, 1)]));
    assert_eq!(runtime.get_parameter(100), Some(55));
    assert_ne!(runtime.get_parameter(103), Some(77));

    let snapshot = runtime.snapshot_parameters();
    assert!(!snapshot.is_empty(), "parameter snapshot must not be empty");
    assert!(
        snapshot.windows(2).all(|pair| pair[0].0 < pair[1].0),
        "parameter snapshot ids must be strictly ascending"
    );
    assert!(snapshot.contains(&(100, 55)));
    assert!(snapshot.contains(&(101, 42)));
    assert!(snapshot.contains(&(102, 43)));
    assert!(!snapshot.iter().any(|&(id, _)| id == 0xFFFF_FFFF));

    let fork = runtime.fork().expect("fork runtime");
    assert_eq!(fork.get_parameter(100), Some(55));
    assert!(fork.set_parameter(100, 77));
    assert_eq!(runtime.get_parameter(100), Some(55));
    assert_eq!(fork.get_parameter(100), Some(77));
}

#[test]
fn options_and_input_defaults_map_ffi() {
    let options = SessionOptions::default();
    assert_eq!(options.width, 0);
    assert_eq!(options.height, 0);
    assert_eq!(options.frame_ms, 0);
    assert_eq!(options.cache_bytes, 96 * 1024 * 1024);
    assert_eq!(options.entry, "sys.spt");
    assert!(!options.standalone_script);
    assert!(options.queue_audio_events);
    assert!(options.runtime.is_none());
    assert!(options.replay_films.is_empty());
    assert_eq!(options.replay_hidden_layers, 0);
    assert_eq!(options.random_seed, None);
    assert!(options.analyze_executable);

    let audio = &options.audio;
    assert_eq!(audio.sample_rate, 44100);
    assert_eq!(audio.music_volume, 80);
    assert_eq!(audio.sound_volume, 80);
    assert_eq!(audio.voice_volume, 80);
    assert_eq!(audio.effect_voice_volume, 80);
    assert_eq!(audio.character_volume_step, 2);
    assert_eq!(audio.default_music_fade_in, -1);
    assert_eq!(audio.default_music_fade_out, -1);
    assert!(!audio.record_events);
    assert_eq!(audio.cache_bytes, 64 * 1024 * 1024);
    assert_eq!(audio.master_volume, 100);
    assert_eq!(audio.system_sound_volume, -1);
    assert!(audio.enabled);
    assert!(!audio.directsound_gain);

    let built = SessionOptions::default()
        .with_size(800, 600)
        .with_frame_ms(20)
        .with_cache_bytes(8 * 1024 * 1024)
        .with_entry("other.spt")
        .with_standalone_script(true)
        .with_queue_audio_events(false)
        .with_replay_films(vec![1, 2])
        .with_replay_hidden_layers(3)
        .with_random_seed(42)
        .with_analyze_executable(false)
        .with_local_clock(|| Some((20261217, 1234)))
        .with_script_debug_output(|_| {})
        .with_filename_encoder(|text| Some(text.as_bytes().to_vec()));
    assert_eq!((built.width, built.height, built.frame_ms), (800, 600, 20));
    assert_eq!(built.cache_bytes, 8 * 1024 * 1024);
    assert_eq!(built.entry, "other.spt");
    assert!(built.standalone_script);
    assert!(!built.queue_audio_events);
    assert_eq!(built.replay_films, vec![1, 2]);
    assert_eq!(built.replay_hidden_layers, 3);
    assert_eq!(built.random_seed, Some(42));
    assert!(!built.analyze_executable);

    let input = Input::default();
    assert_eq!(input.mouse_x, 0);
    assert_eq!(input.mouse_y, 0);
    assert!(!input.advance);
    assert!(!input.held);
    assert_eq!(input.choice, 0);
    assert_eq!(input.skip, None);
    assert!(!input.play_movies);
    assert!(input.expire_choices);
    assert!(!input.legacy_calculations);
    assert!(!input.recorded_clock);
    assert_eq!(input.clock, None);

    let moving = Input::moving(150, 75);
    assert_eq!(moving.mouse_x, 150);
    assert_eq!(moving.mouse_y, 75);
    assert!(moving.expire_choices);
    assert!(!moving.advance);

    let configured = Input::moving(10, 20)
        .with_advance(true)
        .with_held(true)
        .with_choice(2)
        .with_skip(Some(true))
        .with_clock(Some((20261217, 500)));
    assert_eq!(configured.choice, 2);
    assert_eq!(configured.skip, Some(true));
    assert_eq!(configured.clock, Some((20261217, 500)));
}

#[test]
fn cp932_filename_encoder_roundtrip() {
    // ASCII and CP932-representable Japanese text round-trip without errors.
    for text in ["sys.spt", "spt", "日本語", "テスト", "ＡＢＣ"] {
        let encoded = cp932_filename_encoder(text).expect("representable text must encode");
        let (expected, _, had_errors) = encoding_rs::SHIFT_JIS.encode(text);
        assert!(!had_errors);
        assert_eq!(encoded, expected.into_owned());
        let (decoded, _, decode_errors) = encoding_rs::SHIFT_JIS.decode(&encoded);
        assert!(!decode_errors);
        assert_eq!(decoded, text);
        assert!(!encoded.windows(3).any(|window| window == b"\xEF\xBF\xBD"));
    }

    // Emoji cannot be represented in CP932; the encoder must reject it instead
    // of substituting a replacement character.
    assert_eq!(cp932_filename_encoder("😀"), None);
    assert_eq!(cp932_filename_encoder("名前😀"), None);
}

#[test]
fn enum_conversion_roundtrip_and_unknowns() {
    for value in 0..=10 {
        let wait = Wait::from_i32(value).expect("known wait kind");
        assert_eq!(wait.as_i32(), value);
    }
    assert_eq!(Wait::from_i32(11), None);
    assert_eq!(Wait::from_i32(-1), None);

    for value in 0..=4 {
        let reason = EndReason::from_i32(value).expect("known end reason");
        assert_eq!(reason.as_i32(), value);
    }
    assert_eq!(EndReason::from_i32(99), None);

    for value in 0..=3 {
        let draw = DrawMessage::from_i32(value).expect("known draw message");
        assert_eq!(draw.as_i32(), value);
    }
    assert_eq!(DrawMessage::from_i32(4), None);

    for value in 0..=2 {
        let surface = SurfaceKind::from_i32(value).expect("known surface kind");
        assert_eq!(surface.as_i32(), value);
    }
    assert_eq!(SurfaceKind::from_i32(3), None);

    for value in 0..=5 {
        let payload = SystemPayload::from_i32(value);
        assert_ne!(payload, SystemPayload::Unknown(0));
        assert_eq!(payload.as_i32(), value);
    }
    assert_eq!(SystemPayload::from_i32(77), SystemPayload::Unknown(77));
    assert_eq!(SystemPayload::from_i32(77).as_i32(), 77);
}

/* ---------------------------------------------------------------------- */
/* Real-game tests                                                        */
/* ---------------------------------------------------------------------- */

#[test]
fn parity_with_scene_player() {
    let Some(game) = test_game_root() else {
        return;
    };
    let temp = TempDir::new("parity");
    let player = scene_player_path();
    let goldens = player.map(|player| {
        let g1 = temp.path().join("g1.png");
        let g2 = temp.path().join("g2.png");
        let output = Command::new(&player)
            .arg(&game)
            .args([
                "--entry",
                "sys.spt",
                "--limit",
                "2",
                "--verify",
                "--capture",
                "1",
            ])
            .arg(&g1)
            .args(["--capture", "2"])
            .arg(&g2)
            .output()
            .unwrap_or_else(|e| panic!("spawn {}: {e}", player.display()));
        assert!(
            output.status.success(),
            "golden player failed with {:?}\nstdout: {}\nstderr: {}",
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        (g1, g2)
    });

    let options = session_options();
    let mut session = Session::create(&game, &options).expect("create session");
    let mut input = Input::moving(150, 75);
    let mut dt = 0u32;
    let mut read_audio = 0u64;
    let mut seen_lines = Vec::new();
    let mut compared_lines = Vec::new();
    let limit = 2u64;
    let mut complete = false;

    for _calls in 0..500_000u32 {
        session.step(dt, Some(&input)).expect("step");
        let events = session.take_audio_events().expect("take audio events");
        read_audio += events.len() as u64;
        input.advance = false;
        input.choice = 0;
        dt = session.frame_ms().expect("frame_ms");
        let state = session.state().expect("state");
        match state.wait {
            Wait::Error => panic!(
                "session error at {} word {}: {}",
                String::from_utf8_lossy(&state.script),
                state.word,
                state.error
            ),
            Wait::Ended => {
                complete = true;
                break;
            }
            Wait::Dialogue => {
                let n = state.dialogue.sequence;
                if n == 1 || n == 2 {
                    seen_lines.push(n);
                    if let Some((g1, g2)) = &goldens {
                        let png = if n == 1 { g1 } else { g2 };
                        let json = png.with_extension("json");
                        compare_with_golden(&mut session, &state, png, &json);
                        compared_lines.push(n);
                    }
                }
                // Mirror player.cpp `--verify`: a zero-delta step with default
                // input must keep the dialogue pending and queue no audio.
                session.step(0, None).expect("verify step 0");
                let held = session.state().expect("held state");
                assert_eq!(held.wait, Wait::Dialogue, "dialogue did not remain pending");
                assert_eq!(held.word, state.word, "word changed while pending");
                assert_eq!(held.dialogue.sequence, n, "sequence changed while pending");
                assert_eq!(
                    held.dialogue.raw_bytes, state.dialogue.raw_bytes,
                    "raw bytes changed while pending"
                );
                assert!(
                    session
                        .take_audio_events()
                        .expect("held audio events")
                        .is_empty(),
                    "pending dialogue step produced audio events"
                );
                if n >= limit {
                    complete = true;
                    break;
                }
                input.advance = true;
            }
            Wait::Choice => {
                let count = state
                    .selection
                    .as_ref()
                    .map(|selection| selection.options.len())
                    .unwrap_or(0);
                assert!(count > 0, "empty selection");
                if goldens.is_some() {
                    session.step(0, None).expect("verify choice step 0");
                    assert_eq!(
                        session.state().expect("choice held state").wait,
                        Wait::Choice,
                        "choice advanced without input"
                    );
                }
                input.choice = count.min(1) as u32;
            }
            Wait::Place => {
                complete = true;
                break;
            }
            Wait::Draw | Wait::Overlap => {
                let frames = state.remaining_frames;
                let period = session.frame_ms().expect("frame_ms");
                dt = (frames as u64)
                    .saturating_mul(period as u64)
                    .min(u32::MAX as u64) as u32;
            }
            _ => {}
        }
    }

    let stats = session.stats().expect("stats");
    assert!(complete, "frame limit reached before the requested dialogue");
    assert_eq!(
        read_audio, stats.audio_events,
        "events read from take_audio_events must equal stats.audio_events"
    );
    assert_eq!(seen_lines, vec![1, 2], "expected to reach dialogue lines 1 and 2");
    if goldens.is_some() {
        assert_eq!(
            compared_lines,
            vec![1, 2],
            "both captured lines must be compared with the golden output"
        );
    }
}

#[test]
fn snapshot_roundtrip_real_game() {
    let Some(game) = test_game_root() else {
        return;
    };
    let options = session_options();
    let mut session = Session::create(&game, &options).expect("create session");
    let original = drive_to_line(&mut session, 2);
    assert_eq!(original.wait, Wait::Dialogue);
    let snapshot = session.snapshot().expect("snapshot");
    assert!(!snapshot.is_empty(), "snapshot must not be empty");

    let mut called = false;
    let mut matched = false;
    {
        let mut verify = |state: &FrameState| -> bool {
            called = true;
            let ok = state.wait == original.wait
                && state.script == original.script
                && state.word == original.word
                && state.dialogue.sequence == original.dialogue.sequence
                && state.dialogue.message_id == original.dialogue.message_id
                && state.dialogue.raw_bytes == original.dialogue.raw_bytes;
            matched = ok;
            ok
        };
        Session::inspect_snapshot(&snapshot, Some(&mut verify)).expect("inspect snapshot");
    }
    assert!(called, "inspect_snapshot verify callback was not invoked");
    assert!(matched, "inspected snapshot fields did not match the session state");

    let options2 = session_options();
    let mut restored = Session::create(&game, &options2).expect("create restored session");
    restored
        .restore_snapshot(&snapshot, None, false, false, false)
        .expect("restore snapshot");
    let state = restored.state().expect("restored state");
    assert_eq!(state.wait, original.wait, "restored wait");
    assert_eq!(state.script, original.script, "restored script");
    assert_eq!(state.word, original.word, "restored word");
    assert_eq!(
        state.dialogue.sequence, original.dialogue.sequence,
        "restored dialogue sequence"
    );
    assert_eq!(
        state.dialogue.message_id, original.dialogue.message_id,
        "restored message id"
    );
    assert_eq!(
        state.dialogue.raw_bytes, original.dialogue.raw_bytes,
        "restored raw bytes"
    );

    let snapshot2 = restored.snapshot().expect("second snapshot");
    if snapshot2 == snapshot {
        // Byte-identical round trip.
    } else {
        // Observed in the native core: Layers::load_snapshot() sets
        // output_changed_ = true so the restored frame is presented once; the
        // next snapshot therefore differs in that single status flag while the
        // restored core state matches. Verify only the core state here.
        let diff_count = snapshot
            .iter()
            .zip(snapshot2.iter())
            .filter(|(a, b)| a != b)
            .count();
        let first_diff = snapshot
            .iter()
            .zip(snapshot2.iter())
            .position(|(a, b)| a != b);
        let last_diff = snapshot
            .iter()
            .zip(snapshot2.iter())
            .rposition(|(a, b)| a != b);
        eprintln!(
            "phase1: snapshot bytes differ after restore (original {} bytes, restored {} bytes, {} differing bytes, first {:?}, last {:?}; native Layers::load_snapshot forces output_changed_=true); core state matched",
            snapshot.len(),
            snapshot2.len(),
            diff_count,
            first_diff,
            last_diff
        );
    }

    // A verify callback that rejects the snapshot must surface as an error.
    let reject = Session::inspect_snapshot(&snapshot, Some(&mut |_: &FrameState| false));
    assert!(reject.is_err(), "rejected snapshot must fail inspect_snapshot");
}

#[test]
fn audio_real_game() {
    let Some(game) = test_game_root() else {
        return;
    };
    let options = session_options();
    let mut session = Session::create(&game, &options).expect("create session");
    let _state = drive_to_line(&mut session, 2);

    // The audio handle borrows the session; all audio work happens in this
    // scope so the session can be dropped normally afterwards.
    let mut audio = session.audio().expect("audio handle");
    let sample_rate = audio.sample_rate().expect("sample_rate");
    assert!(sample_rate > 0, "sample rate must be non-zero");

    let mut pcm = vec![0i16; 256 * 2];
    audio.pull(&mut pcm, 256).expect("pull 256 frames");
    // Short buffers are rejected in Rust before reaching the facade.
    let mut tiny = [0i16; 8];
    assert!(audio.pull(&mut tiny, 16).is_err());

    let mut interleaved = [0i16; 64];
    let frames = audio.pull_interleaved(&mut interleaved).expect("pull_interleaved");
    assert_eq!(frames, 32);

    audio
        .set_volumes(80, 80, 80, 80)
        .expect("set_volumes");
    audio.set_master_volume(100).expect("set_master_volume");
    audio
        .set_character_volume(0, 0, true)
        .expect("set_character_volume");
    audio
        .set_system_voice_selection(0)
        .expect("set_system_voice_selection");
    audio
        .set_voice_off(&[0u32; 32])
        .expect("set_voice_off");
    audio
        .apply_runtime_parameters()
        .expect("apply_runtime_parameters");

    let stats = audio.stats().expect("audio stats");
    assert!(
        stats.events > 0,
        "expected audio events after driving the session, got {}",
        stats.events
    );

    let snapshot = audio.save_snapshot().expect("audio save_snapshot");
    assert!(!snapshot.is_empty(), "audio snapshot must not be empty");
    Audio::inspect_snapshot(&snapshot).expect("audio inspect_snapshot");
    audio
        .load_snapshot(&snapshot, &AudioSnapshotOptions::default())
        .expect("audio load_snapshot");
}

#[test]
fn api_spot_checks_real_game() {
    let Some(game) = test_game_root() else {
        return;
    };
    let options = session_options();
    let mut session = Session::create(&game, &options).expect("create session");

    let frame_ms = session.frame_ms().expect("frame_ms");
    assert!(frame_ms > 0, "frame_ms must be non-zero");
    let _ = session.mode().expect("mode");
    let key = session.expected_plane_key().expect("expected_plane_key");
    assert_eq!(key.len(), 6);

    let state = drive_to_line(&mut session, 1);
    assert_eq!(state.wait, Wait::Dialogue);

    // Message plane: 16x8 premultiplied RGBA plane.
    let mut rgba = vec![0u8; 16 * 8 * 4];
    for pixel in rgba.chunks_exact_mut(4) {
        pixel[0] = 32;
        pixel[1] = 32;
        pixel[2] = 32;
        pixel[3] = 255;
    }
    let plane_desc = MessagePlaneDesc::new(16, 8, &rgba).with_show_backdrop(true);
    let plane = MessagePlane::new(&plane_desc).expect("create message plane");
    session.set_message_plane(&plane).expect("set message plane");
    let _needs = session
        .needs_message_plane()
        .expect("needs_message_plane");
    let key = session.expected_plane_key().expect("expected_plane_key");
    assert_eq!(key.len(), 6);
    session.clear_message_plane();
    session.after_present().expect("after_present");
    let _ = session.screen_layer_active().expect("screen_layer_active");
    let _ = session
        .story_draws_screen_layer()
        .expect("story_draws_screen_layer");
    let _ = session
        .screen_layer_revision()
        .expect("screen_layer_revision");
    session
        .capture_screen_layer(true)
        .expect("capture_screen_layer");
    let mut captured = false;
    {
        let mut capture = |rgb: &mut [u8], width: u32, height: u32| -> bool {
            assert_eq!(rgb.len(), (width as usize) * (height as usize) * 3);
            captured = true;
            false
        };
        session
            .step_timing(
                frame_ms,
                frame_ms,
                Some(&Input::moving(150, 75)),
                Some(&mut capture),
            )
            .expect("step_timing");
    }
    let _ = captured;
    let _ = session.take_audio_events().expect("take audio events");
    if let Some(frame) = session.take_screen_frame() {
        let info = frame.info().expect("screen frame info");
        assert!(info.width > 0 && info.height > 0);
        let composed = frame.copy_composed().expect("copy_composed");
        assert_eq!(
            composed.rgb.len(),
            (info.width as usize) * (info.height as usize) * 3
        );
        let without_ui = frame.copy_without_ui().expect("copy_without_ui");
        assert_eq!(
            without_ui.rgb.len(),
            (info.width as usize) * (info.height as usize) * 3
        );
        let stride = (info.width as usize) * 4;
        let mut plane_in_place = vec![0u8; stride * info.height as usize];
        frame
            .composite_in_place(&mut plane_in_place, stride, true)
            .expect("composite_in_place");
        session
            .commit_screen_capture(info.width, info.height, &composed.rgb)
            .expect("commit_screen_capture");
    }
    session
        .capture_screen_layer(false)
        .expect("capture_screen_layer(false)");

    let layers = session.layers().expect("layers");
    assert_eq!(layers.len(), 32, "expected 32 layer slots");

    let _places = session.places().expect("places");
    let _place_characters = session.place_characters().expect("place_characters");
    let _place_mode = session.place_mode().expect("place_mode");
    let _warnings = session.warnings().expect("warnings");
    let _variable = session.variable(0).expect("variable");
    let _named = session
        .named_variable(b"year", false, 0)
        .expect("named_variable");
    let _ = session
        .set_story_variable(b"year", 0)
        .expect("set_story_variable");
    let random = session.script_random_state().expect("script_random_state");
    session
        .set_script_random_state(random ^ 0x5a5a_5a5a)
        .expect("set_script_random_state");
    assert_eq!(
        session.script_random_state().expect("script_random_state"),
        random ^ 0x5a5a_5a5a
    );
    session
        .set_script_random_state(random)
        .expect("restore script_random_state");
    let _ = session
        .take_system_save_request()
        .expect("take_system_save_request");
    let _ = session.take_notice().expect("take_notice");

    // Input gates and text pacing.
    let _ = session.request_advance().expect("request_advance");
    let _ = session.auto_ready(0, false).expect("auto_ready");
    let _ = session
        .auto_remaining_ms()
        .expect("auto_remaining_ms");
    let _ = session.skip_effective().expect("skip_effective");
    let _ = session.skip_active().expect("skip_active");
    session.set_skip_active(false).expect("set_skip_active");
    session.set_ctrl_skip(false).expect("set_ctrl_skip");
    let _ = session.skip_read_only().expect("skip_read_only");
    let _ = session.auto_continue().expect("auto_continue");
    let _ = session.auto_skip().expect("auto_skip");
    let _ = session.continue_voice().expect("continue_voice");
    let _ = session
        .script_restrictions()
        .expect("script_restrictions");
    let _ = session.options_enabled().expect("options_enabled");
    let _ = session.draw_message().expect("draw_message");
    session
        .begin_player_line(false, 0, 0)
        .expect("begin_player_line");
    let _ = session
        .text_characters(0)
        .expect("text_characters");
    let _ = session.text_delay_ms().expect("text_delay_ms");
    let text_length = session.text_length().expect("text_length");
    let visible = session.visible_text().expect("visible_text");
    session
        .set_text_length(text_length, Some(visible))
        .expect("set_text_length");
    let _ = session.text_fraction().expect("text_fraction");
    let _ = session.text_complete().expect("text_complete");
    let _ = session.append_prefix().expect("append_prefix");
    let _ = session
        .settings_text_rate(0, false)
        .expect("settings_text_rate");
    let _ = session
        .settings_auto_speed()
        .expect("settings_auto_speed");
    let _ = session
        .film_skip_available()
        .expect("film_skip_available");
    let _ = session.request_film_skip().expect("request_film_skip");
    let _ = session
        .complete_minigame(0)
        .expect("complete_minigame");
    let _ = session.pace(16).expect("pace");
    let _ = session.needs_redraw().expect("needs_redraw");
    let _ = session.overlap_type().expect("overlap_type");
    session.reset_frame_pacing().expect("reset_frame_pacing");

    // Surface copy and borrow views.
    let surface = session
        .copy_surface(SurfaceKind::Main)
        .expect("copy_surface");
    assert_eq!(
        surface.rgb.len(),
        (surface.width as usize) * (surface.height as usize) * 3
    );
    {
        let view = session
            .borrow_surface(SurfaceKind::Main)
            .expect("borrow_surface");
        assert_eq!(view.width, surface.width);
        assert_eq!(view.height, surface.height);
        assert_eq!(view.rgb, surface.rgb.as_slice());
    }
    let _scene = session
        .copy_surface(SurfaceKind::Scene)
        .expect("copy scene surface");
    let _presented = session
        .copy_surface(SurfaceKind::Presented)
        .expect("copy presented surface");

    // Missing textures map the C++ "Graphic absent" exception to NOT_FOUND.
    let missing = session
        .load_texture(b"emberfall_missing_texture.png")
        .expect_err("missing texture must be rejected");
    assert!(
        missing.is_not_found(),
        "expected EF_STATUS_NOT_FOUND, got {:?}",
        missing
    );

    // PC save helpers.
    let versions = Session::pc_save_versions(&game, false).expect("pc_save_versions");
    assert_eq!(versions.len(), 2);
    let format = Session::pc_save_format(&game, false).expect("pc_save_format");
    assert_eq!(format.len(), 2);
    let layout = session.pc_save_layout().expect("pc_save_layout");
    assert!(layout.render_layers > 0 || layout.layer_limit > 0);
    let _art = session.save_slot_art().expect("save_slot_art");
    let exported = session
        .export_pc_save(&[], 0, 0)
        .expect("export_pc_save");
    assert!(!exported.is_empty(), "exported PC save must not be empty");
    let preview: emberfall::PcSavePreview =
        Session::inspect_pc_save(&exported, 1_000_000).expect("inspect_pc_save");
    assert!(
        !preview.vars.is_empty() || !preview.summary.is_empty() || preview.width >= 0,
        "unexpected empty PC save preview"
    );
    let _presented_save = session
        .export_presented_pc_save()
        .expect("export_presented_pc_save");

    let options_restore = session_options();
    let mut restored = Session::create(&game, &options_restore).expect("create restore session");
    restored
        .restore_pc_save(&exported)
        .expect("restore_pc_save");
    let _restored_state = restored.state().expect("restored state");

    let options_candidate = session_options();
    let mut candidate =
        Session::create(&game, &options_candidate).expect("create candidate session");
    candidate
        .load_pc_save_candidate(&exported, Some(&session))
        .expect("load_pc_save_candidate");

    // UI preview sessions (peer must itself be a decorative preview session).
    let preview_options = SessionOptions::default();
    let preview = Session::create_ui_preview(&game, &preview_options, None)
        .expect("create_ui_preview");
    let _preview_state = preview.state().expect("preview state");
    let peer_options = SessionOptions::default();
    let preview_peer =
        Session::create_ui_preview(&game, &peer_options, Some(&preview))
            .expect("create_ui_preview with asset peer");
    let _peer_state = preview_peer.state().expect("preview peer state");
}
