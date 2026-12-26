//! The small performance panel: one line in the style of the others, the frame rate (and with frame
//! generation the rate shown), then unless hidden the frame time and the 1 % low, then the wordmark.

use super::super::panels::{self, Part};
use super::canvas::{Align, Canvas, Face};
use super::paint::{O_CORAL, O_CYAN, O_LABEL, O_WHITE, Snapshot};

/// The wordmark, last on the line.
const WORDMARK: &str = "MOTHERCORE";

/// The reference's height: layouts are drawn for a screen of this many pixels and scaled to the
/// screen's own.
const REF_H: f32 = 941.0;

/// Reference units to pixels for a screen `height` high.
pub(super) fn scale(height: u32) -> f32 {
    (height as f32 / REF_H).max(0.5)
}

/// The small panel: one line in the medium panel's style, the frame rate (and with frame
/// generation the rate shown), then unless hidden the frame time and the 1 % low.
pub(super) fn paint(s: &Snapshot, height: u32) -> Canvas {
    let k = scale(height) * panels::scale();
    let mut parts: Vec<(String, i32, [u8; 3])> = vec![
        (format!("{:.0}", s.fps), 600, O_CYAN),
        ("FPS".into(), 400, O_LABEL),
    ];
    if s.generation.0 > 1 {
        parts.push(("FG".into(), 400, O_LABEL));
        parts.push((format!("{:.0}", s.screen_fps), 600, O_CYAN));
        if s.screen_estimated {
            parts.push(("est.".into(), 400, O_LABEL));
        }
    }
    if panels::shows(Part::SmallDetail) {
        parts.push((format!("{:.1}", s.frame_ms), 600, O_CORAL));
        parts.push(("ms".into(), 400, O_LABEL));
        if s.counted {
            parts.push(("1%".into(), 400, O_LABEL));
            parts.push((format!("{:.0}", s.low1_fps), 600, O_WHITE));
        }
    }
    // The wordmark, so a screenshot of the panel says which version a player runs.
    parts.push((WORDMARK.into(), 400, O_LABEL));
    let size = 18.0;
    let pad = 14.0;
    let gaps: Vec<f32> = parts
        .iter()
        .enumerate()
        .map(|(i, p)| {
            if i == 0 {
                0.0
            } else if p.0 == WORDMARK
                || (p.1 == 600 && parts[i - 1].1 == 400 && parts[i - 1].0 != "FG" && parts[i - 1].0 != "1%")
            {
                14.0
            } else {
                6.0
            }
        })
        .collect();
    // Drawn on a wide picture first, then cut to what it took: the same room at both ends.
    let h = ((16.0 + 18.0) * k).ceil() as u32;
    let mut c = Canvas::new((1400.0 * k).ceil() as u32, h);
    c.face = Face::Mono;
    c.k = k;
    let mut x = pad;
    for (i, (t, weight, colour)) in parts.iter().enumerate() {
        x += gaps[i];
        // Mono text uses the same cell height at every weight, centred in the line.
        let y = (17.0 - size * 0.62) * k;
        x += c.text(x * k, y, size * k, *weight, *colour, 1.0, Align::Left, t) / k;
    }
    let w = (((x + pad) * k).ceil() as u32).min(c.w);
    let mut out = Canvas::new(w, h);
    out.k = k;
    for row in 0..h {
        let from = (row * c.w * 4) as usize;
        let to = (row * w * 4) as usize;
        out.px[to..to + (w * 4) as usize].copy_from_slice(&c.px[from..from + (w * 4) as usize]);
    }
    out.accent(6.0 * k, 0.0, (2.0 * k).max(1.0));
    out
}
