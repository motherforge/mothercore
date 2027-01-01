//! Mothercore Abyssal Cyan minimal visual assets and custom painted controls.

use eframe::egui::{self, Align2, Color32, CornerRadius, FontFamily, FontId, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, pos2, vec2};

use crate::theme as t;

pub const ICON_W: usize = 32;
pub const ICON_H: usize = 32;

const ICON_RGBA: &[u8] = include_bytes!("../assets/logo_32.rgba");

/// `s` cut to fit `max_w` in `font`, with an ellipsis where it was cut.
pub fn fit_text(ui: &egui::Ui, s: &str, font: &FontId, max_w: f32) -> String {
    let width = |t: &str| ui.fonts_mut(|f| f.layout_no_wrap(t.to_owned(), font.clone(), Color32::WHITE).size().x);
    if width(s) <= max_w {
        return s.to_owned();
    }
    let mut kept: Vec<char> = s.chars().collect();
    while kept.pop().is_some() {
        let cut = format!("{}…", kept.iter().collect::<String>().trim_end());
        if width(&cut) <= max_w {
            return cut;
        }
    }
    "…".to_owned()
}

/// Embedded 32x32 Mothercore logo for the native window icon.
pub fn window_icon() -> egui::IconData {
    egui::IconData {
        rgba: ICON_RGBA.to_vec(),
        width: ICON_W as u32,
        height: ICON_H as u32,
    }
}

/// Minimal frosted-glass pill PLAY / END GAME button matching the Abyssal Cyan concept.
pub fn paint_play_pill(ui: &mut egui::Ui, rect: Rect, label: &str, ending: bool, enabled: bool, id_salt: &str) -> egui::Response {
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let resp = ui.interact(rect, ui.scope_id().with(id_salt), sense);
    let p = ui.painter();
    let rad = CornerRadius::same((rect.height() * 0.5) as u8);

    let (fill, stroke, text_col, circle_col, tri_col) = if !enabled {
        (
            t::alpha(t::field(), 170),
            Color32::from_rgba_unmultiplied(255, 255, 255, 24),
            t::dim(),
            t::off(),
            t::field_off(),
        )
    } else if ending {
        let fill = if resp.hovered() {
            t::alpha(t::accent(), 62)
        } else {
            t::alpha(t::accent(), 38)
        };
        (
            fill,
            t::alpha(t::accent(), 155),
            Color32::WHITE,
            t::accent(),
            Color32::WHITE,
        )
    } else {
        let fill = if resp.is_pointer_button_down_on() {
            t::alpha(t::cyan(), 72)
        } else if resp.hovered() {
            t::alpha(t::cyan(), 54)
        } else {
            t::alpha(t::cyan(), 34)
        };
        let stroke = if resp.hovered() {
            t::alpha(t::cyan_hover(), 165)
        } else {
            t::alpha(t::cyan_hover(), 95)
        };
        (fill, stroke, Color32::WHITE, Color32::WHITE, t::base())
    };

    p.rect_filled(rect, rad, fill);
    p.rect_stroke(rect, rad, Stroke::new(1.0, stroke), StrokeKind::Inside);

    let cy = rect.center().y;
    let font = FontId::new(12.5, FontFamily::Name("semibold".into()));
    let tracked = label.to_uppercase().chars().map(|ch| ch.to_string()).collect::<Vec<_>>().join(" ");
    let text_w = ui.fonts_mut(|f| f.layout_no_wrap(tracked.clone(), font.clone(), text_col).size().x);
    let content_w = 18.0 + 10.0 + text_w;
    let start_x = rect.center().x - content_w * 0.5;
    let icon_cx = start_x + 9.0;
    p.circle_filled(pos2(icon_cx, cy), 9.0, circle_col);

    if ending {
        p.rect_filled(Rect::from_center_size(pos2(icon_cx, cy), vec2(6.5, 6.5)), CornerRadius::same(1), tri_col);
    } else {
        let tri = vec![
            pos2(icon_cx - 2.2, cy - 4.0),
            pos2(icon_cx + 4.2, cy),
            pos2(icon_cx - 2.2, cy + 4.0),
        ];
        p.add(Shape::convex_polygon(tri, tri_col, Stroke::NONE));
    }

    p.text(pos2(icon_cx + 19.0, cy), Align2::LEFT_CENTER, tracked, font, text_col);

    resp
}

pub fn paint_pulse_dot(ui: &egui::Ui, center: Pos2, color: Color32, t: f64) {
    let p = ui.painter();
    let phase = ((t * 0.7) % 1.0) as f32;
    let ring_r = 3.5 + phase * 5.5;
    let alpha = ((1.0 - phase) * 95.0) as u8;
    p.circle_stroke(center, ring_r, Stroke::new(1.0, Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha)));
    p.circle_filled(center, 3.5, color);
}

/// Draws a sleek 2px animated divider line beneath the header.
pub fn paint_animated_stripe(ui: &egui::Ui, t: f64) {
    let rect = ui.max_rect();
    let p = ui.painter();
    p.rect_filled(rect, 0.0, t::card());
    let w = rect.width();
    if w <= 1.0 { return; }
    let frac = ((t * 0.18) % 1.0) as f32;
    let beam_w = (w * 0.24).max(110.0);
    let cx = rect.left() - beam_w * 0.5 + frac * (w + beam_w);
    for i in 0..8 {
        let f = i as f32 / 8.0;
        let hw = beam_w * 0.5 * (1.0 - f * 0.84);
        let alpha = (20.0 + f * 26.0) as u8;
        let seg = Rect::from_min_max(pos2((cx - hw).max(rect.left()), rect.top()), pos2((cx + hw).min(rect.right()), rect.bottom()));
        if seg.width() > 0.0 { p.rect_filled(seg, 0.0, t::alpha(t::cyan(), alpha)); }
    }
}
