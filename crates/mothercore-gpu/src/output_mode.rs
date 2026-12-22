//! The output mode and the sizes of the display planes composited into it
//! are independent. In particular a 1080p scene can carry a 4K UI plane.
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

type Size = (u32, u32);
static SELECTED: OnceLock<Size> = OnceLock::new();
static MAX_IMPLICIT: OnceLock<Size> = OnceLock::new();

/// Set at launch only; the title's resolution setting requires a restart.
pub fn set_present_size(width: u32, height: u32) {
    if width != 0 && height != 0 {
        let _ = SELECTED.set((width, height));
    }
}

/// Caps implicit swapchain sizing (used when no explicit resolution was requested)
/// so a high-res UI overlay plane does not inflate a default Series S swapchain to 4K.
pub fn set_default_present_cap(width: u32, height: u32) {
    if width != 0 && height != 0 {
        let _ = MAX_IMPLICIT.set((width, height));
    }
}

pub(crate) fn for_planes(scene: Size, overlays: impl Iterator<Item = Size>) -> Size {
    resolve(SELECTED.get().copied(), MAX_IMPLICIT.get().copied(), scene, overlays)
}

fn resolve(selected: Option<Size>, cap: Option<Size>, scene: Size, overlays: impl Iterator<Item = Size>) -> Size {
    selected.unwrap_or_else(|| {
        let (w, h) = overlays.fold(scene, |(w, h), (x, y)| (w.max(x), h.max(y)));
        match cap {
            Some((cw, ch)) => (w.min(cw), h.min(ch)),
            None => (w, h),
        }
    })
}

/// How long the window keeps one size before the back buffer is made at it: a window
/// dragged by its edge changes size at every step, and each remake waits for the card.
/// Until then the window stretches the buffer it has, with the bars already right.
const SETTLED: Duration = Duration::from_millis(200);

/// The window's client size the back buffer follows.
struct Follow {
    current: Option<Size>,
    pending: Option<(Size, Instant)>,
}

impl Follow {
    /// The size to follow, given the window's now (`None`: minimized or unknown, which
    /// keeps the last one). A new size counts once it has stayed for [`SETTLED`].
    fn step(&mut self, client: Option<Size>, now: Instant) -> Option<Size> {
        let client = client.filter(|&(w, h)| (64..=16384).contains(&w) && (64..=16384).contains(&h));
        self.pending = match (client, self.pending) {
            (None, _) => None,
            (Some(c), _) if self.current == Some(c) => None,
            (Some(c), Some((p, since))) if p == c => {
                if now.saturating_duration_since(since) >= SETTLED {
                    self.current = Some(c);
                    None
                } else {
                    Some((p, since))
                }
            }
            (Some(c), _) => Some((c, now)),
        };
        self.current
    }
}

/// The back buffer's size for a picture of size `output`: the client size of the window it
/// is shown in, once that has settled, so a maximized window gets its own pixels; `output`
/// before that. What the title renders does not change with it.
pub(crate) fn back_buffer(output: Size, client: Option<Size>) -> Size {
    static FOLLOW: Mutex<Follow> = Mutex::new(Follow { current: None, pending: None });
    FOLLOW.lock().unwrap_or_else(|e| e.into_inner()).step(client, Instant::now()).unwrap_or(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_back_buffer_follows_a_window_size_that_stays() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let (small, large) = ((1920, 1080), (3440, 1369));
        let mut f = Follow { current: None, pending: None };
        assert_eq!(f.step(Some(small), at(0)), None);
        assert_eq!(f.step(Some(small), at(200)), Some(small));
        // Maximized: taken up once it has stayed.
        assert_eq!(f.step(Some(large), at(300)), Some(small));
        assert_eq!(f.step(Some(large), at(499)), Some(small));
        assert_eq!(f.step(Some(large), at(500)), Some(large));
        // Dragged by its edge: every step starts the wait again.
        for i in 0..20 {
            assert_eq!(f.step(Some((3000 - i, 1200)), at(600 + 100 * u64::from(i))), Some(large));
        }
        // Minimized, or a size no buffer is made at: the last one stays.
        assert_eq!(f.step(None, at(5000)), Some(large));
        assert_eq!(f.step(Some((160, 28)), at(6000)), Some(large));
        assert_eq!(f.step(Some((160, 28)), at(7000)), Some(large));
    }

    #[test]
    fn menus_gameplay_and_hud_toggles_do_not_resize_an_explicit_output() {
        let hd = (1920, 1080);
        let uhd = (3840, 2160);
        for output in [hd, (2560, 1440), uhd] {
            for (scene, planes) in [(uhd, &[][..]), (hd, &[uhd][..]), (hd, &[][..])] {
                assert_eq!(resolve(Some(output), None, scene, planes.iter().copied()), output);
            }
        }
    }

    #[test]
    fn without_a_mode_the_title_still_sizes_the_display_with_all_its_planes() {
        assert_eq!(resolve(None, None, (1280, 720), [].into_iter()), (1280, 720));
        assert_eq!(resolve(None, None, (1920, 1080), [(3840, 2160)].into_iter()), (3840, 2160));
        assert_eq!(resolve(None, None, (1920, 1200), [(2560, 1080)].into_iter()), (2560, 1200));
    }

    #[test]
    fn series_s_default_cap_prevents_4k_ui_overlay_from_inflating_swapchain_but_preserves_explicit_mode() {
        let cap = Some((1920, 1080));
        assert_eq!(resolve(None, cap, (1920, 1080), [(3840, 2160)].into_iter()), (1920, 1080));
        assert_eq!(resolve(None, cap, (1280, 720), [].into_iter()), (1280, 720));
        assert_eq!(resolve(Some((2560, 1440)), cap, (2560, 1440), [(3840, 2160)].into_iter()), (2560, 1440));
    }
}
