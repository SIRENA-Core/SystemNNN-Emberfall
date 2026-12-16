//! Real-game text decoding checks (skipped when the game root is absent).
//!
//! The two samples below are the `raw_hex` payloads of
//! `build/parity/golden-{1,2}.json`, captured by `nnn-scene-player --capture`
//! from `spt/dea_00_00.spt`. The expected strings were produced by this
//! decoder and hand-checked against the captured PNGs.

use std::path::PathBuf;

use emberfall_text::GameTextDecoder;

const DEFAULT_GAME: &str =
    "/Volumes/HUAWEI-M2LITE/game/魔法少女消耗战线 死终Ω神盾/DeadEndAegis [zh]";

const GOLDEN_1_HEX: &str = "96be96be90a5978881019c6b91bd8e9f9349926e95fb81438102996e94fc9454979c8b708ab4939e957388c00d0a";
const GOLDEN_1_EXPECTED: &str = "明明是来过很多次的地方，饭冢美乃梨却感到不安\r\n";

const GOLDEN_2_HEX: &str = "8103810490a5958395ea93498ccc810581439241810690b68a8897b98e4f944e810795738108810b81430d0a97df81068d58957388c0934990a593df8db198b9915299df9573810c9349810e8cbe81420d0a";
const GOLDEN_2_EXPECTED: &str = "虽说是父母的故乡，但她生活了三年还不习惯，\r\n令她更不安的是那些仍然听不懂的语言。\r\n";

fn test_game_root() -> Option<PathBuf> {
    let root = match std::env::var_os("EMBERFALL_TEST_GAME") {
        Some(value) => PathBuf::from(value),
        None => PathBuf::from(DEFAULT_GAME),
    };
    if root.join("spt").join("sys.spt").is_file() {
        Some(root)
    } else {
        eprintln!(
            "real_game: game directory {} not found; skipping",
            root.display()
        );
        None
    }
}

fn hex_bytes(text: &str) -> Vec<u8> {
    assert!(text.len() % 2 == 0, "hex sample must be even");
    (0..text.len() / 2)
        .map(|index| u8::from_str_radix(&text[index * 2..index * 2 + 2], 16).expect("hex"))
        .collect()
}

#[test]
fn decodes_golden_story_lines_from_the_real_game() {
    let Some(root) = test_game_root() else {
        return;
    };
    let decoder = GameTextDecoder::load(&root).expect("load decoder");
    // The shipped sjis_ext.bin is 2132 bytes = 1066 UTF-16LE entries.
    let tunnel_len = std::fs::metadata(root.join("sjis_ext.bin"))
        .expect("sjis_ext.bin")
        .len();
    assert_eq!(tunnel_len, 2132, "expected the canonical 58 table size");

    let first = decoder.decode(&hex_bytes(GOLDEN_1_HEX)).expect("line 1");
    assert_eq!(first, GOLDEN_1_EXPECTED);
    let second = decoder.decode(&hex_bytes(GOLDEN_2_HEX)).expect("line 2");
    assert_eq!(second, GOLDEN_2_EXPECTED);

    for line in [first, second] {
        assert!(!line.is_empty());
        assert!(!line.contains('\u{FFFD}'), "no replacement characters");
        assert!(
            line.chars().any(|character| ('\u{4e00}'..='\u{9fff}').contains(&character)),
            "decoded line must contain CJK text"
        );
    }
}
