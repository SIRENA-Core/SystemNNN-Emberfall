//! Desktop save-slot discovery and atomic writing.
//!
//! Slots mirror the Android `PcStorySave` / `SaveSlots` conventions: the game's
//! own PC saves (`sav/dataN.sav`, `sav/tdataN.sav` and their `.sav.bak`
//! fallbacks, `N < 4096`, case-insensitive) plus the desktop-only slot
//! `sav/emberfall-desktop-slot<N>.sav`. Every file is read with the engine's
//! `Session::inspect_pc_save` so the list shows the original save summary when
//! the archive is valid.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use emberfall::Session;
use emberfall_text::GameTextDecoder;

/// `SaveSlots.MAX_MANUAL_SLOTS` on Android; slot numbers are `< 4096`.
const MAX_MANUAL_SLOTS: u32 = 4096;

#[derive(Debug, Clone)]
pub struct SaveEntry {
    pub path: PathBuf,
    pub label: String,
}

pub fn desktop_slot_path(game: &Path) -> PathBuf {
    sav_directory(game)
        .join("emberfall-desktop-slot1.sav")
}

fn sav_directory(game: &Path) -> PathBuf {
    for name in ["sav", "SAV", "Sav"] {
        let candidate = game.join(name);
        if candidate.is_dir() {
            return candidate;
        }
    }
    game.join("sav")
}

/// Parses a slot file name into a canonical slot key and whether it is a
/// `.sav.bak` backup. Mirrors Android `PcStorySave.FILE_NAME`:
/// `(t?data)(0|[1-9][0-9]{0,3})\.sav(?:\.bak)?` with slot `< 4096`, plus the
/// desktop slot `emberfall-desktop-slot<digits>.sav` (`1..=4` digits, `< 4096`).
fn slot_key(name: &str) -> Option<(String, bool)> {
    let lower = name.to_ascii_lowercase();
    if let Some(digits) = lower
        .strip_prefix("emberfall-desktop-slot")
        .and_then(|rest| rest.strip_suffix(".sav"))
    {
        let bytes = digits.as_bytes();
        if bytes.is_empty() || bytes.len() > 4 || !bytes.iter().all(u8::is_ascii_digit) {
            return None;
        }
        let number: u32 = digits.parse().ok()?;
        if number >= MAX_MANUAL_SLOTS {
            return None;
        }
        return Some((format!("emberfall-desktop-slot{number}"), false));
    }
    let (prefix, rest) = if let Some(rest) = lower.strip_prefix("tdata") {
        ("tdata", rest)
    } else if let Some(rest) = lower.strip_prefix("data") {
        ("data", rest)
    } else {
        return None;
    };
    let (digits, backup) = if let Some(digits) = rest.strip_suffix(".sav") {
        (digits, false)
    } else if let Some(digits) = rest.strip_suffix(".sav.bak") {
        (digits, true)
    } else {
        return None;
    };
    let bytes = digits.as_bytes();
    if bytes.is_empty() || bytes.len() > 4 || !bytes.iter().all(u8::is_ascii_digit) {
        return None;
    }
    // `0|[1-9][0-9]{0,3}`: no leading zeroes on multi-digit numbers.
    if bytes.len() > 1 && bytes[0] == b'0' {
        return None;
    }
    let number: u32 = digits.parse().ok()?;
    if number >= MAX_MANUAL_SLOTS {
        return None;
    }
    Some((format!("{prefix}{number}"), backup))
}

fn slot_file_name(name: &str) -> bool {
    slot_key(name).is_some()
}

/// Scans the save directory newest first. When `dataN.sav` and `dataN.sav.bak`
/// coexist for the same slot only the `.sav` file is listed.
fn scan_slots(game: &Path) -> Vec<(SystemTime, PathBuf)> {
    let dir = sav_directory(game);
    let mut by_key: BTreeMap<String, (bool, SystemTime, PathBuf)> = BTreeMap::new();
    let Ok(entries) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if !path.is_file() || !slot_file_name(name) {
            continue;
        }
        let Some((key, backup)) = slot_key(name) else {
            continue;
        };
        let modified = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        let wins = match by_key.get(&key) {
            None => true,
            Some((existing_backup, existing_modified, existing_path)) => {
                if *existing_backup != backup {
                    // Prefer the primary `.sav` over its `.sav.bak` fallback.
                    !backup
                } else if modified != *existing_modified {
                    modified > *existing_modified
                } else {
                    path.cmp(existing_path) == Ordering::Less
                }
            }
        };
        if wins {
            by_key.insert(key, (backup, modified, path));
        }
    }
    let mut files: Vec<(SystemTime, PathBuf)> = by_key
        .into_values()
        .map(|(_, modified, path)| (modified, path))
        .collect();
    files.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));
    files
}

/// Lists save slots newest first. Invalid archives stay visible with a marker
/// instead of being hidden.
pub fn list_saves(game: &Path, decoder: &GameTextDecoder) -> Vec<SaveEntry> {
    scan_slots(game)
        .into_iter()
        .map(|(_, path)| {
            let desktop = path
                .file_name()
                .and_then(|name| name.to_str())
                .map(|name| name.to_ascii_lowercase().starts_with("emberfall-desktop-slot"))
                .unwrap_or(false);
            let label = describe(&path, decoder, desktop);
            SaveEntry { path, label }
        })
        .collect()
}

/// Returns the most recently modified slot whose bytes parse as a PC save
/// (newest first); invalid archives are skipped and `None` is returned when
/// none parse.
pub fn latest_save(game: &Path) -> Option<PathBuf> {
    for (_, path) in scan_slots(game) {
        let Ok(bytes) = fs::read(&path) else {
            continue;
        };
        if Session::inspect_pc_save(&bytes, 0).is_ok() {
            return Some(path);
        }
    }
    None
}

fn describe(path: &Path, decoder: &GameTextDecoder, desktop: bool) -> String {
    let name = path.file_name().and_then(|name| name.to_str()).unwrap_or("save");
    let prefix = if desktop { "[桌面] " } else { "" };
    let Ok(bytes) = fs::read(path) else {
        return format!("{prefix}{name}（无法读取）");
    };
    match Session::inspect_pc_save(&bytes, 0) {
        Ok(preview) => {
            let summary = decoder.decode(&preview.summary).unwrap_or_default();
            let text: String = summary
                .chars()
                .filter(|character| !character.is_control())
                .take(26)
                .collect();
            let text = text.trim();
            if text.is_empty() {
                format!("{prefix}{name}")
            } else {
                format!("{prefix}{name}  {text}")
            }
        }
        Err(_) => format!("{prefix}{name}（无效存档）"),
    }
}

/// Writes `bytes` to a sibling temporary file and renames it over `path`.
/// Any failure while writing or syncing removes the temporary file.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("save");
    let temporary = path.with_file_name(format!(".{file_name}.tmp"));
    let written = (|| -> io::Result<()> {
        let mut file = fs::File::create(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(error) = written {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    match fs::rename(&temporary, path) {
        Ok(()) => Ok(()),
        Err(error) => {
            let _ = fs::remove_file(&temporary);
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn temp_game(tag: &str) -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "emberfall-saves-{tag}-{}-{unique}",
            std::process::id()
        ));
        fs::create_dir_all(root.join("sav")).expect("create temp sav dir");
        root
    }

    fn set_mtime(path: &Path, seconds: u64) {
        let time = SystemTime::UNIX_EPOCH + Duration::from_secs(seconds);
        let file = fs::OpenOptions::new()
            .write(true)
            .open(path)
            .expect("open for mtime");
        file.set_modified(time).expect("set mtime");
    }

    #[test]
    fn slot_names_follow_game_and_desktop_conventions() {
        for name in [
            "data0.sav",
            "tdata0.sav",
            "tdata12.sav",
            "DATA3.SAV",
            "data4095.sav",
            "data1.sav.bak",
            "tdata4095.SAV.BAK",
            "emberfall-desktop-slot0.sav",
            "emberfall-desktop-slot1.sav",
            "EMBERFALL-DESKTOP-SLOT4095.SAV",
        ] {
            assert!(slot_file_name(name), "{name} should be a slot");
        }
        for name in [
            "data03.sav",
            "data4096.sav",
            "data.sav",
            "tdata.sav",
            "data1.bak",
            "data1.sav.bak.bak",
            "data12345.sav",
            "data-1.sav",
            "sysfile.sav",
            "other.sav",
            "emberfall-desktop-slot.sav",
            "emberfall-desktop-slot4096.sav",
            "emberfall-desktop-slot1.sav.bak",
            "emberfall-desktop-slot12345.sav",
        ] {
            assert!(!slot_file_name(name), "{name} should not be a slot");
        }
    }

    #[test]
    fn scan_deduplicates_backup_and_sorts_by_mtime() {
        let game = temp_game("scan-order");
        let sav = game.join("sav");
        let files = [
            ("data2.sav", 10u64),
            ("data5.sav", 15),
            ("tdata3.sav", 20),
            ("data1.sav", 30),
            ("data5.sav.bak", 50),
            ("tdata7.sav.bak", 5),
        ];
        for (name, seconds) in files {
            let path = sav.join(name);
            fs::write(&path, b"not a real save").unwrap();
            set_mtime(&path, 1_700_000_000 + seconds);
        }
        let scanned: Vec<String> = scan_slots(&game)
            .into_iter()
            .map(|(_, path)| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or_default()
                    .to_string()
            })
            .collect();
        assert_eq!(
            scanned,
            vec![
                "data1.sav".to_string(),
                "tdata3.sav".to_string(),
                "data5.sav".to_string(),
                "data2.sav".to_string(),
                "tdata7.sav.bak".to_string(),
            ]
        );
        // Every file is junk, so no slot parses as a PC save.
        assert_eq!(latest_save(&game), None);
        let _ = fs::remove_dir_all(&game);
    }

    #[test]
    fn scan_lists_slots_and_marks_invalid_archives() {
        let game = temp_game("scan");
        let data = game.join("sav/data2.sav");
        let desktop = game.join("sav/emberfall-desktop-slot1.sav");
        fs::write(&data, b"not a real save").unwrap();
        fs::write(&desktop, b"also not a real save").unwrap();
        let decoder = GameTextDecoder::load(&game).expect("decoder loads with empty tunnel");
        let entries = list_saves(&game, &decoder);
        assert_eq!(entries.len(), 2);
        let labels: Vec<&str> = entries.iter().map(|entry| entry.label.as_str()).collect();
        assert!(labels.iter().any(|label| label.contains("data2.sav")));
        assert!(labels.iter().any(|label| label.contains("emberfall-desktop-slot1.sav")));
        assert!(labels.iter().any(|label| label.starts_with("[桌面] ")));
        assert!(labels.iter().all(|label| label.contains("（无效存档）")));
        assert_eq!(latest_save(&game), None);
        assert_eq!(desktop_slot_path(&game), desktop);
        let _ = fs::remove_dir_all(&game);
    }

    #[test]
    fn write_atomic_replaces_and_cleans_up() {
        let game = temp_game("write");
        let target = game.join("sav/emberfall-desktop-slot1.sav");
        write_atomic(&target, b"first").unwrap();
        write_atomic(&target, b"second").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"second");
        assert!(!game.join("sav/.emberfall-desktop-slot1.sav.tmp").exists());
        let _ = fs::remove_dir_all(&game);
    }

    #[cfg(unix)]
    #[test]
    fn write_atomic_cleans_up_temporary_on_write_failure() {
        use std::os::unix::fs::symlink;
        let game = temp_game("write-fail");
        let target = game.join("sav/emberfall-desktop-slot1.sav");
        let temporary = game.join("sav/.emberfall-desktop-slot1.sav.tmp");
        // A dangling symlink whose target directory is missing makes
        // `File::create` fail while still leaving the temporary path to clean.
        symlink(game.join("sav/missing-dir/target"), &temporary).expect("create symlink");
        assert!(write_atomic(&target, b"data").is_err());
        assert!(
            fs::symlink_metadata(&temporary).is_err(),
            "temporary file must be removed after a write failure"
        );
        assert!(!target.exists());
        let _ = fs::remove_dir_all(&game);
    }
}
