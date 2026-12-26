//! The startup splash: a small window with the program's icon, its name and version, and what
//! the start is doing, shown from the launch until the title's first frame.
//!
//! It is a plain GDI window on a thread of its own: no device, no swap chain, nothing the title
//! or the host's rendering waits for. It never takes the focus and has no taskbar button, stays
//! above the title's window (white or black until the first frame) and under other programs, and
//! closes at the first present the swap chain took ([`crate::host::presented`]), when `run`
//! returns, on a click, or after [`GIVE_UP`]. `MOTHERCORE_SPLASH=0` turns it off; a headless run
//! or a shaders preload has none.

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use mothercore_core::i18n;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateCompatibleDC,
    CreateDIBSection, CreateFontW, DC_BRUSH, DEFAULT_CHARSET, DIB_RGB_COLORS, DRAW_TEXT_FORMAT, DT_CALCRECT,
    DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DeleteDC, DeleteObject, DrawTextW, FillRect,
    GetDC, GetMonitorInfoW, GetStockObject, HBITMAP, HBRUSH, HDC, HGDIOBJ, MONITOR_DEFAULTTOPRIMARY, MONITORINFO,
    MonitorFromPoint, OUT_DEFAULT_PRECIS, ReleaseDC, SRCCOPY, SelectObject, SetBkMode, SetDCBrushColor,
    SetTextColor, TRANSPARENT, ValidateRect,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DI_NORMAL, DefWindowProcW, DestroyIcon, DestroyWindow, DispatchMessageW, DrawIconEx,
    GetForegroundWindow, GetWindowThreadProcessId, HICON, HWND_TOP, IDC_ARROW, IMAGE_ICON, LR_DEFAULTCOLOR,
    LoadCursorW, LoadImageW, MA_NOACTIVATE, MSG, PM_REMOVE, PeekMessageW, RegisterClassW, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SetWindowPos, WM_CLOSE, WM_ERASEBKGND, WM_LBUTTONUP,
    WM_MOUSEACTIVATE, WM_PAINT, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::{PCWSTR, w};

/// What the start is doing, as `run` says it ([`step`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Step {
    /// The game's program is read and identified.
    Reading,
    /// It is mapped, bound and patched.
    Preparing,
    /// Its own code runs.
    Starting,
}

impl Step {
    const ALL: [Self; 3] = [Self::Reading, Self::Preparing, Self::Starting];

    fn text(self) -> &'static str {
        i18n::text(match self {
            Self::Reading => "splash.reading",
            Self::Preparing => "splash.preparing",
            Self::Starting => "splash.starting",
        })
    }
}

static STEP: AtomicU8 = AtomicU8::new(Step::Reading as u8);
/// The splash's window; 0 while there is none.
static WINDOW: AtomicUsize = AtomicUsize::new(0);
/// `run` returned, or the player clicked the window away.
static END: AtomicBool = AtomicBool::new(false);
/// Windows asked for the window's picture again.
static STALE: AtomicBool = AtomicBool::new(true);

/// A start without a first frame for this long keeps no splash over the title's window.
const GIVE_UP: Duration = Duration::from_secs(300);
/// How often the window looks at its messages and at the start.
const TICK: Duration = Duration::from_millis(50);

/// The window's size and margin at 96 DPI.
const SIZE: [i32; 2] = [440, 148];
const MARGIN: i32 = 24;
const ICON: i32 = 64;

const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(r as u32 | (g as u32) << 8 | (b as u32) << 16)
}
// The launcher's colours (`theme.rs`): card, card_line, field, text, sub, accent, cyan.
const CARD: COLORREF = rgb(20, 32, 48);
const EDGE: COLORREF = rgb(38, 57, 80);
const SLOT: COLORREF = rgb(26, 40, 58);
const TEXT: COLORREF = rgb(236, 243, 250);
const SUB: COLORREF = rgb(144, 168, 192);
const ACCENT: COLORREF = rgb(56, 189, 248);
const CYAN: COLORREF = rgb(96, 212, 255);

/// Closes the splash when dropped: `run` holds it, so an error that ends the start ends it too.
#[must_use]
pub struct Splash(());

impl Drop for Splash {
    fn drop(&mut self) {
        END.store(true, Ordering::Release);
    }
}

/// Whether `MOTHERCORE_SPLASH` leaves the splash on.
fn wanted(value: Option<&str>) -> bool {
    !value.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no"))
}

/// Shows the splash for this start. A window that cannot be made is only said in the log.
pub fn show() -> Splash {
    if wanted(std::env::var("MOTHERCORE_SPLASH").ok().as_deref()) && !crate::headless() {
        let spawned = std::thread::Builder::new().name("mothercore-splash".into()).spawn(|| {
            if let Err(error) = window_thread(watch) {
                tracing::warn!(%error, "splash: no window; the start goes on without it");
            }
        });
        if let Err(error) = spawned {
            tracing::warn!(%error, "splash: no thread; the start goes on without it");
        }
    }
    Splash(())
}

/// The start has come to `step`.
pub fn step(step: Step) {
    STEP.store(step as u8, Ordering::Relaxed);
}

/// Whether `hwnd` is the splash's window, which is never the title's
/// (`crate::host::title_window` looks among this process' visible windows).
pub(crate) fn is_splash(hwnd: HWND) -> bool {
    !hwnd.0.is_null() && WINDOW.load(Ordering::Acquire) == hwnd.0 as usize
}

/// What the window shows.
#[derive(Clone, Debug, PartialEq, Eq)]
struct View {
    status: String,
    /// Pipelines made, of those asked for so far.
    count: Option<(u64, u64)>,
    seconds: u64,
}

/// The view of a start at `step`, `seconds` old, with `(made, asked for, remaining)` pipelines.
/// The pipelines take the line only while the title's own code runs and some are being made.
fn view(step: Step, (made, of, left): (u64, u64, u64), from_cache: bool, seconds: u64) -> View {
    if step == Step::Starting && left > 0 {
        let key = if from_cache { "overlay.loading_pipelines" } else { "overlay.compiling_pipelines" };
        return View { status: i18n::text(key).to_owned(), count: Some((made, of)), seconds };
    }
    View { status: step.text().to_owned(), count: None, seconds }
}

/// The view now, or `None` once the splash has to go.
fn watch(since: Instant) -> Option<View> {
    if END.load(Ordering::Acquire) || crate::overlay::perf::presents() > 0 || since.elapsed() >= GIVE_UP {
        return None;
    }
    let at = STEP.load(Ordering::Relaxed);
    let step = Step::ALL.into_iter().find(|s| *s as u8 == at).unwrap_or(Step::Starting);
    Some(view(step, crate::pipeline::preload_progress(), crate::pipeline::mostly_from_cache(), since.elapsed().as_secs()))
}

/// The work area of the monitor the game goes to, in the calling thread's coordinates. Not
/// `monitor::chosen`, which keeps its first answer for the whole process: this thread knows
/// each monitor's DPI and the title's do not, so their coordinates differ.
fn work_area() -> RECT {
    if let Some(m) = crate::monitor::named_now() {
        return m.work;
    }
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    // SAFETY: a structure of the size it says.
    unsafe {
        let _ = GetMonitorInfoW(MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY), &mut info);
    }
    info.rcWork
}

/// Makes the window, keeps it to `watch`'s views until there is none, and removes it.
fn window_thread(watch: impl Fn(Instant) -> Option<View>) -> windows::core::Result<()> {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn SetThreadDpiAwarenessContext(context: isize) -> isize;
        fn GetDpiForWindow(hwnd: HWND) -> u32;
    }
    /// `DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2`.
    const PER_MONITOR: isize = -4;
    let since = Instant::now();
    // SAFETY: this thread makes, serves and destroys the window; the class' name and procedure
    // live as long as the program, and every GDI object is freed by its owner here.
    unsafe {
        SetThreadDpiAwarenessContext(PER_MONITOR);
        let instance = GetModuleHandleW(None)?;
        let class = w!("mothercore_splash");
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: instance.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: class,
            ..Default::default()
        });
        let work = work_area();
        // Made hidden on its monitor, whose DPI then gives its size.
        let hwnd = CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            class,
            w!("Mothercore"),
            WS_POPUP,
            work.left,
            work.top,
            SIZE[0],
            SIZE[1],
            None,
            None,
            Some(instance.into()),
            None,
        )?;
        // Before it can be seen: the title's window is looked for among the visible ones.
        WINDOW.store(hwnd.0 as usize, Ordering::Release);
        let dpi = GetDpiForWindow(hwnd).max(96) as i32;
        let picture = Picture::new(dpi)?;
        let [w, h] = picture.size;
        let (x, y) = ((work.left + work.right - w) / 2, (work.top + work.bottom - h) / 2);
        let mut shown: Option<View> = None;
        while let Some(now) = watch(since) {
            if STALE.swap(false, Ordering::AcqRel) || shown.as_ref() != Some(&now) {
                picture.draw(&now);
                if shown.is_none() {
                    // Not `ShowWindow`: a process' first call takes the launcher's word for how to show.
                    let _ = SetWindowPos(hwnd, Some(HWND_TOP), x, y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
                }
                let dc = GetDC(Some(hwnd));
                let _ = BitBlt(dc, 0, 0, w, h, Some(picture.dc), 0, 0, SRCCOPY);
                ReleaseDC(Some(hwnd), dc);
                shown = Some(now);
            }
            // The title's window opens over the splash: back above it, but only while the
            // foreground is this process', so never over another program.
            let mut process = 0;
            GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut process));
            if process == GetCurrentProcessId() {
                let _ = SetWindowPos(hwnd, Some(HWND_TOP), 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE);
            }
            let mut message = MSG::default();
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&message);
            }
            std::thread::sleep(TICK);
        }
        // Destroyed first: while it is there it has to be known as ours.
        let gone = DestroyWindow(hwnd);
        WINDOW.store(0, Ordering::Release);
        gone
    }
}

unsafe extern "system" fn procedure(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match message {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_ERASEBKGND => LRESULT(1),
        WM_LBUTTONUP | WM_CLOSE => {
            END.store(true, Ordering::Release);
            LRESULT(0)
        }
        WM_PAINT => {
            STALE.store(true, Ordering::Release);
            // SAFETY: the window this procedure is called for.
            unsafe {
                let _ = ValidateRect(Some(hwnd), None);
            }
            LRESULT(0)
        }
        // SAFETY: Windows' own arguments, handed on.
        _ => unsafe { DefWindowProcW(hwnd, message, w, l) },
    }
}

/// The window's picture in memory, drawn whole and then copied, so nothing flickers.
struct Picture {
    dc: HDC,
    bitmap: HBITMAP,
    /// What the DC held when it was made.
    before: HGDIOBJ,
    icon: HICON,
    dpi: i32,
    size: [i32; 2],
    /// The rows of the picture, 0x00RRGGBB, top first.
    #[cfg(test)]
    pixels: *const u32,
}

impl Picture {
    fn new(dpi: i32) -> windows::core::Result<Self> {
        let size = SIZE.map(|v| v * dpi / 96);
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size[0],
                biHeight: -size[1],
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let px = ICON * dpi / 96;
        // SAFETY: plain GDI objects, freed in `drop`; the icon is the executable's own (id 1), and
        // a build without one shows none.
        unsafe {
            let mut pixels = std::ptr::null_mut();
            let bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut pixels, None, 0)?;
            let dc = CreateCompatibleDC(None);
            let before = SelectObject(dc, bitmap.into());
            SetBkMode(dc, TRANSPARENT);
            let icon = GetModuleHandleW(None)
                .and_then(|m| LoadImageW(Some(m.into()), PCWSTR(1 as *const u16), IMAGE_ICON, px, px, LR_DEFAULTCOLOR))
                .map_or(HICON::default(), |h| HICON(h.0));
            Ok(Self {
                dc,
                bitmap,
                before,
                icon,
                dpi,
                size,
                #[cfg(test)]
                pixels: pixels.cast(),
            })
        }
    }

    fn at(&self, v: i32) -> i32 {
        v * self.dpi / 96
    }

    fn fill(&self, [left, top, right, bottom]: [i32; 4], colour: COLORREF) {
        // SAFETY: our DC and the stock brush that takes the DC's colour.
        unsafe {
            SetDCBrushColor(self.dc, colour);
            FillRect(self.dc, &RECT { left, top, right, bottom }, HBRUSH(GetStockObject(DC_BRUSH).0));
        }
    }

    /// One line of `px` high text (at 96 DPI) from `left` to `right`, its top at `top`; returns its width.
    fn text(&self, text: &str, px: i32, weight: i32, colour: COLORREF, [left, top, right]: [i32; 3], side: DRAW_TEXT_FORMAT) -> i32 {
        let mut units: Vec<u16> = text.encode_utf16().collect();
        if units.is_empty() {
            return 0;
        }
        let one = DT_SINGLELINE | DT_NOPREFIX;
        // SAFETY: our DC; the font is put away again before it is deleted.
        unsafe {
            let font = CreateFontW(
                -self.at(px), 0, 0, 0, weight, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY, 0, w!("Segoe UI"),
            );
            let was = SelectObject(self.dc, font.into());
            SetTextColor(self.dc, colour);
            let mut asked = RECT::default();
            DrawTextW(self.dc, &mut units, &mut asked, one | DT_CALCRECT);
            let mut place = RECT { left, top, right, bottom: top + asked.bottom };
            DrawTextW(self.dc, &mut units, &mut place, one | DT_END_ELLIPSIS | side);
            SelectObject(self.dc, was);
            let _ = DeleteObject(font.into());
            asked.right
        }
    }

    /// Draws `view`; returns whether its status line had room beside the count.
    fn draw(&self, view: &View) -> bool {
        const NORMAL: i32 = 400;
        const SEMIBOLD: i32 = 600;
        let [w, h] = self.size;
        let line = self.at(1).max(1);
        self.fill([0, 0, w, h], EDGE);
        self.fill([line, line, w - line, h - line], CARD);
        // Top Mothercore accent bar (coral + cyber cyan highlight).
        let bar_h = self.at(3).max(2);
        let split = line + ((w - 2 * line) * 7) / 10;
        self.fill([line, line, split, line + bar_h], ACCENT);
        self.fill([split, line, w - line, line + bar_h], CYAN);
        let (left, right) = (self.at(MARGIN), w - self.at(MARGIN));
        let mut beside = left;
        if !self.icon.is_invalid() {
            let px = self.at(ICON);
            // SAFETY: our DC and icon.
            unsafe {
                let _ = DrawIconEx(self.dc, left, self.at(20), self.icon, px, px, 0, None, DI_NORMAL);
            }
            beside += px + self.at(16);
        }
        self.text("Mothercore", 26, SEMIBOLD, TEXT, [beside, self.at(20), right], DT_LEFT);
        let time = format!("{}:{:02}", view.seconds / 60, view.seconds % 60);
        let time = self.text(&time, 13, NORMAL, SUB, [beside, self.at(58), right], DT_RIGHT);
        self.text(crate::host::build_name(), 13, NORMAL, SUB, [beside, self.at(58), right - time], DT_LEFT);

        let count = view.count.map_or(0, |(made, of)| {
            self.text(&format!("{made} / {of}"), 13, NORMAL, CYAN, [left, self.at(96), right], DT_RIGHT)
                + self.at(12)
        });
        let status = self.text(&view.status, 13, NORMAL, TEXT, [left, self.at(96), right - count], DT_LEFT);
        let (top, bottom) = (self.at(120), self.at(126));
        self.fill([left, top, right, bottom], SLOT);
        if let Some((made, of)) = view.count {
            let fill_w = filled(made, of, right - left);
            if fill_w > 0 {
                self.fill([left, top, left + fill_w, bottom], ACCENT);
                let tip = self.at(6).min(fill_w);
                self.fill([left + fill_w - tip, top, left + fill_w, bottom], CYAN);
            }
        }
        status <= right - count - left
    }
}

impl Drop for Picture {
    fn drop(&mut self) {
        // SAFETY: the objects `new` made, the bitmap put away before it is deleted.
        unsafe {
            SelectObject(self.dc, self.before);
            let _ = DeleteDC(self.dc);
            let _ = DeleteObject(self.bitmap.into());
            if !self.icon.is_invalid() {
                let _ = DestroyIcon(self.icon);
            }
        }
    }
}

/// How much of a bar `width` wide is full at `made` of `of`.
fn filled(made: u64, of: u64, width: i32) -> i32 {
    if of == 0 {
        return 0;
    }
    (made.min(of) as f64 / of as f64 * f64::from(width)) as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_word_for_no_turns_it_off() {
        assert!(wanted(None) && wanted(Some("")) && wanted(Some("1")));
        for no in ["0", "off", " OFF ", "false", "no"] {
            assert!(!wanted(Some(no)), "{no}");
        }
    }

    #[test]
    fn pipelines_are_counted_only_while_the_title_waits_for_them() {
        let compiling = view(Step::Starting, (3, 10, 7), false, 4);
        assert_eq!((compiling.count, compiling.seconds), (Some((3, 10)), 4));
        assert_eq!(compiling.status, i18n::text("overlay.compiling_pipelines"));
        assert_eq!(view(Step::Starting, (3, 10, 7), true, 4).status, i18n::text("overlay.loading_pipelines"));
        // Every one made, none asked for yet, or the title not running yet: the step's own line.
        for (step, pipelines) in [(Step::Starting, (10, 10, 0)), (Step::Starting, (0, 0, 0)), (Step::Preparing, (3, 10, 7))] {
            let v = view(step, pipelines, false, 0);
            assert_eq!((v.status.as_str(), v.count), (step.text(), None));
        }
    }

    #[test]
    fn the_bar_never_leaves_its_slot() {
        assert_eq!(filled(0, 0, 392), 0);
        assert_eq!(filled(5, 10, 392), 196);
        assert_eq!(filled(10, 10, 392), 392);
        assert_eq!(filled(11, 10, 392), 392);
        assert_eq!(filled(u64::MAX, u64::MAX, 392), 392);
    }

    #[test]
    fn no_window_is_the_splash_while_there_is_none() {
        assert!(!is_splash(HWND::default()));
    }

    /// Every status in every language, with the longest count a start has had, at the usual
    /// scales: nothing is cut, the bar is drawn, and the frame stays closed.
    #[test]
    fn every_status_fits_in_every_language() {
        let keys =
            ["splash.reading", "splash.preparing", "splash.starting", "overlay.compiling_pipelines", "overlay.loading_pipelines"];
        // From the files: the selected language is the whole process', other tests' too.
        let locales = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../locales");
        let texts: Vec<(&str, String)> = i18n::languages()
            .map(|(tag, _)| (tag, std::fs::read_to_string(locales.join(format!("{tag}.json"))).expect("a language's file")))
            .collect();
        for dpi in [96, 120, 144, 192] {
            let picture = Picture::new(dpi).expect("a picture in memory");
            for (tag, text) in &texts {
                for key in keys {
                    let status = text
                        .lines()
                        .find_map(|l| l.trim().strip_prefix(&format!("\"{key}\": \""))?.strip_suffix("\","))
                        .unwrap_or_else(|| panic!("{tag} has no {key}"))
                        .to_owned();
                    let count = key.starts_with("overlay.").then_some((58_003, 116_006));
                    assert!(picture.draw(&View { status, count, seconds: 299 }), "{tag} {key} at {dpi} DPI is cut");
                }
            }
            let _ = picture.draw(&View { status: String::new(), count: Some((1, 2)), seconds: 0 });
            let [w, h] = picture.size;
            // SAFETY: GDI's batched drawing is done before its pixels are read.
            let _ = unsafe { windows::Win32::Graphics::Gdi::GdiFlush() };
            // SAFETY: inside the picture's own rows.
            let at = |x: i32, y: i32| unsafe { *picture.pixels.add((y * w + x) as usize) } & 0xFF_FFFF;
            let shown = |c: COLORREF| (c.0 & 0xFF) << 16 | c.0 & 0xFF00 | c.0 >> 16;
            assert_eq!(at(0, 0), shown(EDGE));
            assert_eq!(at(w - 1, h - 1), shown(EDGE));
            assert_eq!(at(picture.at(MARGIN) + 1, picture.at(123)), shown(ACCENT), "the first half is full");
            assert_eq!(at(w - picture.at(MARGIN) - 2, picture.at(123)), shown(SLOT), "the second is not");
        }
    }

    /// Shows the window for a few seconds with made-up progress, to look at:
    /// `cargo test -p mothercore-gpu --lib splash -- --ignored`. It must not take the focus or
    /// be taken for the title's window, and must be gone at the end.
    #[test]
    #[ignore = "opens a window on the desktop"]
    fn the_window_shows_takes_no_focus_and_goes() {
        // SAFETY: a plain query.
        let before = unsafe { GetForegroundWindow() };
        let thread = std::thread::spawn(|| {
            window_thread(|since| {
                let ms = since.elapsed().as_millis() as u64;
                (ms < 6000).then(|| view(Step::Starting, (ms, 6000, 6000 - ms), false, ms / 1000))
            })
        });
        std::thread::sleep(Duration::from_secs(3));
        let window = HWND(WINDOW.load(Ordering::Acquire) as *mut _);
        assert!(is_splash(window));
        assert!(!crate::host::is_title_window(window.0), "taken for the title's window");
        // SAFETY: a plain query.
        assert_ne!(unsafe { GetForegroundWindow() }, window, "took the focus from {before:?}");
        thread.join().expect("no panic").expect("a window");
        assert_eq!(WINDOW.load(Ordering::Acquire), 0);
    }
}
