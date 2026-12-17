//! Desktop menu state machine and menu-overlay compositing.

use emberfall_text::{MenuPlaneInput, PlaneBuffers, TextPlaneRenderer};

use crate::saves::SaveEntry;

pub const VOLUME_MUSIC: u32 = 100;
pub const VOLUME_SOUND: u32 = 101;
pub const VOLUME_VOICE: u32 = 102;
pub const VOLUME_TOTAL: u32 = 108;
pub const VOLUME_IDS: [u32; 4] = [VOLUME_MUSIC, VOLUME_SOUND, VOLUME_VOICE, VOLUME_TOTAL];
pub const VOLUME_LABELS: [&str; 4] = ["音乐音量", "音效音量", "语音音量", "总音量"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Title,
    Story,
    System,
    Load,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsReturn {
    Title,
    System,
}

pub struct MenuState {
    pub screen: Screen,
    pub selected: usize,
    pub settings_return: SettingsReturn,
    pub load_return: Screen,
    pub load_entries: Vec<SaveEntry>,
    pub message: Option<String>,
}

impl MenuState {
    pub fn new_title() -> Self {
        Self {
            screen: Screen::Title,
            selected: 0,
            settings_return: SettingsReturn::Title,
            load_return: Screen::Title,
            load_entries: Vec::new(),
            message: None,
        }
    }

    pub fn move_selection(&mut self, delta: i32, count: usize) {
        if count == 0 {
            self.selected = 0;
            return;
        }
        let count = count as i32;
        let value = (self.selected as i32 + delta).rem_euclid(count);
        self.selected = value as usize;
    }

    pub fn open_system(&mut self) {
        self.screen = Screen::System;
        self.selected = 0;
        self.message = None;
    }

    pub fn open_load(&mut self, entries: Vec<SaveEntry>, return_to: Screen) {
        self.load_entries = entries;
        self.load_return = return_to;
        self.screen = Screen::Load;
        self.selected = 0;
        self.message = None;
    }

    pub fn open_settings(&mut self, return_to: SettingsReturn) {
        self.settings_return = return_to;
        self.screen = Screen::Settings;
        self.selected = 0;
        self.message = None;
    }

    pub fn close_settings(&mut self) {
        self.screen = match self.settings_return {
            SettingsReturn::Title => Screen::Title,
            SettingsReturn::System => Screen::System,
        };
        self.selected = 0;
        self.message = None;
    }
}

pub fn title_items(can_continue: bool) -> Vec<String> {
    let continue_label = if can_continue {
        "继续游戏".to_string()
    } else {
        "继续游戏（无存档）".to_string()
    };
    vec![
        "新的游戏".to_string(),
        continue_label,
        "读取存档".to_string(),
        "环境设定".to_string(),
        "退出".to_string(),
    ]
}

pub fn system_items() -> Vec<String> {
    [
        "继续游戏",
        "存档",
        "读取存档",
        "环境设定",
        "回到标题",
        "结束游戏",
    ]
    .into_iter()
    .map(str::to_string)
    .collect()
}

pub fn volume_items(volumes: &[i32; 4]) -> Vec<String> {
    VOLUME_LABELS
        .iter()
        .zip(volumes.iter())
        .map(|(label, value)| format!("{label}  {value}"))
        .collect()
}

/// Premultiplied source-over of a message/menu plane onto an opaque RGB frame.
/// Matches the engine's `min(255, src + (dst * (255 - a) + 127) / 255)`.
pub fn composite_plane_over_rgb(rgb: &mut [u8], plane: &PlaneBuffers) {
    let width = plane.width.min(rgb_width(rgb, plane));
    if width == 0 || plane.height == 0 {
        return;
    }
    let pixels = plane.width as usize * plane.height as usize;
    for index in 0..pixels {
        let src = &plane.rgba_premultiplied[index * 4..index * 4 + 4];
        let alpha = src[3] as u32;
        if alpha == 0 {
            continue;
        }
        let Some(dst) = rgb.get_mut(index * 3..index * 3 + 3) else {
            break;
        };
        if alpha == 255 {
            dst.copy_from_slice(&src[..3]);
            continue;
        }
        let remaining = 255 - alpha;
        for channel in 0..3 {
            let value = src[channel] as u32 + (dst[channel] as u32 * remaining + 127) / 255;
            dst[channel] = value.min(255) as u8;
        }
    }
}

fn rgb_width(rgb: &[u8], plane: &PlaneBuffers) -> u32 {
    let plane_pixels = plane.width as usize * plane.height as usize;
    if plane_pixels == 0 {
        return 0;
    }
    ((rgb.len() / 3) / plane_pixels).min(plane.width as usize) as u32
}

/// Renders a menu overlay over `base_rgb` (black when the base has the wrong
/// size or is empty) and returns the composited RGB frame.
#[allow(clippy::too_many_arguments)]
pub fn render_menu_frame(
    renderer: &mut TextPlaneRenderer,
    width: u32,
    height: u32,
    base_rgb: &[u8],
    title: &str,
    items: &[String],
    selected: usize,
    detail: Option<&str>,
) -> Vec<u8> {
    let expected = width as usize * height as usize * 3;
    let mut rgb = if base_rgb.len() == expected {
        base_rgb.to_vec()
    } else {
        vec![0; expected]
    };
    let plane = renderer.render_menu(&MenuPlaneInput {
        canvas_width: width,
        canvas_height: height,
        title,
        items,
        selected,
        detail,
    });
    if plane.width == width && plane.height == height {
        composite_plane_over_rgb(&mut rgb, &plane);
    }
    rgb
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigation_wraps_and_resets() {
        let mut menu = MenuState::new_title();
        assert_eq!(menu.selected, 0);
        menu.move_selection(-1, 5);
        assert_eq!(menu.selected, 4);
        menu.move_selection(1, 5);
        assert_eq!(menu.selected, 0);
        menu.open_system();
        assert_eq!(menu.screen, Screen::System);
        assert_eq!(menu.selected, 0);
        menu.open_settings(SettingsReturn::System);
        menu.close_settings();
        assert_eq!(menu.screen, Screen::System);
        let entries = vec![SaveEntry {
            path: "data1.sav".into(),
            label: "data1.sav".into(),
        }];
        menu.open_load(entries, Screen::System);
        menu.move_selection(2, 1);
        assert_eq!(menu.selected, 0);
        assert_eq!(menu.screen, Screen::Load);
    }

    #[test]
    fn title_and_volume_items_are_stable() {
        let without = title_items(false);
        let with = title_items(true);
        assert_eq!(without.len(), 5);
        assert!(without[1].contains("无存档"));
        assert_eq!(with[1], "继续游戏");
        assert_eq!(system_items().len(), 6);
        let volumes = volume_items(&[80, 75, 100, 90]);
        assert_eq!(volumes[0], "音乐音量  80");
        assert_eq!(volumes[3], "总音量  90");
    }

    #[test]
    fn composite_matches_integer_source_over() {
        let mut plane = PlaneBuffers::new(2, 1);
        plane.rgba_premultiplied = vec![128, 64, 0, 128, 10, 20, 30, 255];
        let mut rgb = vec![200, 200, 200, 1, 2, 3];
        composite_plane_over_rgb(&mut rgb, &plane);
        // a=128: src + (dst * 127 + 127) / 255 = src + dst * 127 / 255 rounded
        assert_eq!(&rgb[0..3], &[128 + 100, 64 + 100, 0 + 100]);
        assert_eq!(&rgb[3..6], &[10, 20, 30]);
    }

    #[test]
    fn menu_frame_composites_over_base_and_black_falls_back() {
        let mut renderer = TextPlaneRenderer::new();
        let items = title_items(true);
        let frame = render_menu_frame(
            &mut renderer,
            320,
            180,
            &[],
            "SystemNNN-Emberfall",
            &items,
            0,
            Some("Enter 确认"),
        );
        assert_eq!(frame.len(), 320 * 180 * 3);
        let base = vec![255u8; 320 * 180 * 3];
        let over = render_menu_frame(
            &mut renderer,
            320,
            180,
            &base,
            "系统菜单",
            &system_items(),
            1,
            None,
        );
        assert_ne!(over, vec![255u8; 320 * 180 * 3]);
    }
}
