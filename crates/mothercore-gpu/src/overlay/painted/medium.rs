//! The Mothercore System Performance HUD (F9 medium view): painted in Cyber-Glass style
//! with the Mothercore emblem, live FPS & frametime sparkline, CPU/GPU telemetry bars,
//! memory & VRAM breakdown, and active feature badges.

use super::canvas::{Align, Canvas, Face};
use super::paint::{O_CORAL, O_CYAN, O_LABEL, O_WHITE};

const LOGO_64: &[u8] = include_bytes!("logo_64.rgba");

const CARD_BG: [u8; 3] = [14, 21, 32];
const CARD_BORDER: [u8; 3] = [44, 64, 88];
const RULE_COL: [u8; 3] = [34, 50, 70];
const BAR_TRACK: [u8; 3] = [28, 40, 56];
const EMERALD: [u8; 3] = [52, 211, 153];
const AMBER: [u8; 3] = [251, 191, 36];
const BLUE: [u8; 3] = [59, 130, 246];
const PURPLE: [u8; 3] = [168, 85, 247];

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

#[derive(Clone)]
pub(crate) struct MediumSnapshot {
    pub fps: f64,
    /// Separate presented rate while frame generation actually outputs >1 frame
    /// per game frame (`None` when FG is off or SDK reports <= 1 frame).
    pub shown_fps: Option<f64>,
    /// Whether `shown_fps` is figured from a multiplier rather than counted.
    pub shown_estimated: bool,
    /// Generated frames dropped since the start, where the active path counts them.
    pub fg_dropped: Option<u64>,
    pub frame_ms: f64,
    /// The 1% low of the last minute's frames, in frames per second (0 before enough frames).
    pub low1_fps: f64,
    /// Whether the title is running as Xbox Series S (otherwise Series X).
    pub series_s: bool,
    /// Active profile badge text, e.g. `SERIES X`, `SERIES S`, `PS5 PRO`, `PERFORMANCE`.
    pub profile_label: String,
    /// Active upscaler as the performance panel names it (`DLSS`, `FSR 3.x`, `FidelityFX Direct`, or empty).
    pub upscaler: String,
    /// Host pipelines being made right now, and queued to be made (the `being_made` count).
    pub pso_active: u64,
    pub pso_being_made: u64,
    pub stable: bool,
    pub counted: bool,
    pub times: Vec<f32>,
    pub cpu_name: String,
    pub cpu_pct: Option<f32>,
    pub cpu_mhz: Option<f32>,
    pub gpu_name: String,
    pub gpu_pct: Option<f32>,
    pub gpu_mhz: Option<f32>,
    pub gpu_celsius: Option<f32>,
    pub ram_used_gb: f64,
    pub ram_total_gb: f64,
    /// Local DXGI segment CurrentUsage (does not include non-local shared memory).
    pub vram_used_gb: f64,
    /// Local DXGI segment Budget; can be below `vram_used_gb` because the
    /// system budget is a soft/evictable target, not physical VRAM.
    pub vram_budget_gb: f64,
    /// Adapter's physical DedicatedVideoMemory, 0 if unknown.
    pub vram_physical_gb: f64,
    pub vram_textures_gb: f64,
    pub vram_geometry_gb: f64,
    pub vram_other_gb: f64,
    pub output_w: u32,
    pub output_h: u32,
    /// Active internal render size, 0 when unavailable.
    pub render_w: u32,
    pub render_h: u32,
    pub hdr: bool,
    pub rt_on: bool,
    pub dlss_on: bool,
    pub antilag_on: bool,
    pub height: u32,
}

fn fmt_mhz(mhz: f32) -> String {
    if mhz >= 1000.0 {
        format!("{:.2} GHz", mhz / 1000.0)
    } else {
        format!("{mhz:.0} MHz")
    }
}

fn short_name(s: &str, max: usize) -> String {
    let clean = s
        .replace("NVIDIA GeForce ", "")
        .replace("AMD Radeon ", "")
        .replace("AMD ", "")
        .replace("Intel(R) ", "")
        .replace("(TM)", "")
        .replace("(R)", "")
        .replace("Processor", "")
        .trim()
        .to_owned();
    if clean.chars().count() > max {
        let cut: String = clean.chars().take(max).collect();
        cut.rsplit_once(' ').map_or_else(|| cut.trim_end().to_owned(), |(head, _)| head.to_owned())
    } else {
        clean
    }
}

/// The resolution and range shown by the HUD: the internal render size and
/// output size when they differ, else only the output size.
pub(crate) fn resolution_text(output_w: u32, output_h: u32, render_w: u32, render_h: u32, hdr: bool) -> String {
    let range = if hdr { "HDR10" } else { "SDR" };
    if render_w > 0 && render_h > 0 && (render_w != output_w || render_h != output_h) {
        format!("{render_w}x{render_h} -> {output_w}x{output_h} {range}")
    } else {
        format!("{output_w}x{output_h} {range}")
    }
}

pub(crate) fn paint(s: &MediumSnapshot) -> Canvas {
    let scale = crate::overlay::panels::scale();
    let k = (s.height as f32 / 1080.0).clamp(0.65, 2.2) * scale;
    let cw = (456.0 * k).round() as u32;
    let ch = (326.0 * k).round() as u32;
    let mut c = Canvas::new(cw, ch);
    c.face = Face::Mono;
    c.k = k;

    let pad = 20.0 * k;
    let inner_w = cw as f32 - 2.0 * pad;
    let right_x = cw as f32 - pad;
    let op = (0.92 * crate::overlay::panels::opacity()).clamp(0.25, 0.98);

    // 1. Cyber-Glass rounded card background, soft border and subtle top inner sheen
    c.fill_round_rect(1.0, 1.0, cw as f32 - 2.0, ch as f32 - 2.0, 12.0 * k, CARD_BG, op);
    c.fill_rect(14.0 * k, 1.8 * k, cw as f32 - 28.0 * k, (1.0 * k).max(1.0), O_WHITE, 0.08);
    c.stroke_round_rect(2.0 * k, 2.0 * k, cw as f32 - 4.0 * k, ch as f32 - 4.0 * k, 10.5 * k, (1.0 * k).max(1.0), O_WHITE, 0.055);
    c.stroke_round_rect(1.0, 1.0, cw as f32 - 2.0, ch as f32 - 2.0, 12.0 * k, (1.0 * k).max(1.0), CARD_BORDER, 0.70);

    // 2. Header: Mothercore Logo + Title + Subtitle
    let mut y = 16.0 * k;
    let logo_sz = 32.0 * k;
    c.blit_rgba(pad, y, logo_sz, LOGO_64, 64, 64);
    let tx = pad + logo_sz + 11.0 * k;
    c.text(tx, y + 1.0 * k, 15.0 * k, 700, O_CYAN, 1.0, Align::Left, concat!("MOTHERCORE ", env!("CARGO_PKG_VERSION")));
    c.text(tx, y + 18.0 * k, 9.5 * k, 400, O_LABEL, 0.9, Align::Left, "SYSTEM PERFORMANCE HUD");

    // Top-right: profile badge and the single concise overlay state indicator.
    let compiling = s.pso_being_made > 0 || s.pso_active > 0;
    let series_fallback = if s.series_s { "SERIES S" } else { "SERIES X" };
    let series_txt = if s.profile_label.is_empty() { series_fallback } else { s.profile_label.as_str() };
    let series_col = if series_txt.contains("PERFORMANCE") {
        AMBER
    } else if s.series_s || series_txt.contains("PS5") {
        PURPLE
    } else {
        O_CYAN
    };
    let idle = !s.counted || s.fps <= 0.0;
    let status_txt = if compiling {
        "PSO COMPILING"
    } else if idle {
        "IDLE"
    } else {
        "ACTIVE"
    };
    let status_col = if compiling {
        AMBER
    } else if idle {
        O_LABEL
    } else {
        O_CORAL
    };
    let badge_y = 22.0 * k;
    let badge_h = 18.0 * k;
    let mut bx = right_x;
    for (text, col) in [(status_txt, status_col), (series_txt, series_col)] {
        let tw = c.measure(9.0 * k, 600, text);
        let bw = tw + 14.0 * k;
        bx -= bw;
        c.fill_round_rect(bx, badge_y, bw, badge_h, 4.0 * k, col, 0.14);
        c.stroke_round_rect(bx, badge_y, bw, badge_h, 4.0 * k, 1.0, col, 0.42);
        c.text(bx + 7.0 * k, badge_y + 3.4 * k, 9.0 * k, 600, col, 1.0, Align::Left, text);
        bx -= 6.0 * k;
    }

    y += logo_sz + 10.0 * k;
    c.fill_rect(pad, y, inner_w, (1.0 * k).max(1.0), RULE_COL, 0.85);
    y += 6.0 * k;

    // 3. FPS + Frametime + Live Sparkline Graph
    let fps_str = if s.counted { format!("{:.0}", s.fps) } else { "--".to_owned() };
    let ms_str = if s.counted { format!("{:.1} ms", s.frame_ms) } else { "-- ms".to_owned() };
    let fps_w = c.text(pad, y - 4.0 * k, 42.0 * k, 700, O_CYAN, 1.0, Align::Left, &fps_str);
    let unit_x = pad + fps_w + 8.0 * k;
    let u_w = c.text(unit_x, y + 2.0 * k, 15.0 * k, 700, O_CYAN, 0.95, Align::Left, "FPS");

    // Only the FG presented-rate badge remains beside FPS; the active/compiling state lives in
    // the top-right header badge so it is never shown twice.
    if let (true, Some(shown)) = (s.counted, s.shown_fps) {
        let pill_txt = if s.shown_estimated { format!("({shown:.0} FG est.)") } else { format!("({shown:.0} FG)") };
        let pill_x = unit_x + u_w + 8.0 * k;
        let pill_w = c.measure(9.0 * k, 600, &pill_txt) + 14.0 * k;
        c.fill_round_rect(pill_x, y + 4.0 * k, pill_w, 16.0 * k, 4.0 * k, EMERALD, 0.14);
        c.stroke_round_rect(pill_x, y + 4.0 * k, pill_w, 16.0 * k, 4.0 * k, 1.0, EMERALD, 0.42);
        c.text(pill_x + 7.0 * k, y + 6.0 * k, 9.0 * k, 600, EMERALD, 1.0, Align::Left, &pill_txt);
    }

    c.text(unit_x, y + 23.0 * k, 15.0 * k, 700, O_CORAL, 1.0, Align::Left, &ms_str);
    let low_str = if s.counted && s.low1_fps > 0.0 {
        format!("1% LOW {:.0} FPS", s.low1_fps)
    } else {
        "1% LOW --".to_owned()
    };
    c.text(unit_x, y + 41.0 * k, 10.5 * k, 600, O_WHITE, 0.92, Align::Left, &low_str);

    // Sparkline on right half
    let gx = pad + inner_w * 0.50;
    let gw = right_x - gx;
    let gh = 42.0 * k;
    let gy = y + 2.0 * k;
    // Subtle dashed baseline
    let base_y = gy + gh * 0.5;
    let mut dx = 0.0;
    while dx < gw {
        c.fill_rect(gx + dx, base_y, (3.0 * k).min(gw - dx), (1.0 * k).max(1.0), RULE_COL, 0.78);
        dx += 6.0 * k;
    }
    if s.times.len() >= 2 {
        let max_ms = s.times.iter().copied().fold(33.3f32, f32::max);
        let n = s.times.len();
        let cols = gw.round().max(2.0) as usize;
        for col in 0..cols {
            let idx = (col * (n - 1)) / (cols - 1).max(1);
            let ms = s.times[idx];
            let frac = (ms / max_ms).clamp(0.05, 0.95);
            let py_top = gy + gh * (1.0 - frac);
            let px = gx + col as f32;
            // Soft area fill beneath curve
            let fill_h = (gy + gh - py_top).max(1.0);
            c.fill_rect(px, py_top, 1.0, fill_h, O_CYAN, 0.16);
            // Bright cyan top stroke
            c.fill_rect(px, py_top - 1.0, 1.5, (2.0 * k).max(1.5), O_CYAN, 0.95);
        }
    }

    y += 59.0 * k;
    c.fill_rect(pad, y, inner_w, (1.0 * k).max(1.0), RULE_COL, 0.65);
    y += 8.0 * k;

    // 4. CPU Row
    let cpu_label = if s.cpu_name.is_empty() { "CPU".to_owned() } else { short_name(&s.cpu_name, 22) };
    c.text(pad, y, 12.5 * k, 600, O_WHITE, 1.0, Align::Left, &cpu_label);
    let mut cpu_stats = Vec::new();
    if let Some(p) = s.cpu_pct {
        cpu_stats.push(format!("{p:.0}%"));
    }
    if let Some(m) = s.cpu_mhz {
        cpu_stats.push(fmt_mhz(m));
    }
    if !cpu_stats.is_empty() {
        c.text_right(right_x, y, 11.5 * k, 600, O_WHITE, 0.95, &cpu_stats.join("  |  "));
    }
    y += 19.0 * k;
    let bar_h = (5.0 * k).max(3.0);
    c.fill_round_rect(pad, y, inner_w, bar_h, bar_h * 0.5, BAR_TRACK, 0.95);
    let cpu_frac = s.cpu_pct.unwrap_or(0.0).clamp(0.0, 100.0) / 100.0;
    if cpu_frac > 0.01 {
        c.fill_round_rect(pad, y, inner_w * cpu_frac, bar_h, bar_h * 0.5, O_CYAN, 0.90);
    }
    y += 14.0 * k;

    // 5. GPU Row
    let gpu_label = if s.gpu_name.is_empty() { "GPU".to_owned() } else { short_name(&s.gpu_name, 16) };
    let gw_name = c.text(pad, y, 12.5 * k, 600, O_WHITE, 1.0, Align::Left, &gpu_label);
    let mut bx = pad + gw_name + 8.0 * k;
    if s.rt_on {
        let bw = c.measure(8.5 * k, 600, "RT: ON") + 10.0 * k;
        c.fill_round_rect(bx, y + 1.0 * k, bw, 14.0 * k, 3.0 * k, EMERALD, 0.20);
        c.stroke_round_rect(bx, y + 1.0 * k, bw, 14.0 * k, 3.0 * k, 1.0, EMERALD, 0.60);
        c.text(bx + 5.0 * k, y + 2.5 * k, 8.5 * k, 600, EMERALD, 1.0, Align::Left, "RT: ON");
        bx += bw + 5.0 * k;
    }
    if s.dlss_on {
        let bw = c.measure(8.5 * k, 600, "DLSS ON") + 10.0 * k;
        c.fill_round_rect(bx, y + 1.0 * k, bw, 14.0 * k, 3.0 * k, O_CYAN, 0.20);
        c.stroke_round_rect(bx, y + 1.0 * k, bw, 14.0 * k, 3.0 * k, 1.0, O_CYAN, 0.60);
        c.text(bx + 5.0 * k, y + 2.5 * k, 8.5 * k, 600, O_CYAN, 1.0, Align::Left, "DLSS ON");
    }
    let mut gpu_stats = Vec::new();
    if let Some(p) = s.gpu_pct {
        gpu_stats.push(format!("{p:.0}%"));
    }
    if let Some(m) = s.gpu_mhz {
        gpu_stats.push(fmt_mhz(m));
    }
    if let Some(t) = s.gpu_celsius {
        gpu_stats.push(format!("{t:.0}\u{b0}C"));
    }
    if !gpu_stats.is_empty() {
        c.text_right(right_x, y, 11.5 * k, 600, O_WHITE, 0.95, &gpu_stats.join("  |  "));
    }
    y += 19.0 * k;
    c.fill_round_rect(pad, y, inner_w, bar_h, bar_h * 0.5, BAR_TRACK, 0.95);
    let gpu_frac = s.gpu_pct.unwrap_or(0.0).clamp(0.0, 100.0) / 100.0;
    if gpu_frac > 0.01 {
        c.fill_round_rect(pad, y, inner_w * gpu_frac, bar_h, bar_h * 0.5, O_CYAN, 0.90);
    }
    y += 14.0 * k;

    // 6. System Memory & Video Memory (2 columns)
    let col2 = pad + inner_w * 0.50;
    let ram_str = if s.ram_total_gb > 0.1 {
        format!("{:.1} GB / {:.0} GB", s.ram_used_gb, s.ram_total_gb)
    } else {
        format!("{:.1} GB", s.ram_used_gb)
    };
    let vram_str = if s.vram_physical_gb > 0.1 {
        format!("{:.1} GB / {:.1} GB", s.vram_used_gb, s.vram_physical_gb)
    } else if s.vram_budget_gb > 0.1 {
        format!("{:.1} GB / {:.1} GB", s.vram_used_gb, s.vram_budget_gb)
    } else {
        format!("{:.1} GB", s.vram_used_gb)
    };
    let vram_sub = if s.vram_budget_gb > 0.1 {
        format!("Local VRAM · budget {:.1} GB", s.vram_budget_gb)
    } else {
        "Local VRAM".to_owned()
    };
    c.text(pad, y, 12.5 * k, 600, O_WHITE, 1.0, Align::Left, &ram_str);
    c.text(pad, y + 16.0 * k, 9.5 * k, 400, O_LABEL, 0.9, Align::Left, "System Memory");
    c.text(col2, y, 12.5 * k, 600, O_WHITE, 1.0, Align::Left, &vram_str);
    c.text(col2, y + 16.0 * k, 9.5 * k, 400, O_LABEL, 0.9, Align::Left, &vram_sub);
    y += 37.0 * k;

    // 7. Segmented VRAM Breakdown Bar + Legend (three segments, matching the three legend rows)
    let seg_h = (7.0 * k).max(4.0);
    c.fill_round_rect(pad, y, inner_w, seg_h, seg_h * 0.5, BAR_TRACK, 0.95);
    let total_v = (s.vram_textures_gb + s.vram_geometry_gb + s.vram_other_gb).max(0.01);
    let w_tex = inner_w * (s.vram_textures_gb / total_v) as f32;
    let w_geo = inner_w * (s.vram_geometry_gb / total_v) as f32;
    let w_oth = (inner_w - w_tex - w_geo).max(0.0);
    let mut sx = pad;
    if w_tex > 1.0 {
        c.fill_round_rect(sx, y, (w_tex - 1.0).max(1.0), seg_h, 2.0 * k, O_CORAL, 0.95);
        sx += w_tex;
    }
    if w_geo > 1.0 {
        c.fill_rect(sx, y, (w_geo - 1.0).max(1.0), seg_h, BLUE, 0.95);
        sx += w_geo;
    }
    if w_oth > 1.0 {
        c.fill_round_rect(sx, y, w_oth, seg_h, 2.0 * k, EMERALD, 0.95);
    }
    y += seg_h + 7.0 * k;

    let leg = [
        (pad, O_CORAL, "Textures", format!("{:.1} GB", s.vram_textures_gb)),
        (pad + inner_w * 0.34, BLUE, "Geometry & Models", format!("{:.1} GB", s.vram_geometry_gb)),
        (pad + inner_w * 0.72, EMERALD, "Other", format!("{:.1} GB", s.vram_other_gb)),
    ];
    for (lx, col, name, val) in leg {
        c.fill_round_rect(lx, y + 3.0 * k, 6.0 * k, 6.0 * k, 3.0 * k, col, 1.0);
        c.text(lx + 10.0 * k, y, 9.5 * k, 400, O_LABEL, 0.95, Align::Left, name);
        c.text(lx + 10.0 * k, y + 13.0 * k, 11.5 * k, 600, O_WHITE, 1.0, Align::Left, &val);
    }

    // 8. Bottom Status Strip
    let foot_y = ch as f32 - 28.0 * k;
    c.fill_rect(pad, foot_y - 6.0 * k, inner_w, (1.0 * k).max(1.0), RULE_COL, 0.55);
    let mut parts = Vec::new();
    if s.output_w > 0 {
        parts.push(resolution_text(s.output_w, s.output_h, s.render_w, s.render_h, s.hdr));
    }
    parts.push(if s.rt_on { "RT: ON".to_owned() } else { "RT: OFF".to_owned() });
    if s.dlss_on {
        parts.push("DLSS: ON".to_owned());
    }
    if s.shown_fps.is_some() {
        parts.push(format!("FG: ON, DROP {}", crate::overlay::perf::dropped_text(s.fg_dropped)));
    }
    if s.antilag_on {
        parts.push("ANTI-LAG 2: ON".to_owned());
    }
    parts.push(if compiling {
        format!("PSO {} ({} active)", thousands(s.pso_being_made), s.pso_active)
    } else {
        "PSO 0 active".to_owned()
    });
    let foot = parts.join("  ·  ");
    // (smaller where the frame-generation and compiling parts together pass the card's width)
    let foot_size = 9.5 * k * (inner_w / c.measure(9.5 * k, 600, &foot).max(1.0)).min(1.0);
    c.text(pad, foot_y, foot_size, 600, O_CYAN, 0.72, Align::Left, &foot);

    c
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The polished Classic HUD paints with the new Series/PSO badges and 1% low line without
    /// overflowing; with `MOTHERCORE_CLASSIC_PICTURE` set it writes a PPM for inspection.
    #[test]
    fn classic_hud_paints_at_1440p() {
        let s = MediumSnapshot {
            fps: 28.0,
            shown_fps: Some(56.0),
            shown_estimated: true,
            fg_dropped: None,
            frame_ms: 35.7,
            low1_fps: 9.0,
            series_s: false,
            profile_label: "SERIES X".into(),
            upscaler: "DLSS".into(),
            pso_active: 12,
            pso_being_made: 83_703,
            stable: false,
            counted: true,
            times: (0..64).map(|i| 30.0 + (i % 7) as f32 * 2.5).collect(),
            cpu_name: "AMD Ryzen 7 9800X3D".into(),
            cpu_pct: Some(38.0),
            cpu_mhz: Some(5200.0),
            gpu_name: "NVIDIA GeForce RTX 5070".into(),
            gpu_pct: Some(98.0),
            gpu_mhz: Some(2520.0),
            gpu_celsius: Some(74.0),
            ram_used_gb: 18.4,
            ram_total_gb: 32.0,
            vram_used_gb: 9.8,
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
        };
        let c = paint(&s);
        assert_eq!(c.h, 435);
        assert!(c.px.iter().any(|&b| b != 0));
        if let Some(path) = std::env::var_os("MOTHERCORE_CLASSIC_PICTURE") {
            let mut out = format!("P6 {} {} 255\n", c.w, c.h).into_bytes();
            for p in c.px.chunks_exact(4) {
                let a = u32::from(p[3]);
                let mix = |o: u32, ch: u8| ((u32::from(ch) + o * (255 - a) / 255).min(255)) as u8;
                out.extend([mix(20, p[0]), mix(24, p[1]), mix(32, p[2])]);
            }
            std::fs::write(std::path::PathBuf::from(path), out).expect("classic picture written");
        }
    }

    #[test]
    fn resolution_text_names_the_internal_render_size() {
        assert_eq!(resolution_text(1920, 1080, 0, 0, false), "1920x1080 SDR");
        assert_eq!(resolution_text(1920, 1080, 1920, 1080, false), "1920x1080 SDR");
        assert_eq!(resolution_text(1920, 1080, 1280, 720, false), "1280x720 -> 1920x1080 SDR");
        assert_eq!(resolution_text(2560, 1440, 1706, 960, true), "1706x960 -> 2560x1440 HDR10");
    }
}
