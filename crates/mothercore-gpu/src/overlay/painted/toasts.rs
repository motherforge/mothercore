//! The achievement toasts, painted: an unlock queues a compact notice that
//! slides in at the top of the output, holds for about four seconds and
//! slides out, on a thread and an overlay place of its own, so it shows
//! whatever the F9 panel is doing. The achievements service
//! (`mothercore-hle`) queues one per first unlock. The drawing is the
//! panels' own (`canvas`, the same fonts), no futuristic fluff.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use super::canvas::{Align, Canvas};
use super::{shows, Strip};

/// A queued unlock: the achievement's id, its name when one is known, and
/// when it was queued (the display time runs from there).
struct Toast {
    id: u64,
    label: Option<String>,
    at: Instant,
}

static TOASTS: Mutex<VecDeque<Toast>> = Mutex::new(VecDeque::new());
static WAKE: Condvar = Condvar::new();
static RUNNING: AtomicBool = AtomicBool::new(false);

/// Slide in, hold, slide out: about four seconds all told.
const IN_MS: u64 = 350;
const HOLD_MS: u64 = 3200;
const OUT_MS: u64 = 450;
const TOTAL_MS: u64 = IN_MS + HOLD_MS + OUT_MS;
const FRAME: Duration = Duration::from_millis(33);

/// An achievement unlocked: the toast shows once the queue reaches it.
pub(crate) fn unlocked(id: u64, label: Option<String>) {
    TOASTS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push_back(Toast { id, label, at: Instant::now() });
    WAKE.notify_all();
    ensure_painter();
}

/// How many toasts wait.
pub(crate) fn pending() -> usize {
    TOASTS.lock().unwrap_or_else(|e| e.into_inner()).len()
}

/// Every toast goes, expired or not (the tests').
pub(crate) fn clear() {
    TOASTS.lock().unwrap_or_else(|e| e.into_inner()).clear();
}

/// Drops the toasts whose display time passed at `now`; how many remain.
pub(crate) fn drain_expired(now: Instant) -> usize {
    let mut held = TOASTS.lock().unwrap_or_else(|e| e.into_inner());
    held.retain(|t| (now.duration_since(t.at).as_millis() as u64) < TOTAL_MS);
    held.len()
}

#[cfg(test)]
fn ensure_painter() {}

#[cfg(not(test))]
fn ensure_painter() {
    if RUNNING.swap(true, Ordering::AcqRel) {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("mothercore-achievements".into())
        .spawn(paint_loop);
}

#[cfg(not(test))]
fn paint_loop() {
    // What this thread put at the top last, to clear only its own.
    let mut mine: Option<u64> = None;
    loop {
        drain_expired(Instant::now());
        let front = TOASTS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .front()
            .map(|t| (t.id, t.label.clone(), t.at));
        if let Some((id, label, at)) = front {
            let elapsed = at.elapsed().as_millis() as u64;
            if elapsed < TOTAL_MS {
                let (alpha, lift) = phase(elapsed);
                let strip = paint(&Toast { id, label, at }, alpha, lift);
                mine = Some(super::super::put_painted_at_top(shows(strip)));
                std::thread::sleep(FRAME);
                continue;
            }
        }
        // Nothing to show: the place goes back to whatever owns it, and the
        // thread parks until the next unlock (or a minute, to re-drain).
        if let Some(number) = mine.take() {
            super::super::hide_top_if(number);
        }
        let held = TOASTS.lock().unwrap_or_else(|e| e.into_inner());
        if held.is_empty() {
            let _ = WAKE.wait_timeout(held, Duration::from_secs(1));
        }
    }
}

/// Where the toast is at `elapsed` ms: its fade (0 to 1) and how far it
/// still sits above its resting top (a slide from behind the screen edge).
fn phase(elapsed: u64) -> (f32, f32) {
    if elapsed < IN_MS {
        let p = elapsed as f32 / IN_MS as f32;
        (p, 1.0 - p)
    } else if elapsed < IN_MS + HOLD_MS {
        (1.0, 0.0)
    } else {
        let p = ((elapsed - IN_MS - HOLD_MS) as f32 / OUT_MS as f32).min(1.0);
        (1.0 - p, p)
    }
}

#[cfg(test)]
fn expired(elapsed: u64) -> bool {
    elapsed >= TOTAL_MS
}

/// The toast's picture at `alpha` (its fade) and `lift` (0 resting, 1 fully
/// above the screen's top edge): a rounded dark panel, the same fonts as
/// the panels, the achievement's name or its number.
fn paint(t: &Toast, alpha: f32, lift: f32) -> Strip {
    let (_, out_h) = super::output();
    let k = (out_h as f32 / 1080.0).clamp(0.8, 2.0);
    let line = t
        .label
        .clone()
        .unwrap_or_else(|| format!("Achievement unlocked: no. {}", t.id));
    let named = t.label.is_some();
    let heading = "ACHIEVEMENT UNLOCKED";
    // A scratch canvas measures the line (the fonts' cache is shared).
    let probe = Canvas::new(8, 8);
    let wanted = if named {
        probe.measure(11.0 * k, 600, heading).max(probe.measure(15.0 * k, 600, &line))
    } else {
        probe.measure(15.0 * k, 600, &line)
    };
    let pad = 20.0 * k;
    let w = (wanted + pad * 2.0).round().clamp(280.0 * k, 900.0 * k) as u32;
    let h = (66.0 * k).round() as u32;
    let mut c = Canvas::new(w, h);
    let y = -lift * h as f32;
    c.fill_round_rect(0.0, y, w as f32, h as f32, 10.0 * k, [16, 17, 22], 0.88 * alpha);
    c.stroke_round_rect(0.5, y + 0.5, w as f32 - 1.0, h as f32 - 1.0, 10.0 * k, 1.0, [255, 255, 255], 0.16 * alpha);
    if named {
        c.text(pad, y + 13.0 * k, 11.0 * k, 600, [168, 178, 196], alpha, Align::Left, heading);
        c.text(pad, y + 33.0 * k, 15.0 * k, 600, [240, 244, 250], alpha, Align::Left, &line);
    } else {
        c.text(pad, y + (h as f32 - 15.0 * k) / 2.0, 15.0 * k, 600, [240, 244, 250], alpha, Align::Left, &line);
    }
    Arc::new((c.w, c.h, super::straight(&c.px)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toasts_queue_hold_their_time_and_go() {
        drain_expired(Instant::now());
        unlocked(7, None);
        unlocked(8, Some("Wheels up".into()));
        assert_eq!(pending(), 2);
        // Inside the display time nothing expires.
        assert_eq!(drain_expired(Instant::now()), 2);
        // Past it (four seconds from when each was queued), all go.
        let later = Instant::now().checked_add(Duration::from_millis(TOTAL_MS + 10)).unwrap();
        assert_eq!(drain_expired(later), 0);
        assert_eq!(pending(), 0);
    }

    #[test]
    fn the_toast_slides_in_holds_and_out() {
        assert_eq!(phase(0), (0.0, 1.0));
        assert_eq!(phase(IN_MS), (1.0, 0.0));
        assert_eq!(phase(IN_MS + HOLD_MS), (1.0, 0.0));
        let (alpha, lift) = phase(IN_MS + HOLD_MS + OUT_MS);
        assert!(alpha.abs() < 1e-6 && lift.abs() - 1.0 < 1e-6);
        assert!(expired(TOTAL_MS));
        assert!(!expired(TOTAL_MS - 1));
        // The painted strip is sized to its text and opaque on the hold.
        let t = Toast { id: 3, label: None, at: Instant::now() };
        let strip = paint(&t, 1.0, 0.0);
        assert!(strip.0 >= 280);
        assert!(strip.2.iter().any(|p| p[3] > 0));
        let named = Toast { id: 3, label: Some("Wheels up".into()), at: Instant::now() };
        let strip = paint(&named, 1.0, 0.0);
        assert!(strip.0 >= 280 && strip.1 == 66);
    }
}
