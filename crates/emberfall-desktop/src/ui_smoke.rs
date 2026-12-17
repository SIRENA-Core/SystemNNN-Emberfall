//! Headless capture of the desktop menu overlays for verification.

use std::path::Path;

use emberfall::Wait;
use emberfall_gpu::HeadlessPresenter;
use emberfall_text::TextPlaneRenderer;

use crate::menu::{self, VOLUME_IDS, VOLUME_LABELS};
use crate::png_out::write_rgb_png;
use crate::story::Story;

pub fn run(story: &mut Story, dir: &Path) -> Result<(), String> {
    let result = run_inner(story, dir);
    // Always finalize the session (WAV export and statistics) once.
    story.shutdown();
    result
}

fn run_inner(story: &mut Story, dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir)
        .map_err(|error| format!("create ui capture dir {}: {error}", dir.display()))?;
    let (width, height) = story.canvas_size();
    let mut presenter = HeadlessPresenter::new(width, height)?;
    let mut reached_dialogue = false;
    let mut finished_reason: Option<String> = None;
    for _ in 0..120 {
        let tick = story.tick(0, &mut presenter)?;
        if tick.error {
            let reason = if tick.reason.is_empty() {
                "unknown tick error".to_string()
            } else {
                tick.reason.clone()
            };
            return Err(format!("story tick error: {reason}"));
        }
        if tick.wait == Wait::Dialogue {
            reached_dialogue = true;
            break;
        }
        if tick.finished {
            finished_reason = Some(tick.reason.clone());
            break;
        }
    }
    if !reached_dialogue {
        return Err(match finished_reason {
            Some(reason) => format!("story finished before a dialogue: {reason}"),
            None => "story did not reach a dialogue within 120 frames".to_string(),
        });
    }
    let (frame_width, frame_height, frame) = story.copy_current_frame()?;
    if (frame_width, frame_height) != (width, height) {
        return Err(format!(
            "canvas changed while preparing ui capture: {frame_width}x{frame_height} vs {width}x{height}"
        ));
    }
    write_rgb_png(&dir.join("story.png"), width, height, &frame)
        .map_err(|error| format!("story png: {error}"))?;

    let mut renderer = TextPlaneRenderer::new();
    let title_items = menu::title_items(story.latest_save().is_some());
    let title = menu::render_menu_frame(
        &mut renderer,
        width,
        height,
        &[],
        "SystemNNN-Emberfall",
        &title_items,
        0,
        Some("↑/↓ 选择    Enter 确认    Esc 退出"),
    );
    write_rgb_png(&dir.join("title.png"), width, height, &title)
        .map_err(|error| format!("title png: {error}"))?;

    let system_items = menu::system_items();
    let sysmenu = menu::render_menu_frame(
        &mut renderer,
        width,
        height,
        &frame,
        "系统菜单",
        &system_items,
        1,
        Some("↑/↓ 选择    Enter 确认    Esc 返回游戏"),
    );
    write_rgb_png(&dir.join("sysmenu.png"), width, height, &sysmenu)
        .map_err(|error| format!("sysmenu png: {error}"))?;

    let entries = story.list_saves();
    let load_items: Vec<String> = if entries.is_empty() {
        vec!["（没有可读取的存档）".to_string()]
    } else {
        entries.iter().map(|entry| entry.label.clone()).collect()
    };
    let load = menu::render_menu_frame(
        &mut renderer,
        width,
        height,
        &frame,
        "读取存档",
        &load_items,
        0,
        Some("↑/↓ 选择    Enter 读取    Esc 返回"),
    );
    write_rgb_png(&dir.join("load.png"), width, height, &load)
        .map_err(|error| format!("load png: {error}"))?;

    let settings_items: Vec<String> = VOLUME_IDS
        .iter()
        .zip(VOLUME_LABELS.iter())
        .map(|(id, label)| format!("{label}  {}", story.volume(*id)))
        .collect();
    let settings = menu::render_menu_frame(
        &mut renderer,
        width,
        height,
        &frame,
        "环境设定",
        &settings_items,
        0,
        Some("↑/↓ 选择    ←/→ 调整    Esc 返回"),
    );
    write_rgb_png(&dir.join("settings.png"), width, height, &settings)
        .map_err(|error| format!("settings png: {error}"))?;

    for name in ["story.png", "title.png", "sysmenu.png", "load.png", "settings.png"] {
        println!("[desktop] ui capture {}", dir.join(name).display());
    }
    Ok(())
}
