//! The compact Wide-style performance bar: a two-row translucent top-bar pill painted from
//! Mothercore's live telemetry. Row 1 keeps the primary FPS/frame/GPU/VRAM/PSO bar; Row 2 is a
//! smaller sub-row with resolution/HDR, RT, upscaler and PSO readouts. Hand-written in Rust for
//! Mothercore; layout is inspired only by the general shape of compact game-overlay bars.

use super::canvas::{Align, Canvas, Face};
use super::medium::{MediumSnapshot, resolution_text};

const BG: [u8; 3] = [8, 12, 18];
const WHITE: [u8; 3] = [255, 255, 255];
const CYAN: [u8; 3] = [125, 211, 252];
const TEXT: [u8; 3] = [230, 237, 243];
const LABEL: [u8; 3] = [125, 141, 163];
const DIM: [u8; 3] = [100, 116, 139];
const AMBER: [u8; 3] = [251, 191, 36];
const GREEN: [u8; 3] = [52, 211, 153];
const PURPLE: [u8; 3] = [196, 181, 253];
const SUBTLE: [u8; 3] = [138, 166, 184];

fn short_name(s: &str, max: usize) -> String {
    let clean = s
        .replace("NVIDIA GeForce ", "")
        .replace("AMD Radeon ", "")
        .replace("AMD ", "")
        .replace("Intel(R) ", "")
        .replace("(TM)", "")
        .replace("(R)", "")
        .trim()
        .to_owned();
    if clean.chars().count() > max {
        clean.chars().take(max).collect()
    } else {
        clean
    }
}

fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn label_and_value(
    c: &mut Canvas,
    k: f32,
    x: &mut f32,
    label: &str,
    value: &str,
    value_size: f32,
    value_weight: i32,
    value_colour: [u8; 3],
    value_y: f32,
) {
    let label_size = 9.0 * k;
    c.text(*x, 17.0 * k, label_size, 600, LABEL, 0.95, Align::Left, label);
    *x += c.measure(label_size, 600, label) + 4.0 * k;
    c.text(*x, value_y, value_size * k, value_weight, value_colour, 1.0, Align::Left, value);
    *x += c.measure(value_size * k, value_weight, value);
}

/// Local VRAM used against the card's physical memory (falling back to the
/// DXGI local budget only when physical size is unavailable).
fn vram_text(s: &MediumSnapshot) -> String {
    if s.vram_physical_gb > 0.1 {
        format!("{:.1} / {:.1} GB", s.vram_used_gb.max(0.0), s.vram_physical_gb)
    } else if s.vram_budget_gb > 0.1 {
        format!("{:.1} / {:.1} GB", s.vram_used_gb.max(0.0), s.vram_budget_gb)
    } else {
        format!("{:.1} GB", s.vram_used_gb.max(0.0))
    }
}

/// Paints the compact Wide-style bar. Returns the canvas (width and height scaled by the output
/// height and the overlay scale) for [`super::show_wide`] to blend over the output.
pub(crate) fn paint(s: &MediumSnapshot) -> Canvas {
    let scale = crate::overlay::panels::scale();
    let k = (s.height as f32 / 1080.0).clamp(0.65, 2.2) * scale;
    let mut probe = Canvas::new(8, 8);
    probe.face = Face::Mono;
    probe.k = k;
    let measure = |size: f32, weight: i32, text: &str| probe.measure(size * k, weight, text);

    let pad = 12.0 * k;
    let gap = 10.0 * k;
    let bar_h = 44.0 * k;
    let row2_h = 18.0 * k;

    let fps_val = if s.counted { format!("{:.0}", s.fps.max(0.0)) } else { "--".to_owned() };
    let low_val = if s.counted && s.low1_fps > 0.0 { format!("{:.0}", s.low1_fps) } else { "--".to_owned() };
    let ms_val = if s.counted {
        if s.frame_ms < 99.95 {
            format!("{:.1}", s.frame_ms.max(0.0))
        } else {
            format!("{:.0}", s.frame_ms.max(0.0))
        }
    } else {
        "--".to_owned()
    };
    let compiling = s.pso_being_made > 0 || s.pso_active > 0;
    let pso_val = if compiling {
        format!("{} · {} active", thousands(s.pso_being_made), s.pso_active)
    } else {
        "0 active".to_owned()
    };
    let status_text = if compiling {
        "PSO Compiling"
    } else if s.stable {
        "Optimal"
    } else {
        "Active"
    };
    let series_text = if s.profile_label.is_empty() { if s.series_s { "SERIES S" } else { "SERIES X" }.to_owned() } else { s.profile_label.clone() };
    let res_text = if s.output_w > 0 {
        resolution_text(s.output_w, s.output_h, s.render_w, s.render_h, s.hdr)
    } else {
        "--".to_owned()
    };
    let rt_text = if s.rt_on { "RT: ON" } else { "RT: OFF" };
    let up_name = s.upscaler.to_ascii_uppercase();
    let up_text = if up_name.contains("DLSS") {
        "DLSS: ON".to_owned()
    } else if up_name.contains("FSR") {
        "FSR: ON".to_owned()
    } else if up_name.contains("DITTO") {
        "FidelityFX Direct: ON".to_owned()
    } else {
        "Upscaler: OFF".to_owned()
    };
    let pso_row2 = if compiling {
        format!("PSO {} · {} active", thousands(s.pso_being_made), s.pso_active)
    } else {
        "PSO 0 active".to_owned()
    };
    let budget_row2 = if s.vram_budget_gb > 0.1 {
        format!(" · local budget {:.1} GB", s.vram_budget_gb)
    } else {
        String::new()
    };
    let row2_text = format!("{res_text} · {rt_text} · {up_text} · {pso_row2}{budget_row2}");
    let gpu_pct = s.gpu_pct.unwrap_or(0.0).clamp(0.0, 100.0);
    let gpu_name = if !crate::overlay::perf::hw_line_enabled() || s.gpu_name.is_empty() { String::new() } else { short_name(&s.gpu_name, 14) };
    let gpu_val = match (gpu_name.is_empty(), s.gpu_pct.is_some()) {
        (true, true) => format!("{gpu_pct:.0}%"),
        (true, false) => "-".to_owned(),
        (false, true) => format!("{gpu_name} · {gpu_pct:.0}%"),
        (false, false) => gpu_name,
    };
    let vram_val = vram_text(s);

    // Widths of every piece, measured in the monospace face.
    let brand_w = measure(10.5, 700, "MOTHERCORE");
    let fps_w = measure(9.0, 600, "FPS") + 4.0 * k + measure(15.0, 700, &fps_val);
    let low_w = measure(9.0, 600, "1% LOW") + 4.0 * k + measure(12.0, 700, &low_val);
    let frame_w = measure(9.0, 600, "FRAME") + 4.0 * k + measure(12.0, 700, &ms_val) + 2.0 * k + measure(9.0, 600, "ms");
    let graph_w = 138.0 * k;
    let graph_h = 24.0 * k;
    let badge_w = measure(9.5, 700, &series_text) + 14.0 * k;
    let badge_h = 20.0 * k;
    let row2_w = measure(8.8, 600, &row2_text) + 2.0 * pad;
    let gpu_w = measure(9.0, 600, "GPU") + 4.0 * k + measure(10.5, 600, &gpu_val);
    let vram_w = measure(9.0, 600, "VRAM") + 4.0 * k + measure(10.5, 600, &vram_val);
    let pso_w = measure(9.0, 600, "PSO") + 4.0 * k + measure(10.5, 600, &pso_val);
    let status_w = measure(9.5, 700, status_text) + 14.0 * k + if compiling { 10.0 * k } else { 0.0 };

    let div = 1.0;
    let mut total = pad + brand_w + gap + div + gap;
    total += fps_w + gap + low_w + gap + frame_w + gap + graph_w + gap + div + gap;
    total += badge_w + gap + gpu_w + gap + vram_w + gap + div + gap;
    total += pso_w + gap + status_w + pad;

    let cw = total.max(row2_w).ceil().max(8.0) as u32;
    let total_h = bar_h + row2_h;
    let ch = total_h.ceil().max(8.0) as u32;
    let mut c = Canvas::new(cw, ch);
    c.face = Face::Mono;
    c.k = k;
    let op = crate::overlay::panels::opacity();
    c.fill_round_rect(1.0, 1.0, cw as f32 - 2.0, ch as f32 - 2.0, 8.0 * k, super::card_colour(BG), op);
    c.accent(10.0 * k, 1.5 * k, (2.5 * k).max(2.0));
    c.stroke_round_rect(1.0, 1.0, cw as f32 - 2.0, ch as f32 - 2.0, 8.0 * k, (1.0 * k).max(1.0), WHITE, 0.13);

    let mut x = pad;
    // Brand: wordmark only (no logo).
    c.text(x, 16.0 * k, 10.5 * k, 700, [56, 232, 255], 0.95, Align::Left, "MOTHERCORE");
    x += brand_w;

    // Divider.
    x += gap;
    c.fill_rect(x, 11.0 * k, div, bar_h - 22.0 * k, WHITE, 0.13);
    x += div + gap;

    // Frame metrics.
    label_and_value(&mut c, k, &mut x, "FPS", &fps_val, 15.0, 700, CYAN, 11.0 * k);
    x += gap;
    label_and_value(&mut c, k, &mut x, "1% LOW", &low_val, 12.0, 700, TEXT, 14.0 * k);
    x += gap;
    c.text(x, 17.0 * k, 9.0 * k, 600, LABEL, 0.95, Align::Left, "FRAME");
    x += measure(9.0, 600, "FRAME") + 4.0 * k;
    c.text(x, 14.0 * k, 12.0 * k, 700, AMBER, 1.0, Align::Left, &ms_val);
    x += measure(12.0, 700, &ms_val) + 2.0 * k;
    c.text(x, 17.0 * k, 9.0 * k, 600, LABEL, 0.95, Align::Left, "ms");
    x += measure(9.0, 600, "ms") + gap;

    // Rolling frame-time sparkline (the last 56 frames).
    let gy = (bar_h - graph_h) / 2.0;
    c.fill_round_rect(x, gy, graph_w, graph_h, 3.0 * k, WHITE, 0.045);
    if s.times.len() >= 2 {
        let frame_ms = s.frame_ms as f32;
        let max_ms = s
            .times
            .iter()
            .copied()
            .fold((frame_ms * 1.22).max(1.0), f32::max);
        let n = s.times.len();
        let cols = graph_w.round().max(2.0) as usize;
        let bar_w = (graph_w / cols as f32).max(1.0);
        for col in 0..cols {
            let idx = (col * (n - 1)) / (cols - 1).max(1);
            let ms = s.times[idx];
            let frac = (ms / max_ms).clamp(0.08, 0.97);
            let bh = (graph_h * frac).max(1.0);
            let spike = ms > frame_ms * 1.6;
            let colour = if spike { AMBER } else { CYAN };
            c.fill_rect(x + col as f32 / cols as f32 * graph_w, gy + graph_h - bh, bar_w, bh, colour, if spike { 0.88 } else { 0.78 });
        }
    }
    x += graph_w + gap;
    c.fill_rect(x, 11.0 * k, div, bar_h - 22.0 * k, WHITE, 0.13);
    x += div + gap;

    // Profile badge (SERIES X / SERIES S / PS5 PRO / PERFORMANCE).
    let badge_col = if series_text.contains("PERFORMANCE") {
        AMBER
    } else if s.series_s || series_text.contains("PS5") {
        PURPLE
    } else {
        CYAN
    };
    let badge_top = (bar_h - badge_h) / 2.0;
    c.fill_round_rect(x, badge_top, badge_w, badge_h, 4.0 * k, badge_col, 0.09);
    c.stroke_round_rect(x, badge_top, badge_w, badge_h, 4.0 * k, (1.0 * k).max(1.0), badge_col, 0.36);
    c.text(x + 7.0 * k, badge_top + 4.5 * k, 9.5 * k, 700, badge_col, 1.0, Align::Left, &series_text);
    x += badge_w + gap;

    // GPU and VRAM.
    label_and_value(&mut c, k, &mut x, "GPU", &gpu_val, 10.5, 600, TEXT, 15.0 * k);
    x += gap;
    label_and_value(&mut c, k, &mut x, "VRAM", &vram_val, 10.5, 600, TEXT, 15.0 * k);
    x += gap;
    c.fill_rect(x, 11.0 * k, div, bar_h - 22.0 * k, WHITE, 0.13);
    x += div + gap;

    // PSO compilation count and the plain-English status pill.
    let pso_col = if compiling { AMBER } else { DIM };
    label_and_value(&mut c, k, &mut x, "PSO", &pso_val, 10.5, 600, pso_col, 15.0 * k);
    x += gap;
    let status_col = if compiling {
        AMBER
    } else if s.stable {
        GREEN
    } else {
        CYAN
    };
    c.fill_round_rect(x, badge_top, status_w, badge_h, 4.0 * k, status_col, if compiling { 0.12 } else { 0.09 });
    c.stroke_round_rect(x, badge_top, status_w, badge_h, 4.0 * k, (1.0 * k).max(1.0), status_col, if compiling { 0.46 } else { 0.36 });
    let mut tx = x + 7.0 * k;
    if compiling {
        c.fill_round_rect(tx, badge_top + 7.5 * k, 5.0 * k, 5.0 * k, 2.5 * k, AMBER, 0.95);
        tx += 10.0 * k;
    }
    c.text(tx, badge_top + 4.5 * k, 9.5 * k, 700, status_col, 1.0, Align::Left, status_text);
    let _ = status_w;

    // Row 2: smaller extra telemetry sub-row inside the same pill container.
    c.fill_rect(pad, bar_h, cw as f32 - 2.0 * pad, (1.0 * k).max(1.0), WHITE, 0.08);
    c.text(pad, bar_h + 3.5 * k, 8.8 * k, 600, SUBTLE, 0.95, Align::Left, &row2_text);

    c
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(compiling: bool) -> MediumSnapshot {
        MediumSnapshot {
            fps: if compiling { 28.0 } else { 60.0 },
            shown_fps: None,
            shown_estimated: false,
            fg_dropped: None,
            frame_ms: if compiling { 35.7 } else { 16.7 },
            low1_fps: if compiling { 9.0 } else { 54.0 },
            series_s: false,
            profile_label: "SERIES X".into(),
            upscaler: "DLSS".into(),
            pso_active: if compiling { 12 } else { 0 },
            pso_being_made: if compiling { 83_703 } else { 0 },
            stable: !compiling,
            counted: true,
            times: (0..64).map(|i| if compiling { 30.0 + (i % 7) as f32 * 2.5 } else { 16.2 + (i % 5) as f32 * 0.2 }).collect(),
            cpu_name: "AMD Ryzen 7 9800X3D".into(),
            cpu_pct: Some(38.0),
            cpu_mhz: Some(5200.0),
            gpu_name: "NVIDIA GeForce RTX 5070".into(),
            gpu_pct: Some(if compiling { 98.0 } else { 84.0 }),
            gpu_mhz: Some(2520.0),
            gpu_celsius: Some(61.0),
            ram_used_gb: 18.4,
            ram_total_gb: 32.0,
            vram_used_gb: if compiling { 9.8 } else { 8.4 },
            vram_budget_gb: 10.6,
            vram_physical_gb: 12.0,
            vram_textures_gb: 5.6,
            vram_geometry_gb: 2.2,
            vram_other_gb: 1.0,
            output_w: 2560,
            output_h: 1440,
            render_w: 0,
            render_h: 0,
            hdr: true,
            rt_on: true,
            dlss_on: true,
            antilag_on: false,
            height: 1440,
        }
    }

    #[test]
    fn vram_value_shows_local_usage_against_physical_memory() {
        let mut s = sample(false);
        assert_eq!(vram_text(&s), "8.4 / 12.0 GB");
        s.vram_physical_gb = 0.0;
        assert_eq!(vram_text(&s), "8.4 / 10.6 GB");
    }

    /// Both states paint, fit a compact bar, and the PSO Compiling status pill appears only when
    /// pipelines are actively being made.
    #[test]
    fn wide_bar_paints_compact_and_reacts_to_pso_state() {
        let idle = paint(&sample(false));
        let compiling = paint(&sample(true));
        assert!(idle.w > 500 && idle.w < 1500, "idle width {}", idle.w);
        assert!(idle.h >= 20 && idle.h <= 120, "height {}", idle.h);
        assert!(idle.px.iter().any(|&b| b != 0));
        assert!(compiling.px.iter().any(|&b| b != 0));
        assert!(compiling.w > idle.w, "compiling bar should be wider for the PSO count: {} vs {}", compiling.w, idle.w);
        if let Some(path) = std::env::var_os("MOTHERCORE_WIDE_PICTURE") {
            let c = &compiling;
            let mut out = format!("P6 {} {} 255\n", c.w, c.h).into_bytes();
            for p in c.px.chunks_exact(4) {
                let a = u32::from(p[3]);
                let mix = |o: u32, ch: u8| ((u32::from(ch) + o * (255 - a) / 255).min(255)) as u8;
                out.extend([mix(20, p[0]), mix(24, p[1]), mix(32, p[2])]);
            }
            std::fs::write(std::path::PathBuf::from(path), out).expect("wide picture written");
        }
    }
}
