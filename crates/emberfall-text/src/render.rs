//! Message plane rendering with cosmic-text 0.19 + swash.
//!
//! [`TextPlaneRenderer`] produces the first-version story plane: a translucent
//! rounded dialog window with a speaker line and wrapped body text, plus a
//! numbered option list. Pixels are premultiplied RGBA8 with
//! `stride == width * 4`, ready for [`emberfall::MessagePlaneDesc`].
//!
//! Deliberate first-version limits: the engine's ruby text, emphasis styles,
//! `nextX` advances, name-window textures, per-glyph typewriter pacing and
//! floating layer are not reproduced. Glyph rasterization comes from the
//! system fonts discovered by fontdb; the selected family is reported through
//! [`TextPlaneRenderer::font_family`] so screenshot differences against
//! Android/the C++ player can be attributed to the font choice.

use cosmic_text::{
    Attrs, Buffer, Color, Family, FontSystem, Metrics, PhysicalGlyph, Shaping, SwashCache,
    SwashContent, SwashImage, Wrap,
};

/// Options-first CJK families, most complete coverage first.
const CJK_FAMILIES: &[&str] = &[
    "PingFang SC",
    "PingFang TC",
    "Hiragino Sans GB",
    "Hiragino Sans",
    "Heiti SC",
    "Songti SC",
    "STHeiti",
    "Noto Sans CJK SC",
    "Noto Sans SC",
    "Source Han Sans SC",
    "Source Han Sans",
    "Microsoft YaHei",
    "Yu Gothic",
    "Meiryo",
    "MS Gothic",
    "Arial Unicode MS",
    "SimSun",
    "WenQuanYi Micro Hei",
];

/// Pre-multiplied RGBA8 plane output.
///
/// `rgba_premultiplied.len() == stride * height`; `floating` is empty in the
/// first version (the floating layer carries no content yet).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PlaneBuffers {
    pub width: u32,
    pub height: u32,
    pub stride: usize,
    pub rgba_premultiplied: Vec<u8>,
    pub floating: Vec<u8>,
}

impl PlaneBuffers {
    pub fn new(width: u32, height: u32) -> Self {
        let stride = width as usize * 4;
        Self {
            width,
            height,
            stride,
            rgba_premultiplied: vec![0; stride * height as usize],
            floating: Vec::new(),
        }
    }

    /// Returns `true` when at least one pixel has a non-zero alpha channel.
    pub fn has_content(&self) -> bool {
        self.rgba_premultiplied
            .chunks_exact(4)
            .any(|pixel| pixel[3] != 0)
    }
}

/// Everything the plane needs for one frame, already decoded to UTF-8.
#[derive(Debug, Clone, Default)]
pub struct PlaneInput<'a> {
    pub canvas_width: u32,
    pub canvas_height: u32,
    pub speaker: &'a str,
    pub body: &'a str,
    /// Decoded selection option labels in engine order (1-based numbering is
    /// added by the renderer).
    pub options: &'a [String],
    /// Zero-based index of the currently highlighted option.
    pub selected_option: Option<usize>,
    /// Optional typewriter cutoff in characters; `None` shows the full body.
    pub visible_chars: Option<usize>,
    /// When false the dialog window (speaker + body) is hidden; options are
    /// still drawn so a hidden window with a pending choice stays usable.
    pub show_window: bool,
}

/// Options for the desktop menu overlay rendered by
/// [`TextPlaneRenderer::render_menu`].
#[derive(Debug, Clone, Default)]
pub struct MenuPlaneInput<'a> {
    pub canvas_width: u32,
    pub canvas_height: u32,
    pub title: &'a str,
    pub items: &'a [String],
    /// Zero-based index of the highlighted item (out-of-range values are
    /// clamped to the last item).
    pub selected: usize,
    /// Optional hint or status line shown under the list.
    pub detail: Option<&'a str>,
}

struct Layout {
    box_x: f32,
    box_y: f32,
    box_w: f32,
    box_h: f32,
    radius: f32,
    padding: f32,
    body_font: f32,
    body_line: f32,
    speaker_font: f32,
    option_font: f32,
}

impl Layout {
    fn new(width: u32, height: u32) -> Self {
        let w = width as f32;
        let h = height as f32;
        let box_w = (w * 0.88).round().max(64.0);
        let box_h = (h * 0.26).round().max(48.0);
        let box_x = ((w - box_w) * 0.5).round();
        let box_y = (h - box_h - (h * 0.05).round()).max(0.0);
        let body_font = (h * 0.039).clamp(20.0, 34.0);
        Self {
            box_x,
            box_y,
            box_w,
            box_h,
            radius: (box_h * 0.12).clamp(6.0, 28.0),
            padding: (box_h * 0.10).clamp(12.0, 26.0),
            body_font,
            body_line: body_font * 1.35,
            speaker_font: body_font * 0.82,
            option_font: (body_font * 0.92).clamp(18.0, 32.0),
        }
    }
}

/// cosmic-text/swash message plane renderer.
pub struct TextPlaneRenderer {
    font_system: FontSystem,
    swash: SwashCache,
    buffer: Buffer,
    family: Option<String>,
    warnings: Vec<String>,
}

impl std::fmt::Debug for TextPlaneRenderer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextPlaneRenderer")
            .field("family", &self.family)
            .field("warnings", &self.warnings)
            .finish()
    }
}

impl Default for TextPlaneRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl TextPlaneRenderer {
    /// Loads the system fonts and resolves a CJK-capable family.
    pub fn new() -> Self {
        let mut font_system = FontSystem::new();
        let family = pick_family(&font_system);
        let mut warnings = Vec::new();
        if let Some(name) = &family {
            if !has_glyph(&mut font_system, name, '虽') {
                warnings.push(format!(
                    "font family {name} has no CJK coverage; falling back to the default face"
                ));
            }
        } else {
            warnings.push(
                "no CJK system font found; CJK glyphs may fall back to tofu".to_string(),
            );
        }
        let metrics = Metrics::new(28.0, 38.0);
        let buffer = Buffer::new(&mut font_system, metrics);
        Self {
            font_system,
            swash: SwashCache::new(),
            buffer,
            family,
            warnings,
        }
    }

    /// Resolved CJK family name, if a known family was found.
    pub fn font_family(&self) -> Option<&str> {
        self.family.as_deref()
    }

    /// Non-fatal setup diagnostics.
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// Renders a plane for the given input.
    pub fn render(&mut self, input: &PlaneInput<'_>) -> PlaneBuffers {
        let width = input.canvas_width;
        let height = input.canvas_height;
        let mut plane = PlaneBuffers::new(width, height);
        if width == 0 || height == 0 {
            return plane;
        }
        let layout = Layout::new(width, height);
        self.buffer.set_wrap(Wrap::WordOrGlyph);
        if input.show_window {
            self.draw_window(&mut plane, input, &layout);
        }
        if !input.options.is_empty() {
            self.draw_options(&mut plane, input, &layout);
        }
        plane
    }

    /// Renders a translucent full-screen menu overlay: dimmed backdrop, a
    /// centred panel, the title, selectable items with a highlighted row and
    /// an optional detail line.
    pub fn render_menu(&mut self, input: &MenuPlaneInput<'_>) -> PlaneBuffers {
        let width = input.canvas_width;
        let height = input.canvas_height;
        let mut plane = PlaneBuffers::new(width, height);
        if width == 0 || height == 0 {
            return plane;
        }
        let w = width as f32;
        let h = height as f32;
        fill_round_rect(
            &mut plane,
            0,
            0,
            width as i32,
            height as i32,
            0,
            premul([0, 0, 0], 180),
        );
        let title_font = (h * 0.05).clamp(26.0, 44.0);
        let item_font = (h * 0.042).clamp(22.0, 36.0);
        let item_row = item_font * 1.65;
        let detail_font = (h * 0.027).clamp(15.0, 24.0);
        let padding = (w * 0.04).clamp(18.0, 48.0);
        let max_w = (w - 24.0).max(1.0);
        let min_w = 280.0_f32.min(max_w);
        let panel_w = (w * 0.56).clamp(min_w, max_w);
        let max_panel_h = (h - 16.0).max(1.0);
        let title_block = if input.title.is_empty() {
            0.0
        } else {
            title_font * 1.8
        };
        let detail_block = if input.detail.is_some() {
            detail_font * 2.0
        } else {
            0.0
        };
        let fixed_h = title_block + detail_block + padding * 2.0;
        // Only render a window of rows that fits inside the panel; keep the
        // selected row visible inside that window.
        let max_rows = (((max_panel_h - fixed_h).max(0.0)) / item_row)
            .floor()
            .max(1.0) as usize;
        let total = input.items.len();
        let visible_rows = total.min(max_rows).max(1);
        let selected = input.selected.min(total.saturating_sub(1));
        let start = selected
            .saturating_sub(visible_rows.saturating_sub(1))
            .min(total.saturating_sub(visible_rows));
        let shown_end = (start + visible_rows).min(total);
        let shown = &input.items[start.min(total)..shown_end];
        let panel_h =
            (title_block + item_row * visible_rows as f32 + detail_block + padding * 2.0)
                .min(max_panel_h);
        let x0 = ((w - panel_w) * 0.5).round();
        let y0 = ((h - panel_h) * 0.5).round();
        let radius = (panel_h * 0.04).clamp(8.0, 22.0) as i32;
        fill_round_rect(
            &mut plane,
            x0 as i32,
            y0 as i32,
            (x0 + panel_w) as i32,
            (y0 + panel_h) as i32,
            radius,
            premul([170, 180, 205], 120),
        );
        fill_round_rect(
            &mut plane,
            x0 as i32 + 2,
            y0 as i32 + 2,
            (x0 + panel_w) as i32 - 2,
            (y0 + panel_h) as i32 - 2,
            (radius - 2).max(2),
            premul([10, 13, 24], 232),
        );
        let text_w = (panel_w - padding * 2.0).max(1.0);
        let mut y = y0 + padding * 0.8;
        if !input.title.is_empty() {
            self.draw_text(
                &mut plane,
                input.title,
                x0 + padding,
                y,
                text_w,
                title_font * 1.5,
                title_font,
                title_font * 1.25,
                Color::rgb(120, 214, 255),
            );
            y += title_font * 1.8;
        }
        for (offset, item) in shown.iter().enumerate() {
            let active = start + offset == selected;
            let (label, color) = if active {
                (
                    format!("▶ {item}"),
                    Color::rgb(255, 214, 120),
                )
            } else {
                (format!("  {item}"), Color::rgb(232, 236, 245))
            };
            self.draw_text(
                &mut plane,
                &label,
                x0 + padding,
                y,
                text_w,
                item_row,
                item_font,
                item_font * 1.3,
                color,
            );
            y += item_row;
        }
        if let Some(detail) = input.detail {
            if !detail.is_empty() {
                self.draw_text(
                    &mut plane,
                    detail,
                    x0 + padding,
                    y + detail_font * 0.5,
                    text_w,
                    detail_font * 2.4,
                    detail_font,
                    detail_font * 1.35,
                    Color::rgb(176, 188, 210),
                );
            }
        }
        plane
    }

    fn attrs_for(family: Option<&str>) -> Attrs<'_> {
        Attrs::new()
            .family(match family {
                Some(name) => Family::Name(name),
                None => Family::SansSerif,
            })
            .color(Color::rgb(255, 255, 255))
    }

    fn draw_window(&mut self, plane: &mut PlaneBuffers, input: &PlaneInput<'_>, layout: &Layout) {
        let x0 = layout.box_x as i32;
        let y0 = layout.box_y as i32;
        let x1 = (layout.box_x + layout.box_w) as i32;
        let y1 = (layout.box_y + layout.box_h) as i32;
        let radius = layout.radius as i32;
        // Border ring first, then the inset fill.
        fill_round_rect(
            plane,
            x0,
            y0,
            x1,
            y1,
            radius,
            premul([168, 178, 200], 110),
        );
        fill_round_rect(
            plane,
            x0 + 2,
            y0 + 2,
            x1 - 2,
            y1 - 2,
            (radius - 2).max(2),
            premul([8, 10, 18], 205),
        );

        let text_x = layout.box_x + layout.padding;
        let text_w = layout.box_w - layout.padding * 2.0;
        let mut top = layout.box_y + layout.padding * 0.55;
        if !input.speaker.is_empty() {
            let speaker_h = layout.speaker_font * 1.5;
            self.draw_text(
                plane,
                input.speaker,
                text_x,
                top,
                text_w,
                speaker_h,
                layout.speaker_font,
                speaker_h,
                Color::rgb(255, 216, 150),
            );
            top += speaker_h;
        }
        let body_bottom = layout.box_y + layout.box_h - layout.padding;
        let body_h = (body_bottom - top).max(layout.body_line);
        let body: String = match input.visible_chars {
            Some(limit) if input.body.chars().count() > limit => {
                input.body.chars().take(limit).collect()
            }
            _ => input.body.to_string(),
        };
        if !body.is_empty() {
            self.draw_text(
                plane,
                &body,
                text_x,
                top,
                text_w,
                body_h,
                layout.body_font,
                layout.body_line,
                Color::rgb(245, 246, 250),
            );
        }
    }

    fn draw_options(&mut self, plane: &mut PlaneBuffers, input: &PlaneInput<'_>, layout: &Layout) {
        let count = input.options.len();
        let row_h = (layout.option_font * 1.55).round();
        let panel_pad = (row_h * 0.35).round().max(8.0);
        let panel_w = ((plane.width as f32) * 0.40)
            .max(220.0)
            .min(plane.width as f32 - 16.0);
        let panel_h = row_h * count as f32 + panel_pad * 2.0;
        let x1 = plane.width as f32 - (plane.width as f32 * 0.04).round();
        let x0 = (x1 - panel_w).max(0.0);
        let y1 = (layout.box_y - (plane.height as f32 * 0.02).round()).max(panel_h + 8.0);
        let y0 = (y1 - panel_h).max(0.0);

        fill_round_rect(
            plane,
            x0 as i32,
            y0 as i32,
            x1 as i32,
            y1 as i32,
            12,
            premul([150, 165, 195], 90),
        );
        fill_round_rect(
            plane,
            x0 as i32 + 2,
            y0 as i32 + 2,
            x1 as i32 - 2,
            y1 as i32 - 2,
            10,
            premul([6, 10, 20], 200),
        );

        let text_x = x0 + panel_pad;
        let text_w = panel_w - panel_pad * 2.0;
        let mut row_top = y0 + panel_pad;
        for (index, option) in input.options.iter().enumerate() {
            let selected = input.selected_option == Some(index);
            if selected {
                fill_round_rect(
                    plane,
                    (text_x - 6.0) as i32,
                    (row_top + 2.0) as i32,
                    (text_x + text_w + 6.0) as i32,
                    (row_top + row_h - 2.0) as i32,
                    6,
                    premul([64, 116, 196], 150),
                );
            }
            let label = if selected {
                format!("\u{25b6} {}. {}", index + 1, option)
            } else {
                format!("  {}. {}", index + 1, option)
            };
            let color = if selected {
                Color::rgb(255, 240, 170)
            } else {
                Color::rgb(230, 234, 244)
            };
            self.draw_text(
                plane,
                &label,
                text_x,
                row_top,
                text_w,
                row_h,
                layout.option_font,
                row_h,
                color,
            );
            row_top += row_h;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_text(
        &mut self,
        plane: &mut PlaneBuffers,
        text: &str,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        font_size: f32,
        line_height: f32,
        color: Color,
    ) {
        if text.is_empty() {
            return;
        }
        self.buffer
            .set_metrics(Metrics::new(font_size, line_height));
        self.buffer
            .set_size(Some(width.max(1.0)), Some(height.max(1.0)));
        // Keep the selected family alive locally so `attrs` does not borrow
        // `self` while the buffer is mutated.
        let family = self.family.clone();
        let attrs = Self::attrs_for(family.as_deref());
        self.buffer
            .set_text(text, &attrs, Shaping::Advanced, None);
        self.buffer.shape_until_scroll(&mut self.font_system, true);
        let mut glyphs: Vec<PhysicalGlyph> = Vec::new();
        for run in self.buffer.layout_runs() {
            for glyph in run.glyphs {
                glyphs.push(glyph.physical((x, y + run.line_y), 1.0));
            }
        }
        let rgba = color.as_rgba();
        for physical in glyphs {
            if let Some(image) = self.swash.get_image(&mut self.font_system, physical.cache_key) {
                draw_glyph_image(plane, image, physical.x, physical.y, rgba);
            }
        }
    }
}

fn pick_family(font_system: &FontSystem) -> Option<String> {
    let mut names: Vec<String> = Vec::new();
    for face in font_system.db().faces() {
        for (family, _) in &face.families {
            names.push(family.clone());
        }
    }
    for candidate in CJK_FAMILIES {
        if names
            .iter()
            .any(|name| name.eq_ignore_ascii_case(candidate))
        {
            return Some((*candidate).to_string());
        }
    }
    None
}

fn has_glyph(font_system: &mut FontSystem, family: &str, character: char) -> bool {
    let attrs = Attrs::new().family(Family::Name(family));
    let mut buffer = Buffer::new(font_system, Metrics::new(24.0, 30.0));
    buffer.set_size(Some(256.0), Some(64.0));
    buffer.set_text(&character.to_string(), &attrs, Shaping::Advanced, None);
    buffer.shape_until_scroll(font_system, true);
    buffer
        .layout_runs()
        .flat_map(|run| run.glyphs.iter())
        .any(|glyph| glyph.glyph_id != 0)
}

fn premul(rgb: [u8; 3], alpha: u8) -> [u8; 4] {
    let scale = |value: u8| ((value as u32 * alpha as u32 + 127) / 255) as u8;
    [scale(rgb[0]), scale(rgb[1]), scale(rgb[2]), alpha]
}

/// Source-over blend of a premultiplied pixel, matching the engine's integer
/// formula `dst = src + (dst * (255 - a) + 127) / 255`.
fn blend_pixel(dst: &mut [u8], index: usize, src: [u8; 4]) {
    let alpha = src[3] as u32;
    if alpha == 0 {
        return;
    }
    let remaining = 255 - alpha;
    if alpha == 255 {
        dst[index..index + 4].copy_from_slice(&src);
        return;
    }
    for channel in 0..3 {
        let value = src[channel] as u32 + (dst[index + channel] as u32 * remaining + 127) / 255;
        dst[index + channel] = value.min(255) as u8;
    }
    let value = alpha + (dst[index + 3] as u32 * remaining + 127) / 255;
    dst[index + 3] = value.min(255) as u8;
}

fn fill_round_rect(
    plane: &mut PlaneBuffers,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    radius: i32,
    color: [u8; 4],
) {
    let width = plane.width as i32;
    let height = plane.height as i32;
    let x0 = x0.max(0);
    let y0 = y0.max(0);
    let x1 = x1.min(width);
    let y1 = y1.min(height);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let radius = radius.max(0).min((x1 - x0) / 2).min((y1 - y0) / 2);
    for y in y0..y1 {
        for x in x0..x1 {
            let left_band = x < x0 + radius;
            let right_band = x >= x1 - radius;
            let top_band = y < y0 + radius;
            let bottom_band = y >= y1 - radius;
            if (left_band || right_band) && (top_band || bottom_band) {
                let corner_x = if left_band { x0 + radius } else { x1 - radius - 1 };
                let corner_y = if top_band { y0 + radius } else { y1 - radius - 1 };
                let dx = x - corner_x;
                let dy = y - corner_y;
                if dx * dx + dy * dy > radius * radius {
                    continue;
                }
            }
            let index = (y as usize * plane.width as usize + x as usize) * 4;
            blend_pixel(&mut plane.rgba_premultiplied, index, color);
        }
    }
}

fn draw_glyph_image(
    plane: &mut PlaneBuffers,
    image: &SwashImage,
    origin_x: i32,
    origin_y: i32,
    color: [u8; 4],
) {
    let placement = image.placement;
    let left = origin_x + placement.left;
    let top = origin_y - placement.top;
    let width = placement.width as i32;
    let height = placement.height as i32;
    match image.content {
        SwashContent::Mask => {
            let mut offset = 0usize;
            for y in 0..height {
                for x in 0..width {
                    let coverage = image.data[offset] as u32;
                    offset += 1;
                    if coverage == 0 {
                        continue;
                    }
                    let alpha = (coverage * color[3] as u32 + 127) / 255;
                    let source = [
                        ((color[0] as u32 * alpha + 127) / 255) as u8,
                        ((color[1] as u32 * alpha + 127) / 255) as u8,
                        ((color[2] as u32 * alpha + 127) / 255) as u8,
                        alpha as u8,
                    ];
                    blend_plane_pixel(plane, left + x, top + y, source);
                }
            }
        }
        SwashContent::Color => {
            let mut offset = 0usize;
            for y in 0..height {
                for x in 0..width {
                    let straight = [
                        image.data[offset],
                        image.data[offset + 1],
                        image.data[offset + 2],
                        image.data[offset + 3],
                    ];
                    offset += 4;
                    let alpha = (straight[3] as u32 * color[3] as u32 + 127) / 255;
                    if alpha == 0 {
                        continue;
                    }
                    let source = [
                        ((straight[0] as u32 * alpha + 127) / 255) as u8,
                        ((straight[1] as u32 * alpha + 127) / 255) as u8,
                        ((straight[2] as u32 * alpha + 127) / 255) as u8,
                        alpha as u8,
                    ];
                    blend_plane_pixel(plane, left + x, top + y, source);
                }
            }
        }
        SwashContent::SubpixelMask => {
            // Not requested (alpha masks are); treated as fully opaque pixels.
            let source = premul([color[0], color[1], color[2]], color[3]);
            for y in 0..height {
                for x in 0..width {
                    blend_plane_pixel(plane, left + x, top + y, source);
                }
            }
        }
    }
}

fn blend_plane_pixel(plane: &mut PlaneBuffers, x: i32, y: i32, source: [u8; 4]) {
    if x < 0 || y < 0 || x >= plane.width as i32 || y >= plane.height as i32 {
        return;
    }
    let index = (y as usize * plane.width as usize + x as usize) * 4;
    blend_pixel(&mut plane.rgba_premultiplied, index, source);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_plane_renders_and_selection_changes_pixels() {
        let mut renderer = TextPlaneRenderer::new();
        let items = vec![
            "新的游戏".to_string(),
            "继续游戏".to_string(),
            "退出".to_string(),
        ];
        let first = renderer.render_menu(&MenuPlaneInput {
            canvas_width: 640,
            canvas_height: 360,
            title: "SystemNNN-Emberfall",
            items: &items,
            selected: 0,
            detail: Some("Enter 确认"),
        });
        assert_eq!((first.width, first.height, first.stride), (640, 360, 640 * 4));
        assert_eq!(first.rgba_premultiplied.len(), 640 * 360 * 4);
        assert!(first.has_content());
        for pixel in first.rgba_premultiplied.chunks_exact(4) {
            assert!(pixel[0] <= pixel[3] && pixel[1] <= pixel[3] && pixel[2] <= pixel[3]);
        }
        let second = renderer.render_menu(&MenuPlaneInput {
            canvas_width: 640,
            canvas_height: 360,
            title: "SystemNNN-Emberfall",
            items: &items,
            selected: 1,
            detail: Some("Enter 确认"),
        });
        assert_ne!(first.rgba_premultiplied, second.rgba_premultiplied);
    }

    #[test]
    fn menu_renders_on_narrow_canvases_without_panicking() {
        let mut renderer = TextPlaneRenderer::new();
        let items = vec![
            "新的游戏".to_string(),
            "继续游戏".to_string(),
            "退出".to_string(),
        ];
        for (width, height) in [(200u32, 120u32), (240, 180)] {
            let plane = renderer.render_menu(&MenuPlaneInput {
                canvas_width: width,
                canvas_height: height,
                title: "SystemNNN-Emberfall",
                items: &items,
                selected: 1,
                detail: Some("↑/↓ 选择    Enter 确认    Esc 退出"),
            });
            assert_eq!(
                (plane.width, plane.height, plane.stride),
                (width, height, width as usize * 4)
            );
            assert_eq!(
                plane.rgba_premultiplied.len(),
                width as usize * height as usize * 4
            );
            assert!(plane.has_content());
            for pixel in plane.rgba_premultiplied.chunks_exact(4) {
                assert!(pixel[0] <= pixel[3] && pixel[1] <= pixel[3] && pixel[2] <= pixel[3]);
            }
        }
    }

    #[test]
    fn long_menu_list_scrolls_to_the_selected_item() {
        let mut renderer = TextPlaneRenderer::new();
        let items: Vec<String> = (0..30).map(|index| format!("存档槽 {index}")).collect();
        let first = renderer.render_menu(&MenuPlaneInput {
            canvas_width: 320,
            canvas_height: 180,
            title: "读取存档",
            items: &items,
            selected: 0,
            detail: Some("↑/↓ 选择    Enter 读取    Esc 返回"),
        });
        let last = renderer.render_menu(&MenuPlaneInput {
            canvas_width: 320,
            canvas_height: 180,
            title: "读取存档",
            items: &items,
            selected: 29,
            detail: Some("↑/↓ 选择    Enter 读取    Esc 返回"),
        });
        assert_eq!((first.width, first.height), (320, 180));
        assert_eq!((last.width, last.height), (320, 180));
        assert!(first.has_content() && last.has_content());
        assert_ne!(first.rgba_premultiplied, last.rgba_premultiplied);
        // Out-of-range selections clamp instead of panicking or vanishing.
        let clamped = renderer.render_menu(&MenuPlaneInput {
            canvas_width: 320,
            canvas_height: 180,
            title: "读取存档",
            items: &items,
            selected: 100,
            detail: Some("↑/↓ 选择    Enter 读取    Esc 返回"),
        });
        assert_eq!(last, clamped);
    }

    fn sample_input(width: u32, height: u32) -> PlaneInput<'static> {
        PlaneInput {
            canvas_width: width,
            canvas_height: height,
            speaker: "美乃梨",
            body: "明明是来过很多次的地方，饭冢美乃梨却感到不安。",
            options: &[],
            selected_option: None,
            visible_chars: None,
            show_window: true,
        }
    }

    #[test]
    fn plane_has_expected_dimensions_and_alpha() {
        let mut renderer = TextPlaneRenderer::new();
        let plane = renderer.render(&sample_input(1280, 720));
        assert_eq!(plane.width, 1280);
        assert_eq!(plane.height, 720);
        assert_eq!(plane.stride, 1280 * 4);
        assert_eq!(plane.rgba_premultiplied.len(), 1280 * 4 * 720);
        assert!(plane.floating.is_empty());
        assert!(plane.has_content(), "dialog plane must contain visible pixels");
        // The dialog window sits in the lower half; the top band stays clear.
        let top_alpha = plane.rgba_premultiplied[..1280 * 4 * 100]
            .chunks_exact(4)
            .map(|pixel| pixel[3])
            .max()
            .unwrap_or(0);
        assert_eq!(top_alpha, 0, "top band must remain transparent");
        // Bounds: every pixel is premultiplied (channel <= alpha).
        for pixel in plane.rgba_premultiplied.chunks_exact(4) {
            assert!(pixel[0] <= pixel[3] && pixel[1] <= pixel[3] && pixel[2] <= pixel[3]);
        }
    }

    #[test]
    fn rendering_is_deterministic_for_the_same_input() {
        let mut renderer = TextPlaneRenderer::new();
        let first = renderer.render(&sample_input(960, 540));
        let second = renderer.render(&sample_input(960, 540));
        assert_eq!(first, second);
    }

    #[test]
    fn visible_chars_truncates_body_text() {
        let mut renderer = TextPlaneRenderer::new();
        let full = renderer.render(&sample_input(1280, 720));
        let mut input = sample_input(1280, 720);
        input.visible_chars = Some(2);
        let clipped = renderer.render(&input);
        assert_ne!(full, clipped);
        let mut none = sample_input(1280, 720);
        none.visible_chars = Some(0);
        none.speaker = "";
        let empty_body = renderer.render(&none);
        assert!(empty_body.has_content(), "window frame still renders");
    }

    #[test]
    fn options_render_a_numbered_list() {
        let mut renderer = TextPlaneRenderer::new();
        let options = vec!["はい".to_string(), "いいえ".to_string()];
        let mut input = sample_input(1280, 720);
        input.options = &options;
        input.selected_option = Some(0);
        let plane = renderer.render(&input);
        assert!(plane.has_content());
        // Option panel lives on the right half, above the dialog box.
        let panel_x = 1280 * 3 / 5;
        let mut panel_alpha = 0u8;
        for y in 0..(720 * 70 / 100) {
            for x in panel_x..1280 {
                panel_alpha = panel_alpha.max(
                    plane.rgba_premultiplied[(y * 1280 + x) * 4 + 3],
                );
            }
        }
        assert!(panel_alpha > 0, "option panel must be drawn");
    }

    #[test]
    fn hidden_window_without_options_is_blank() {
        let mut renderer = TextPlaneRenderer::new();
        let mut input = sample_input(640, 360);
        input.show_window = false;
        let plane = renderer.render(&input);
        assert!(!plane.has_content());
    }
}
