//! Shared Capsule Corp / Dragon Ball Z HD Remaster UI theme and fast RGBA drawing primitives.
//!
//! Used across the Main Menu, Options Screen, Save Select Screen, and Pause Menu so macOS and
//! Android share one cohesive obsidian-navy glass, Saiyan gold, and Capsule Corp cyan visual
//! language with responsive safe margins and sub-millisecond software composition.

use std::sync::OnceLock;

use buus_formats::text::{Font, TextState, measure};

use crate::game_text::{ALIGN_CENTRE, ALIGN_LEFT, draw_ascii_in, fill_rect_in, put_pixel_in};

/// Right-alignment flag matching `text_draw` (`bits 0..=1 = 2`).
pub const ALIGN_RIGHT: u8 = 2;

/// Workspace package version displayed in menu footer badges.
pub const VERSION_BADGE: &str = concat!("v", env!("CARGO_PKG_VERSION"));

// ---- Obsidian-Navy Glass Surfaces ----
/// Primary translucent obsidian-navy glass fill (`#0A0E1AE6`).
pub const GLASS_BG: [u8; 4] = [10, 14, 26, 230];
/// Elevated obsidian header/footer glass (`#0C1224F0`).
pub const GLASS_HEADER: [u8; 4] = [12, 18, 36, 240];
/// Deep translucent panel interior (`#0E162EE0`).
pub const GLASS_CARD: [u8; 4] = [14, 22, 46, 224];
/// Idle interactive row fill (`#131D3AD8`).
pub const GLASS_ROW_IDLE: [u8; 4] = [19, 29, 58, 216];
/// Focused interactive row fill (`#1E2E5CEB`).
pub const GLASS_ROW_ACTIVE: [u8; 4] = [30, 46, 92, 235];
/// Drop-shadow tint beneath floating cards (`#02040A96`).
pub const SHADOW_SOFT: [u8; 4] = [2, 4, 10, 150];

// ---- Saiyan Gold Accents ----
/// Bright Saiyan gold highlight (`#FACC15`).
pub const GOLD_BRIGHT: [u8; 4] = [250, 204, 21, 255];
/// Primary Saiyan amber-gold (`#F59E0B`).
pub const GOLD_PRIMARY: [u8; 4] = [245, 158, 11, 255];
/// Deep warm gold bevel shadow (`#B45309`).
pub const GOLD_DEEP: [u8; 4] = [180, 83, 9, 255];
/// Warm cream-gold focused text (`#FEF3C7`).
pub const GOLD_CREAM: [u8; 4] = [254, 243, 199, 255];

// ---- Capsule Corp Cyan Secondary Accents ----
/// Capsule Corp cyan (`#38BDF8`).
pub const CYAN_BRIGHT: [u8; 4] = [56, 189, 248, 255];
/// Deep Capsule Corp cyan (`#0284C7`).
pub const CYAN_DEEP: [u8; 4] = [2, 132, 199, 255];
/// Soft ice-cyan subtitle / label tint (`#BAE6FD`).
pub const CYAN_SOFT: [u8; 4] = [186, 230, 253, 255];

// ---- Neutral Typography & Structural Borders ----
/// Crisp primary white (`#F8FAFC`).
pub const TEXT_PRIMARY: [u8; 4] = [248, 250, 252, 255];
/// Readable body cool-white (`#E2E8F0`).
pub const TEXT_BODY: [u8; 4] = [226, 232, 240, 255];
/// Muted secondary slate (`#94A3B8`).
pub const TEXT_MUTED: [u8; 4] = [148, 163, 184, 255];
/// Subtle slate card border (`#334155`).
pub const BORDER_SLATE: [u8; 4] = [51, 65, 85, 255];
/// Inner top specular bevel (`#475E8E`).
pub const BORDER_BEVEL_HI: [u8; 4] = [71, 94, 142, 255];
/// Divider hairline (`#283A63`).
pub const DIVIDER_LINE: [u8; 4] = [40, 58, 99, 255];
/// Inactive toggle pill background (`#1E293B`).
pub const SLATE_OFF_BG: [u8; 4] = [30, 41, 59, 255];
/// Active SFX emerald (`#34D399`).
pub const EMERALD_BRIGHT: [u8; 4] = [52, 211, 153, 255];
/// Active SFX deep emerald (`#10B981`).
pub const EMERALD_DEEP: [u8; 4] = [16, 185, 129, 255];
/// Danger / Delete accent (`#F87171`).
pub const CRIMSON_BRIGHT: [u8; 4] = [248, 113, 113, 255];
/// Deep crimson border (`#DC2626`).
pub const CRIMSON_DEEP: [u8; 4] = [220, 38, 38, 255];

/// Returns a responsive horizontal safe margin so content never clips on 16:9, 16:10, or 20:9.
#[must_use]
pub fn safe_margin_x(vw: i32) -> i32 {
    (vw * 4 / 100).clamp(12, 32)
}

/// Computes `(y_offset_to_cap_top, cap_height)` for a font when passed to `draw_ascii_in`.
#[must_use]
pub fn font_ink_metrics(font: &Font) -> (i32, i32) {
    if let Some(glyph) = font.glyph(u16::from(b'A')) {
        let mut min_row = 16i32;
        let mut max_row = -1i32;
        for &col in &glyph.columns {
            if col == 0 {
                continue;
            }
            let lo = col.trailing_zeros() as i32;
            let hi = (15 - col.leading_zeros()) as i32;
            min_row = min_row.min(lo);
            max_row = max_row.max(hi);
        }
        if min_row <= max_row {
            return (12 + min_row, max_row - min_row + 1);
        }
    }
    (18, 7)
}

/// Measures an ASCII string's width in pixels using `font`.
#[must_use]
pub fn measure_ascii(font: &Font, s: &str) -> i32 {
    let units: Vec<u16> = s.encode_utf16().collect();
    i32::try_from(measure(font, &units)).unwrap_or(i32::MAX)
}

/// Converts a game string table UTF-16 slice (stripping control codes) into clean trimmed ASCII/UTF-8.
#[must_use]
pub fn units_to_clean_string(units: &[u16]) -> String {
    let mut cleaned = Vec::with_capacity(units.len());
    let mut i = 0;
    while i < units.len() {
        let u = units[i];
        if u == 0 {
            break;
        }
        if u == 0x08 {
            i += 2;
            continue;
        }
        if u == 0x0A {
            cleaned.push(u16::from(b' '));
        } else {
            cleaned.push(u);
        }
        i += 1;
    }
    String::from_utf16_lossy(&cleaned).trim().to_string()
}

/// Draws ASCII text with its glyph cap top positioned at exact pixel row `top_y`.
#[allow(clippy::too_many_arguments)]
pub fn draw_at_top(
    frame: &mut [u8],
    vw: usize,
    vh: usize,
    font: &Font,
    label: &str,
    x: i32,
    top_y: i32,
    align: u8,
    rgba: [u8; 4],
) {
    let (top_offset, _) = font_ink_metrics(font);
    draw_ascii_in(frame, vw, vh, font, label, x, top_y - top_offset, align, rgba);
}

/// Draws ASCII text with a 1px drop shadow and cap top at `top_y`.
#[allow(clippy::too_many_arguments)]
pub fn draw_at_top_shadow(
    frame: &mut [u8],
    vw: usize,
    vh: usize,
    font: &Font,
    label: &str,
    x: i32,
    top_y: i32,
    align: u8,
    rgba: [u8; 4],
    shadow: [u8; 4],
) {
    draw_at_top(frame, vw, vh, font, label, x + 1, top_y + 1, align, shadow);
    draw_at_top(frame, vw, vh, font, label, x, top_y, align, rgba);
}

/// Draws ASCII text vertically centered inside `[box_y, box_y + box_h)`.
#[allow(clippy::too_many_arguments)]
pub fn draw_in_box(
    frame: &mut [u8],
    vw: usize,
    vh: usize,
    font: &Font,
    label: &str,
    x: i32,
    box_y: i32,
    box_h: i32,
    align: u8,
    rgba: [u8; 4],
) {
    let (top_offset, cap_h) = font_ink_metrics(font);
    let top_y = box_y + (box_h - cap_h) / 2;
    draw_ascii_in(frame, vw, vh, font, label, x, top_y - top_offset, align, rgba);
}

/// Draws ASCII text vertically centered inside `[box_y, box_y + box_h)` with a 1px drop shadow.
#[allow(clippy::too_many_arguments)]
pub fn draw_in_box_shadow(
    frame: &mut [u8],
    vw: usize,
    vh: usize,
    font: &Font,
    label: &str,
    x: i32,
    box_y: i32,
    box_h: i32,
    align: u8,
    rgba: [u8; 4],
) {
    draw_in_box(
        frame,
        vw,
        vh,
        font,
        label,
        x + 1,
        box_y + 1,
        box_h,
        align,
        [4, 6, 14, 255],
    );
    draw_in_box(frame, vw, vh, font, label, x, box_y, box_h, align, rgba);
}

/// Draws UTF-16 string-table units vertically centered inside `[box_y, box_y + box_h)`.
#[allow(clippy::too_many_arguments)]
pub fn draw_units_in_box(
    frame: &mut [u8],
    vw: usize,
    vh: usize,
    font: &Font,
    units: &[u16],
    x: i32,
    box_y: i32,
    box_h: i32,
    align: u8,
    rgba: [u8; 4],
) {
    let (top_offset, cap_h) = font_ink_metrics(font);
    let top_y = box_y + (box_h - cap_h) / 2;
    let mut state = TextState::new(
        font,
        [
            0,
            0,
            i32::try_from(vw).unwrap_or(0),
            i32::try_from(vh).unwrap_or(0),
        ],
        x,
        top_y - top_offset,
    );
    state.flags = align;
    state.colour = 1;
    let glyphs = state.layout(units);
    let pixels = frame.as_chunks_mut::<4>().0;
    let w_i32 = i32::try_from(vw).unwrap_or(0);
    let h_i32 = i32::try_from(vh).unwrap_or(0);
    for placed in &glyphs {
        let Some(glyph) = font.glyph(placed.code) else {
            continue;
        };
        for (col_idx, &col_bits) in glyph.columns.iter().enumerate() {
            if col_bits == 0 {
                continue;
            }
            let px = placed.x + i32::try_from(col_idx).unwrap_or(0);
            if px < 0 || px >= w_i32 {
                continue;
            }
            let x_usize = px as usize;
            let mut bits = col_bits;
            while bits != 0 {
                let row = bits.trailing_zeros();
                bits &= bits - 1;
                let py = placed.y + row as i32;
                if py >= 0 && py < h_i32 {
                    let idx = (py as usize) * vw + x_usize;
                    if let Some(slot) = pixels.get_mut(idx) {
                        *slot = rgba;
                    }
                }
            }
        }
    }
}

/// Alpha-blends a rectangle into `frame` using fast integer premultiplied-style blending.
#[allow(clippy::too_many_arguments)]
pub fn blend_rect_in(
    frame: &mut [u8],
    vw: usize,
    vh: usize,
    x: i32,
    y: i32,
    rect_w: i32,
    rect_h: i32,
    rgba: [u8; 4],
) {
    if rect_w <= 0 || rect_h <= 0 || vw == 0 || vh == 0 || rgba[3] == 0 {
        return;
    }
    if rgba[3] == 255 {
        fill_rect_in(frame, vw, vh, x, y, rect_w, rect_h, rgba);
        return;
    }
    let x0 = x.max(0) as usize;
    let y0 = y.max(0) as usize;
    let x1 = x.saturating_add(rect_w).max(0).min(vw as i32) as usize;
    let y1 = y.saturating_add(rect_h).max(0).min(vh as i32) as usize;
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let a = u16::from(rgba[3]);
    let inv = 255 - a;
    let sr = u16::from(rgba[0]) * a;
    let sg = u16::from(rgba[1]) * a;
    let sb = u16::from(rgba[2]) * a;
    let pixels = frame.as_chunks_mut::<4>().0;
    for row in y0..y1 {
        let start = row * vw + x0;
        let end = row * vw + x1;
        if let Some(slice) = pixels.get_mut(start..end) {
            for px in slice.iter_mut() {
                px[0] = ((sr + u16::from(px[0]) * inv) >> 8) as u8;
                px[1] = ((sg + u16::from(px[1]) * inv) >> 8) as u8;
                px[2] = ((sb + u16::from(px[2]) * inv) >> 8) as u8;
                px[3] = 255;
            }
        }
    }
}

/// Draws a smooth opaque vertical linear gradient rectangle into `frame`.
#[allow(clippy::too_many_arguments)]
pub fn fill_vgrad_in(
    frame: &mut [u8],
    vw: usize,
    vh: usize,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    top: [u8; 3],
    bot: [u8; 3],
) {
    if w <= 0 || h <= 0 {
        return;
    }
    let denom = (h - 1).max(1);
    for row in 0..h {
        let r = top[0] as i32 + (bot[0] as i32 - top[0] as i32) * row / denom;
        let g = top[1] as i32 + (bot[1] as i32 - top[1] as i32) * row / denom;
        let b = top[2] as i32 + (bot[2] as i32 - top[2] as i32) * row / denom;
        fill_rect_in(
            frame,
            vw,
            vh,
            x,
            y + row,
            w,
            1,
            [
                r.clamp(0, 255) as u8,
                g.clamp(0, 255) as u8,
                b.clamp(0, 255) as u8,
                255,
            ],
        );
    }
}

/// Draws a translucent vertical gradient glass fill into `frame`.
#[allow(clippy::too_many_arguments)]
pub fn blend_vgrad_in(
    frame: &mut [u8],
    vw: usize,
    vh: usize,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    top: [u8; 3],
    bot: [u8; 3],
    alpha: u8,
) {
    if w <= 0 || h <= 0 || alpha == 0 {
        return;
    }
    let denom = (h - 1).max(1);
    for row in 0..h {
        let r = top[0] as i32 + (bot[0] as i32 - top[0] as i32) * row / denom;
        let g = top[1] as i32 + (bot[1] as i32 - top[1] as i32) * row / denom;
        let b = top[2] as i32 + (bot[2] as i32 - top[2] as i32) * row / denom;
        blend_rect_in(
            frame,
            vw,
            vh,
            x,
            y + row,
            w,
            1,
            [
                r.clamp(0, 255) as u8,
                g.clamp(0, 255) as u8,
                b.clamp(0, 255) as u8,
                alpha,
            ],
        );
    }
}

/// Draws a premium translucent obsidian-navy glass card with 2px drop shadow, 2px beveled border,
/// top specular sheen, and subtle Capsule Corp corner accent ticks.
#[allow(clippy::too_many_arguments)]
pub fn draw_glass_card(
    frame: &mut [u8],
    vw: usize,
    vh: usize,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    border: [u8; 4],
    corner_accent: [u8; 4],
) {
    if w < 6 || h < 6 {
        return;
    }
    // Soft drop shadow for floating depth
    blend_rect_in(frame, vw, vh, x + 2, y + 3, w, h, SHADOW_SOFT);
    // Translucent obsidian-navy vertical glass body (#0A0E1AE6 -> #070B16EA)
    blend_vgrad_in(frame, vw, vh, x + 2, y + 2, w - 4, h - 4, [15, 22, 42], [8, 12, 24], 232);
    // Outer 1px crisp border
    fill_rect_in(frame, vw, vh, x, y, w, 1, border);
    fill_rect_in(frame, vw, vh, x, y + h - 1, w, 1, border);
    fill_rect_in(frame, vw, vh, x, y, 1, h, border);
    fill_rect_in(frame, vw, vh, x + w - 1, y, 1, h, border);
    // Inner 1px beveled sheen (bright top/left, deep bottom/right)
    fill_rect_in(frame, vw, vh, x + 1, y + 1, w - 2, 1, BORDER_BEVEL_HI);
    fill_rect_in(frame, vw, vh, x + 1, y + 1, 1, h - 2, [44, 62, 104, 255]);
    fill_rect_in(frame, vw, vh, x + 1, y + h - 2, w - 2, 1, [6, 9, 18, 255]);
    fill_rect_in(frame, vw, vh, x + w - 2, y + 1, 1, h - 2, [6, 9, 18, 255]);
    // Crisp 4px corner accent brackets
    let tick = 5.min(w / 4).min(h / 4);
    fill_rect_in(frame, vw, vh, x, y, tick, 1, corner_accent);
    fill_rect_in(frame, vw, vh, x, y, 1, tick, corner_accent);
    fill_rect_in(frame, vw, vh, x + w - tick, y, tick, 1, corner_accent);
    fill_rect_in(frame, vw, vh, x + w - 1, y, 1, tick, corner_accent);
    fill_rect_in(frame, vw, vh, x, y + h - 1, tick, 1, corner_accent);
    fill_rect_in(frame, vw, vh, x, y + h - tick, 1, tick, corner_accent);
    fill_rect_in(frame, vw, vh, x + w - tick, y + h - 1, tick, 1, corner_accent);
    fill_rect_in(frame, vw, vh, x + w - 1, y + h - tick, 1, tick, corner_accent);
}

/// Draws a glowing Saiyan-gold active selection pill with beveled border, left energy bar, and
/// crisp right-pointing `▸` indicator.
#[allow(clippy::too_many_arguments)]
pub fn draw_selected_pill(
    frame: &mut [u8],
    vw: usize,
    vh: usize,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    show_pointer: bool,
) {
    if w < 8 || h < 8 {
        return;
    }
    // Subtle outer drop shadow
    blend_rect_in(frame, vw, vh, x + 1, y + 2, w, h, [2, 4, 10, 120]);
    // Outer Saiyan gold 1px border
    fill_rect_in(frame, vw, vh, x, y, w, h, GOLD_BRIGHT);
    // Warm obsidian-to-amber-navy inner gradient (high contrast for gold/cream text!)
    fill_vgrad_in(
        frame,
        vw,
        vh,
        x + 1,
        y + 1,
        w - 2,
        h - 2,
        [44, 54, 96],
        [24, 30, 58],
    );
    // Subtle warm gold top sheen + bottom amber rim
    blend_rect_in(frame, vw, vh, x + 1, y + 1, w - 2, 2, [250, 204, 21, 52]);
    fill_rect_in(frame, vw, vh, x + 1, y + h - 2, w - 2, 1, GOLD_DEEP);
    // Solid 3px glowing Saiyan gold left bar
    fill_rect_in(frame, vw, vh, x + 2, y + 2, 3, h - 4, GOLD_PRIMARY);
    fill_rect_in(frame, vw, vh, x + 2, y + 2, 1, h - 4, GOLD_BRIGHT);

    if show_pointer {
        draw_pointer_arrow(frame, vw, vh, x + 9, y + h / 2, GOLD_BRIGHT);
    }
}

/// Draws an idle interactive menu/option row pill.
#[allow(clippy::too_many_arguments)]
pub fn draw_idle_row(
    frame: &mut [u8],
    vw: usize,
    vh: usize,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
) {
    if w < 4 || h < 4 {
        return;
    }
    blend_rect_in(frame, vw, vh, x, y, w, h, GLASS_ROW_IDLE);
    fill_rect_in(frame, vw, vh, x, y, w, 1, BORDER_SLATE);
    fill_rect_in(frame, vw, vh, x, y + h - 1, w, 1, [24, 34, 60, 255]);
    fill_rect_in(frame, vw, vh, x, y, 1, h, BORDER_SLATE);
    fill_rect_in(frame, vw, vh, x + w - 1, y, 1, h, BORDER_SLATE);
}

/// Draws a crisp 7px-tall right-pointing triangle (`▸`) centered vertically at `cy`.
pub fn draw_pointer_arrow(
    frame: &mut [u8],
    vw: usize,
    vh: usize,
    x: i32,
    cy: i32,
    rgba: [u8; 4],
) {
    for row in 0..7i32 {
        let span = 4 - (row - 3).abs();
        for col in 0..span {
            put_pixel_in(frame, vw, vh, x + col + 1, cy - 3 + row + 1, [8, 10, 20, 255]);
            put_pixel_in(frame, vw, vh, x + col, cy - 3 + row, rgba);
        }
    }
}

/// Draws a segmented Capsule Corp pip bar (e.g. volume / text speed) with crisp gaps and sheen.
#[allow(clippy::too_many_arguments)]
pub fn draw_segmented_pips(
    frame: &mut [u8],
    vw: usize,
    vh: usize,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    segments: u8,
    filled: u8,
    fill_col: [u8; 4],
    highlight_col: [u8; 4],
    focused: bool,
) {
    let seg_count = i32::from(segments.max(1));
    let gap = 2;
    let seg_w = ((w - gap * (seg_count - 1)) / seg_count).max(3);
    // Subtle recessed track backing
    let track_w = seg_count * seg_w + (seg_count - 1) * gap;
    fill_rect_in(
        frame,
        vw,
        vh,
        x - 2,
        y - 2,
        track_w + 4,
        h + 4,
        if focused {
            [18, 28, 56, 255]
        } else {
            [11, 16, 32, 255]
        },
    );
    for idx in 0..seg_count {
        let sx = x + idx * (seg_w + gap);
        let lit = idx < i32::from(filled);
        if lit {
            fill_rect_in(frame, vw, vh, sx, y, seg_w, h, fill_col);
            fill_rect_in(frame, vw, vh, sx, y, seg_w, 2.min(h), highlight_col);
        } else {
            fill_rect_in(frame, vw, vh, sx, y, seg_w, h, [24, 34, 58, 255]);
            fill_rect_in(frame, vw, vh, sx, y + h - 1, seg_w, 1, [38, 52, 86, 255]);
        }
    }
}

/// Draws a Capsule Corp toggle pill (`ON` in cyan / `OFF` in slate).
#[allow(clippy::too_many_arguments)]
pub fn draw_toggle_pill(
    frame: &mut [u8],
    vw: usize,
    vh: usize,
    font: &Font,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    on: bool,
    on_label: &str,
    off_label: &str,
) {
    let (border, bg, fg, label) = if on {
        (CYAN_BRIGHT, [12, 62, 98, 255], CYAN_SOFT, on_label)
    } else {
        (BORDER_SLATE, SLATE_OFF_BG, TEXT_MUTED, off_label)
    };
    fill_rect_in(frame, vw, vh, x, y, w, h, border);
    fill_rect_in(frame, vw, vh, x + 1, y + 1, (w - 2).max(0), (h - 2).max(0), bg);
    if on {
        fill_rect_in(frame, vw, vh, x + 2, y + 1, (w - 4).max(0), 1, CYAN_BRIGHT);
    }
    draw_in_box(frame, vw, vh, font, label, x + w / 2, y, h, ALIGN_CENTRE, fg);
}

/// Draws the bottom translucent control-hint + version footer bar.
#[allow(clippy::too_many_arguments)]
pub fn draw_footer_bar(
    frame: &mut [u8],
    vw: usize,
    vh: usize,
    font: &Font,
    hint: &str,
    badge: &str,
) {
    let w = i32::try_from(vw).unwrap_or(426);
    let h = i32::try_from(vh).unwrap_or(240);
    let bar_h = 20;
    let y0 = h - bar_h;
    let margin = safe_margin_x(w);
    blend_rect_in(frame, vw, vh, 0, y0, w, bar_h, GLASS_HEADER);
    fill_rect_in(frame, vw, vh, 0, y0, w, 1, DIVIDER_LINE);
    fill_rect_in(frame, vw, vh, margin, y0, 48, 1, GOLD_PRIMARY);
    fill_rect_in(frame, vw, vh, w - margin - 48, y0, 48, 1, CYAN_BRIGHT);

    draw_in_box(
        frame,
        vw,
        vh,
        font,
        hint,
        margin,
        y0 + 1,
        bar_h - 1,
        ALIGN_LEFT,
        TEXT_MUTED,
    );

    if !badge.is_empty() {
        let badge_w = (measure_ascii(font, badge) + 10).max(38);
        let bx = w - margin - badge_w;
        let by = y0 + 3;
        let bh = bar_h - 6;
        fill_rect_in(frame, vw, vh, bx, by, badge_w, bh, CYAN_DEEP);
        fill_rect_in(
            frame,
            vw,
            vh,
            bx + 1,
            by + 1,
            badge_w - 2,
            bh - 2,
            [10, 26, 48, 255],
        );
        draw_in_box(
            frame,
            vw,
            vh,
            font,
            badge,
            bx + badge_w / 2,
            by,
            bh,
            ALIGN_CENTRE,
            CYAN_SOFT,
        );
    }
}

/// Pre-baked procedural 426x240 Capsule Corp / Saiyan Twilight backdrop (zero per-frame trig).
fn procedural_backdrop_426x240() -> &'static [u8] {
    static PROCEDURAL: OnceLock<Vec<u8>> = OnceLock::new();
    PROCEDURAL.get_or_init(|| build_procedural_backdrop(426, 240))
}

/// Builds a rich obsidian-twilight backdrop with subtle Saiyan gold horizon aura and Capsule Corp
/// perspective grid lines — zero flat gray!
#[must_use]
pub fn build_procedural_backdrop(vw: usize, vh: usize) -> Vec<u8> {
    let mut buf = vec![0u8; vw * vh * 4];
    let w_f = vw.max(1) as f32;
    let h_f = vh.max(1) as f32;
    let cx = w_f * 0.5;
    let cy = h_f * 0.34;
    for y in 0..vh {
        let yf = y as f32 / h_f;
        // Deep midnight sapphire to obsidian navy vertical gradient
        let base_r = 7.0 + (1.0 - yf) * 9.0 + yf * 3.0;
        let base_g = 11.0 + (1.0 - yf) * 14.0 + yf * 4.0;
        let base_b = 24.0 + (1.0 - yf) * 28.0 + yf * 8.0;
        let row_start = y * vw * 4;
        let dy = (y as f32 - cy) / (h_f * 0.45);
        for x in 0..vw {
            let dx = (x as f32 - cx) / (w_f * 0.42);
            let dist2 = dx * dx + dy * dy;
            // Subtle warm Saiyan gold/cyan radial ki glow behind the top emblem
            let glow = (1.0 - dist2 * 0.65).clamp(0.0, 1.0);
            let glow2 = glow * glow;
            let mut r = base_r + glow2 * 34.0;
            let mut g = base_g + glow2 * 26.0;
            let mut b = base_b + glow2 * 30.0;

            // Subtle Capsule Corp tech grid every 24px (very faint, atmospheric)
            if y % 24 == 0 || x % 24 == 0 {
                r += 3.0;
                g += 6.0;
                b += 11.0;
            }
            // Subtle vignette toward left/right edges
            let edge = ((x as f32 - cx).abs() / cx).clamp(0.0, 1.0);
            let vig = 1.0 - edge * edge * 0.32;
            let idx = row_start + x * 4;
            buf[idx] = (r * vig).clamp(0.0, 255.0) as u8;
            buf[idx + 1] = (g * vig).clamp(0.0, 255.0) as u8;
            buf[idx + 2] = (b * vig).clamp(0.0, 255.0) as u8;
            buf[idx + 3] = 255;
        }
    }
    buf
}

/// Returns a fresh `vw x vh` RGBA frame initialized from `custom_bg` (if dimensions match) or the
/// rich Capsule Corp obsidian-twilight backdrop.
#[must_use]
pub fn init_widescreen_backdrop(vw: usize, vh: usize, custom_bg: Option<&[u8]>) -> Vec<u8> {
    if vw == 426 && vh == 240 {
        if let Some(bg) = custom_bg
            && bg.len() == vw * vh * 4
        {
            return bg.to_vec();
        }
        return procedural_backdrop_426x240().to_vec();
    }
    build_procedural_backdrop(vw, vh)
}
