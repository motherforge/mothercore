//! The performance panel, in a corner of the output: the title's frame rate and frame time over
//! the last second (with the rate frame generation presents at, while it runs, in brackets after
//! the title's) and a graph of the last frames' times, the same pair for the slowest hundredth and
//! thousandth of the last minute's frames and for its longest frame, how busy the card is and what
//! a frame copies, the process's and the card's memory (the card's as use / the limit of the kept
//! textures / budget), what of the card's memory each of the layer's pools holds
//! (`crate::hostmem`), and the host pipelines made and being made; and what the picture is: the
//! size the game renders at with the upscaler's share of the output ([`note_upscale`]), the output's
//! size and dynamic range ([`note_output`]), the upscaler and its version with frame generation, and
//! the game's and the PC's memory; and as a hardware monitor shows them, the processor's and the
//! card's load and clocks, the card's temperature, fan and power draw ([`crate::overlay::sensors`]). F9 (`mothercore_hle`'s gameinput)
//! goes through its sizes: small (one line painted by [`super::painted`]: the rate, the frame time
//! and the 1 % low), medium (this panel, as text) and off. Shown from the start with
//! `MOTHERCORE_PERF_OVERLAY` (`mini`, or `1` or `medium`). The settings menu, in the middle, shows
//! beside it.
//!
//! Hidden, a present reads one atomic here (and, at most every 50 ms, F9: [`poll_key`]). Shown, each of the title's frames at the host's present
//! notes its time ([`frame`]), and four times a second the panel is made anew from counts kept
//! elsewhere: atomics, the frame line's per-second figures ([`second`]) and the system's memory
//! queries; no lock of the submission path is taken.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

/// The panel's size: off, small or medium.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Size {
    Off = 0,
    Small = 1,
    Medium = 2,
}

/// The overlay's look: the stock Cyber-Glass Classic HUD, or the compact Wide-style bar.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Style {
    Classic,
    Wide,
    Mini,
}

impl Style {
    /// Shared `overlay_style` / `MOTHERCORE_OVERLAY_STYLE`: `classic` (Full), `wide` (Medium),
    /// `mini` (Small); aliases `full`, `medium`, `small` are accepted, and `steam`, Medium's
    /// value until 0.3.6-beta, which settings and launcher files of that time still hold.
    pub fn of(value: &str) -> Style {
        match value.trim().to_ascii_lowercase().as_str() {
            "wide" | "medium" | "steam" => Style::Wide,
            "mini" | "small" => Style::Mini,
            _ => Style::Classic,
        }
    }

    /// The value `settings.ini` and `MOTHERCORE_OVERLAY_STYLE` keep for it.
    pub fn value(self) -> &'static str {
        match self {
            Style::Classic => "classic",
            Style::Wide => "wide",
            Style::Mini => "mini",
        }
    }
}

/// Set from the in-game settings menu (`overlay_style`); 0 follows `MOTHERCORE_OVERLAY_STYLE`.
static STYLE: AtomicU32 = AtomicU32::new(0);

/// Sets the overlay style at once from the settings menu (0: follow the environment/default).
pub fn set_style(style: Style) {
    STYLE.store(match style {
        Style::Classic => 1,
        Style::Wide => 2,
        Style::Mini => 3,
    }, Ordering::Relaxed);
}

/// The overlay style: the in-game menu's choice, else `MOTHERCORE_OVERLAY_STYLE` (default Classic).
pub fn style() -> Style {
    match STYLE.load(Ordering::Relaxed) {
        1 => Style::Classic,
        2 => Style::Wide,
        3 => Style::Mini,
        _ => Style::of(&std::env::var("MOTHERCORE_OVERLAY_STYLE").unwrap_or_default()),
    }
}

/// Applies the shared `settings.ini` overlay keys at startup: `overlay_style`
/// (`classic`/`wide`/`mini`) and `perf_overlay` (off/on or legacy `mini`).
/// A `MOTHERCORE_OVERLAY_STYLE` that chooses ([`env_chooses_style`]; the
/// launcher sets it only for a Play whose settings file it cannot find) goes
/// first: the file's style is then not applied. The in-game menu still changes the style at once ([`set_style`])
/// and keeps it in the file.
pub fn configure(overlay_style: Option<&str>, perf_overlay: Option<&str>) {
    let env = std::env::var("MOTHERCORE_OVERLAY_STYLE").ok();
    let env_chosen = env_chooses_style(env.as_deref());
    if let Some(style) = start_style(env_chosen, overlay_style, perf_overlay) {
        set_style(style);
    } else if let Some(file) = overlay_style.filter(|file| env_chosen && Style::of(file) != style()) {
        tracing::info!(
            env = env.as_deref().unwrap_or_default(),
            file,
            "overlay: MOTHERCORE_OVERLAY_STYLE goes first; settings.ini overlay_style not applied"
        );
    }
    if let Some(value) = perf_overlay {
        let size = match value.trim().to_ascii_lowercase().as_str() {
            "" | "0" | "off" | "false" | "no" => Size::Off,
            "mini" | "small" => Size::Small,
            _ => Size::Medium,
        };
        set_start_size(size);
    }
}

/// Whether `MOTHERCORE_OVERLAY_STYLE` chooses the style: set, and neither blank
/// nor `default`.
fn env_chooses_style(value: Option<&str>) -> bool {
    value.map(str::trim).is_some_and(|v| !v.is_empty() && !v.eq_ignore_ascii_case("default"))
}

/// The style the shared file keys set at startup: none when the environment
/// chooses (`env_chosen`); else a legacy `perf_overlay` of `mini`/`small`
/// (Small), else `overlay_style`, else a legacy `perf_overlay` of `medium`
/// (Medium).
fn start_style(env_chosen: bool, overlay_style: Option<&str>, perf_overlay: Option<&str>) -> Option<Style> {
    if env_chosen {
        return None;
    }
    let legacy = perf_overlay.map(|v| v.trim().to_ascii_lowercase());
    match legacy.as_deref() {
        Some("mini" | "small") => Some(Style::Mini),
        _ if overlay_style.is_some() => overlay_style.map(Style::of),
        Some("medium") => Some(Style::Wide),
        _ => None,
    }
}

/// Sets the initial panel size from shared settings without counting F9 presses.
pub fn set_start_size(size: Size) {
    let _sampler = sampler::lock();
    TOGGLES.store(size as u32, Ordering::Release);
    if size == Size::Off {
        super::hide_corner();
    }
    super::painted::sized(size);
}

/// The effective size after resolving the Small (`mini`) mode: an active Mini style always
/// draws the painted one-line panel.
pub(crate) fn effective_size() -> Size {
    let size = size();
    if size != Size::Off && style() == Style::Mini { Size::Small } else { size }
}

impl Size {
    pub fn of(n: u32) -> Size {
        match n % 3 {
            1 => Size::Small,
            2 => Size::Medium,
            _ => Size::Off,
        }
    }
}

/// Presses of F9 so far (the size is this modulo 3, [`Size::of`]), with the environment's start
/// size; [`UNREAD`] until the environment was read.
static TOGGLES: AtomicU32 = AtomicU32::new(UNREAD);
const UNREAD: u32 = u32::MAX;

/// [`TOGGLES`], read from the environment the first time.
fn toggles() -> u32 {
    let t = TOGGLES.load(Ordering::Acquire);
    if t != UNREAD {
        return t;
    }
    let start = match std::env::var("MOTHERCORE_PERF_OVERLAY").unwrap_or_default().trim().to_ascii_lowercase().as_str() {
        "" | "0" | "off" => Size::Off,
        "mini" | "small" => Size::Small,
        _ => Size::Medium,
    };
    let _ = TOGGLES.compare_exchange(UNREAD, start as u32, Ordering::AcqRel, Ordering::Acquire);
    TOGGLES.load(Ordering::Acquire)
}

/// The panel's size now.
pub fn size() -> Size {
    Size::of(toggles())
}

/// The panel's corner on screen (`MOTHERCORE_PANEL_POSITION`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Corner {
    TopLeft = 0,
    TopRight = 1,
    BottomLeft = 2,
    BottomRight = 3,
}

impl Corner {
    pub fn of(value: &str) -> Corner {
        match value.trim().to_ascii_lowercase().as_str() {
            "top-right" | "topright" | "tr" => Corner::TopRight,
            "bottom-left" | "bottomleft" | "bl" => Corner::BottomLeft,
            "bottom-right" | "bottomright" | "br" => Corner::BottomRight,
            _ => Corner::TopLeft,
        }
    }

    pub fn value(self) -> &'static str {
        match self {
            Corner::TopLeft => "top-left",
            Corner::TopRight => "top-right",
            Corner::BottomLeft => "bottom-left",
            Corner::BottomRight => "bottom-right",
        }
    }
}

/// Sentinel for `PANEL_KEY`: 0 = follow `MOTHERCORE_PANEL_KEY` (default F9), 0xFF = disabled.
static PANEL_KEY: AtomicU32 = AtomicU32::new(0);
/// 0 = follow `MOTHERCORE_PANEL_POSITION`, 1..=4 = explicit corner.
static CORNER: AtomicU32 = AtomicU32::new(0);
/// 0 = follow `MOTHERCORE_OVERLAY_OPACITY`, 40..=100 = explicit percent.
static OPACITY: AtomicU32 = AtomicU32::new(0);
/// 0 = follow `MOTHERCORE_PERF_HW_LINE` (default on), 1 = off, 2 = on.
static HW_LINE: AtomicU32 = AtomicU32::new(0);

/// Parses a function-key shortcut (`f1`..`f12`, excluding reserved `f10`) or `off`/`none`/`0`.
/// Returns `Ok(None)` when disabled, `Ok(Some(vk))` for a valid key, or `Err` on unknown input.
pub fn parse_panel_key(value: &str) -> Result<Option<u8>, ()> {
    let trimmed = value.trim().to_ascii_lowercase();
    if trimmed.is_empty() || trimmed == "default" {
        return Ok(Some(0x78)); // F9
    }
    if matches!(trimmed.as_str(), "off" | "none" | "0" | "disabled") {
        return Ok(None);
    }
    if let Some(num) = trimmed.strip_prefix('f').and_then(|s| s.parse::<u8>().ok()) {
        if (1..=12).contains(&num) && num != 10 {
            return Ok(Some(0x70 + (num - 1)));
        }
    }
    Err(())
}

/// Sets the performance overlay shortcut key live (`None` disables the hotkey).
pub fn set_panel_key(vk: Option<u8>) {
    let encoded = match vk {
        None => 0xFF,
        Some(0x79) => 0x78, // F10 stays reserved for the settings menu
        Some(k) => u32::from(k),
    };
    PANEL_KEY.store(encoded, Ordering::Relaxed);
}

/// Active virtual-key code for the performance overlay shortcut (`None` when disabled).
pub fn panel_key_vk() -> Option<u8> {
    match PANEL_KEY.load(Ordering::Relaxed) {
        0xFF => None,
        0 => {
            let env = std::env::var("MOTHERCORE_PANEL_KEY").unwrap_or_default();
            parse_panel_key(&env).unwrap_or(Some(0x78))
        }
        vk => Some(vk as u8),
    }
}

/// Sets the panel corner live.
pub fn set_corner(corner: Corner) {
    CORNER.store(corner as u32 + 1, Ordering::Relaxed);
}

/// Active panel corner (in-game override, else `MOTHERCORE_PANEL_POSITION`, default top-left).
pub fn corner() -> Corner {
    match CORNER.load(Ordering::Relaxed) {
        1 => Corner::TopLeft,
        2 => Corner::TopRight,
        3 => Corner::BottomLeft,
        4 => Corner::BottomRight,
        _ => Corner::of(&std::env::var("MOTHERCORE_PANEL_POSITION").unwrap_or_default()),
    }
}

/// Parses an opacity value (`40`..`100`, `85%`, or `0.40`..`1.00`), clamped to `40..=100`.
pub fn parse_opacity(value: &str) -> Option<u8> {
    let trimmed = value.trim().trim_end_matches('%').trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(n) = trimmed.parse::<u32>() {
        return Some(n.clamp(40, 100) as u8);
    }
    if let Ok(f) = trimmed.parse::<f32>() {
        if f.is_finite() {
            let pct = if f <= 1.0 { (f * 100.0).round() } else { f.round() };
            return Some((pct as i32).clamp(40, 100) as u8);
        }
    }
    None
}

/// Sets overlay background opacity percent live (clamped to `40..=100`).
pub fn set_opacity_percent(pct: u8) {
    OPACITY.store(u32::from(pct.clamp(40, 100)), Ordering::Relaxed);
}

/// Active overlay background opacity percent (`40..=100`, default `80`).
pub fn opacity_percent() -> u8 {
    match OPACITY.load(Ordering::Relaxed) {
        0 => std::env::var("MOTHERCORE_OVERLAY_OPACITY")
            .ok()
            .and_then(|v| parse_opacity(&v))
            .unwrap_or(80),
        v => v as u8,
    }
}

/// Toggles the hardware/driver info line in the performance overlay live.
pub fn set_hw_line_enabled(enabled: bool) {
    HW_LINE.store(if enabled { 2 } else { 1 }, Ordering::Relaxed);
}

/// Whether the hardware/driver info line is shown in the performance overlay (default `true`).
pub fn hw_line_enabled() -> bool {
    match HW_LINE.load(Ordering::Relaxed) {
        1 => false,
        2 => true,
        _ => !matches!(
            std::env::var("MOTHERCORE_PERF_HW_LINE")
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase()
                .as_str(),
            "0" | "off" | "false" | "no"
        ),
    }
}

/// Whether the overlay hotkey is held, as last seen.
static HELD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Overlay hotkey seen held or not (by the title's input or by [`poll_key`]): a press shows the next size.
pub fn key(held: bool) {
    if HELD.swap(held, Ordering::AcqRel) != held && held {
        toggle();
    }
}

/// Overlay hotkey read while the game's window has the focus, at most every [`POLL_EVERY_MS`]: the title does not
/// poll its input at every moment (at the start, while it loads), and a press then was lost. (A
/// press is held for longer than that, and the queries are system calls: not made at each present.)
fn poll_key() {
    let Some(vk) = panel_key_vk() else {
        return;
    };
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    static LAST: AtomicU64 = AtomicU64::new(0);
    let now = START.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64 + 1;
    let last = LAST.load(Ordering::Relaxed);
    if last != 0 && now - last < POLL_EVERY_MS {
        return;
    }
    LAST.store(now, Ordering::Relaxed);
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    let mut pid = 0u32;
    // SAFETY: plain queries of the foreground window and the key's state.
    let ours = unsafe {
        let window = GetForegroundWindow();
        !window.is_invalid() && GetWindowThreadProcessId(window, Some(&mut pid)) != 0 && pid == std::process::id()
    };
    if ours {
        // SAFETY: as above.
        key(unsafe { GetAsyncKeyState(i32::from(vk)) } as u16 & 0x8000 != 0);
    }
}

/// The time between two readings of F9 by [`poll_key`].
const POLL_EVERY_MS: u64 = 50;

/// The next size: small, medium, off, and small again.
pub fn toggle() {
    toggles();
    // Under the sampler's lock, so that a panel being made as it is hidden
    // is not shown after.
    let _sampler = sampler::lock();
    let now = Size::of(TOGGLES.fetch_add(1, Ordering::AcqRel).wrapping_add(1));
    if now == Size::Off {
        super::hide_corner();
    }
    super::painted::sized(now);
}

/// Shows the panel at `size` from now on (the settings menu): as F9 would after enough presses.
pub fn set_size(size: Size) {
    let t = toggles();
    let _sampler = sampler::lock();
    let ahead = (size as u32 + 3 - t % 3) % 3;
    if ahead == 0 {
        return;
    }
    TOGGLES.store(t + ahead, Ordering::Release);
    if size == Size::Off {
        super::hide_corner();
    }
    super::painted::sized(size);
}

/// Sessions of the panel so far: one more each time it shows after being off, so that its history
/// starts anew then but not from size to size.
fn session(t: u32) -> u32 {
    // Each round of three presses is one session; the start size counts as the first round's.
    t / 3
}

/// Whether a frame-generation rate is counted from frames actually shown, or
/// figured from the title's rate and a multiplier. Only [`ShownRate::Exact`]
/// may be shown as a plain count; a [`ShownRate::Estimated`] one is labelled
/// as such wherever it is shown ([`shown_text`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum ShownRate {
    /// Counted from a monotonic total of frames actually shown, over the
    /// same while as the title's rate.
    Exact,
    /// The title's rate times the last reported (or configured) multiplier:
    /// no total of frames shown is available on this path, so the product
    /// is an estimate, never presented as a count.
    Estimated,
}

/// Who presents the generated pictures now, hence whose monotonic total (if
/// any) the exact rate is counted from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum GenerationSource {
    /// This layer presents every picture itself: the overlay's presents
    /// count ([`presents`]) is the exact total.
    Layer,
    /// AMD's swap chain presents them: its callback count
    /// (`crate::fsrfg::shown_total`) is the exact total.
    FsrProxy,
    /// Streamline presents them: DLSS-G's per-present account, accumulated
    /// (`crate::slfg::shown_total`), is the exact total of its presents.
    Streamline,
    /// Intel's swap chain presents them: its status after each present,
    /// accumulated (`crate::xefg::shown_total`), is the exact total.
    Xess,
}

/// Frame generation now: frames shown for each of the title's (0: off), its name, whether it is
/// AMD's (one added to each), who presents the generated frames, and whether
/// a rate made from them is counted or estimated. Our presents count only the
/// title's own pictures under Streamline, XeSS and AMD's swap chain; on those
/// paths the exact rate comes from that presenter's own total, where it has
/// one.
pub(super) fn generation() -> (u32, &'static str, bool, GenerationSource, ShownRate) {
    // Intel's swap chain (`crate::xefg`) shows this many pictures for each the layer presents,
    // and says after each present how many it showed.
    if let Some((_, shown)) = crate::xefg::status() {
        return (shown, "XeSS", false, GenerationSource::Xess, ShownRate::Exact);
    }
    if crate::slfg::live() {
        let n = crate::slfg::shown_per_frame();
        // DLSS-G's count is its own account of its presents; with OptiScaler
        // beside the title the generated frames are its generator's, and
        // that count is not theirs (`crate::slfg`'s refused comment), so the
        // screen rate from it is not exact then.
        let kind = if crate::mfg::optiscaler().is_some() { ShownRate::Estimated } else { ShownRate::Exact };
        return if n > 1 {
            (n, "DLSS", false, GenerationSource::Streamline, kind)
        } else {
            (0, "", false, GenerationSource::Streamline, ShownRate::Exact)
        };
    }
    match crate::dlssfg::running() {
        Some(g) => {
            let amd = matches!(g, crate::dlssfg::Generator::Fsr | crate::dlssfg::Generator::Ditto);
            // Under AMD's swap chain only the title's own pictures are presented by the layer;
            // AMD's shows the generated ones besides, and counts every one it shows.
            let source = if g == crate::dlssfg::Generator::Fsr && crate::fsrfg::proxy() {
                GenerationSource::FsrProxy
            } else {
                GenerationSource::Layer
            };
            (crate::dlssfg::generated_each() + 1, g.name(), amd, source, ShownRate::Exact)
        }
        None => (0, "", false, GenerationSource::Layer, ShownRate::Exact),
    }
}

/// The rate between two readings of a monotonic total: the count's rise over
/// the time between them. `None` at the first reading there is both of (one
/// sample, or the same instant), and where the total went backwards (made
/// anew, or reset): the caller takes that reading as its new baseline and
/// shows nothing until the next pair, rather than a rate over a negative or
/// stale stretch.
fn rate_between(first: (std::time::Instant, u64), second: (std::time::Instant, u64)) -> Option<f64> {
    let secs = second.0.duration_since(first.0).as_secs_f64();
    if secs <= 0.0 || second.1 < first.1 {
        return None;
    }
    Some((second.1 - first.1) as f64 / secs)
}

/// A shown rate as it is written: a plain count when it was counted, with an
/// `est.` suffix when it was figured from a multiplier.
pub(super) fn shown_text(rate: f64, kind: ShownRate) -> String {
    match kind {
        ShownRate::Exact => format!("{rate:.0}"),
        ShownRate::Estimated => format!("{rate:.0} est."),
    }
}

/// Generated pictures dropped, as written: the layer's own count where it
/// has one (a real 0 included), `N/A` where its SDK gives no drop count.
pub(super) fn dropped_text(dropped: Option<u64>) -> String {
    dropped.map_or_else(|| "N/A".to_owned(), |n| n.to_string())
}

/// A size as 16 bits of width over 16 of height (a side of up to 65,535).
fn pack([width, height]: [u32; 2]) -> u64 {
    (u64::from(width.min(0xFFFF)) << 16) | u64::from(height.min(0xFFFF))
}

fn unpack(packed: u64) -> [u32; 2] {
    [((packed >> 16) & 0xFFFF) as u32, (packed & 0xFFFF) as u32]
}

/// The upscaler's scale: the square root of the render's area over `to`'s
/// area, whole percent. `None` where `to` has no area.
fn render_scale_percent(render: [u32; 2], to: [u32; 2]) -> Option<u32> {
    if to[0] == 0 || to[1] == 0 {
        return None;
    }
    let area = (f64::from(render[0]) * f64::from(render[1])) / (f64::from(to[0]) * f64::from(to[1]));
    Some((area.sqrt() * 100.0).round() as u32)
}

/// The upscaler's last dispatch: its render size over its output's (each
/// [`pack`]ed, the output 0 where the upscaler does not say), and the frame
/// it was in.
static UPSCALE: AtomicU64 = AtomicU64::new(0);
static UPSCALE_FRAME: AtomicU64 = AtomicU64::new(0);

/// The swap chain's size, [`pack`]ed: made and resized.
static OUTPUT: AtomicU64 = AtomicU64::new(0);

/// DLSS or FSR upscaled from `render` to `output` (`[0, 0]`: not said) in
/// this frame. Two stores, at each dispatch.
pub(crate) fn note_upscale(render: [u32; 2], output: [u32; 2]) {
    UPSCALE.store((pack(render) << 32) | pack(output), Ordering::Relaxed);
    UPSCALE_FRAME.store(crate::frame::current().max(1), Ordering::Relaxed);
}

/// The swap chain was made or resized to `width` x `height`.
pub(crate) fn note_output(width: u32, height: u32) {
    OUTPUT.store(pack([width, height]), Ordering::Relaxed);
}

/// The game's working set and the PC's memory in use and in all: three
/// counters the system keeps (no walk of the working set, which
/// [`crate::host::private_resident`] is).
fn ram() -> Option<[u64; 3]> {
    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut c = PROCESS_MEMORY_COUNTERS { cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32, ..Default::default() };
    let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    // SAFETY: our own process and sized structures.
    let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) != 0 && GlobalMemoryStatusEx(&mut m) != 0 };
    ok.then(|| [c.WorkingSetSize as u64, m.ullTotalPhys - m.ullAvailPhys, m.ullTotalPhys])
}

/// Swap chain presents so far, on either path (the title's frames, and
/// frame generation's own with them).
static PRESENTS: AtomicU64 = AtomicU64::new(0);

/// A swap chain present was made.
pub(crate) fn presented() {
    PRESENTS.fetch_add(1, Ordering::Relaxed);
}

/// The presents counted so far.
pub(crate) fn presents() -> u64 {
    PRESENTS.load(Ordering::Relaxed)
}

/// The frame line's figures of its last second, as f32 bits (NaN before
/// the first): the card's busy share in percent (NaN too while it is not
/// known), and the megabytes of title memory a frame copied.
static BUSY: AtomicU32 = AtomicU32::new(u32::MAX);
static COPIED: AtomicU32 = AtomicU32::new(u32::MAX);

/// The frame line's figures of the second just counted (`host`'s meter).
pub(crate) fn second(busy_percent: Option<f64>, copied_mb: f64) {
    BUSY.store(
        (busy_percent.unwrap_or(f64::NAN) as f32).to_bits(),
        Ordering::Relaxed,
    );
    COPIED.store((copied_mb as f32).to_bits(), Ordering::Relaxed);
}

pub(crate) use sampler::frame;

#[test]
fn overlay_style_parses_wide_and_defaults_classic() {
    assert_eq!(Style::of("wide"), Style::Wide);
    assert_eq!(Style::of(" Wide "), Style::Wide);
    assert_eq!(Style::of(""), Style::Classic);
    assert_eq!(Style::of("classic"), Style::Classic);
    assert_eq!(Style::of("other"), Style::Classic);
    // Medium's value until 0.3.6-beta: still Medium, not the Full HUD.
    assert_eq!(Style::of("steam"), Style::Wide);
    assert_eq!(Style::of(" Steam "), Style::Wide);
}

#[test]
fn launcher_overlay_style_goes_before_the_file() {
    assert!(env_chooses_style(Some("wide")));
    assert!(!env_chooses_style(None));
    assert!(!env_chooses_style(Some("  ")));
    assert!(!env_chooses_style(Some("Default")));
    // The environment chooses: neither the file's style nor a legacy size replaces it.
    assert_eq!(start_style(true, Some("mini"), Some("mini")), None);
    assert_eq!(start_style(true, Some("classic"), None), None);
    // No choice in the environment: the file, as before.
    assert_eq!(start_style(false, Some("wide"), None), Some(Style::Wide));
    assert_eq!(start_style(false, Some("wide"), Some("mini")), Some(Style::Mini));
    assert_eq!(start_style(false, None, Some("medium")), Some(Style::Wide));
    assert_eq!(start_style(false, Some("classic"), Some("medium")), Some(Style::Classic));
    assert_eq!(start_style(false, None, Some("1")), None);
    assert_eq!(start_style(false, None, None), None);
    for style in [Style::Classic, Style::Wide, Style::Mini] {
        assert_eq!(Style::of(style.value()), style);
    }
}

/// Frame times (ms) for the 1% low, 0.1% low, and longest frame. Both F9
/// panels use the mean duration of the slowest fraction of title frames.
pub(super) fn frame_lows(times: impl ExactSizeIterator<Item = f32>) -> Option<[f32; 3]> {
    let count = times.len();
    if count < 100 {
        return None;
    }
    let mut samples: Vec<_> = times.collect();
    let one = count.div_ceil(100);
    let tenth = count.div_ceil(1000);
    let descending = |a: &f32, b: &f32| b.total_cmp(a);
    samples.select_nth_unstable_by(one - 1, descending);
    let tail = &mut samples[..one];
    tail.sort_unstable_by(descending);
    Some([tail.iter().sum::<f32>() / one as f32, tail[..tenth].iter().sum::<f32>() / tenth as f32, tail[0]])
}

#[cfg(test)]
#[test]
fn frame_lows_match_the_sorted_tail_across_cutoffs_and_ties() {
    for n in [0usize, 99, 100, 101, 200, 999, 1000, 1001, 3600] {
        let mut times: Vec<_> = (0..n).map(|i| (i * 37 % 53 + 5) as f32).collect();
        let got = frame_lows(times.iter().copied());
        if n < 100 {
            assert_eq!(got, None);
            continue;
        }
        times.sort_by(|a, b| b.total_cmp(a));
        let mean = |k: usize| times[..k].iter().sum::<f32>() / k as f32;
        assert_eq!(got, Some([mean(n.div_ceil(100)), mean(n.div_ceil(1000)), times[0]]));
    }
}

#[test]
fn a_rate_is_the_totals_rise_over_the_time_between_two_readings() {
    use std::time::{Duration, Instant};
    let t0 = Instant::now();
    // 240 pictures in the second between the readings: 240 a second.
    assert_eq!(rate_between((t0, 100), (t0 + Duration::from_secs(1), 340)), Some(240.0));
    // Nothing shown in the while: a real 0 a second, not none.
    assert_eq!(rate_between((t0, 340), (t0 + Duration::from_millis(500), 340)), Some(0.0));
    // One reading only (the same instant twice): no rate yet.
    assert_eq!(rate_between((t0, 340), (t0, 340)), None);
    // The total went backwards (made anew, or reset): no rate over it; the
    // later reading is the caller's new baseline.
    assert_eq!(rate_between((t0, 340), (t0 + Duration::from_secs(1), 12)), None);
    // And from that baseline on, a rate again.
    assert_eq!(rate_between((t0 + Duration::from_secs(1), 12), (t0 + Duration::from_secs(2), 132)), Some(120.0));
}

#[test]
fn only_a_counted_rate_is_written_without_est() {
    assert_eq!(shown_text(120.0, ShownRate::Exact), "120");
    assert_eq!(shown_text(120.0, ShownRate::Estimated), "120 est.");
}

#[test]
fn no_drop_count_is_na_but_a_real_zero_is_zero() {
    assert_eq!(dropped_text(None), "N/A");
    assert_eq!(dropped_text(Some(0)), "0");
    assert_eq!(dropped_text(Some(7)), "7");
}

#[test]
fn render_scale_is_the_square_root_of_the_area_ratio() {
    // 1440p into a 2560x1360 windowed back buffer: wider by area, 103%.
    assert_eq!(render_scale_percent([2560, 1440], [2560, 1360]), Some(103));
    assert_eq!(render_scale_percent([2560, 1440], [2560, 1440]), Some(100));
    // Quality (2/3 on the 16-px grid) of 2560x1440: 1712x960, 67%.
    assert_eq!(render_scale_percent([1712, 960], [2560, 1440]), Some(67));
    assert_eq!(render_scale_percent([1920, 1080], [1920, 0]), None);
    assert_eq!(render_scale_percent([0, 0], [0, 0]), None);
}

mod sampler {
    use std::collections::VecDeque;
    use std::sync::{Mutex, MutexGuard};
    use std::time::{Duration, Instant};

    use super::super::{Band, Panel, Row, Span, Tone};
    use crate::hostmem::{Place, Pool};
    use super::{BUSY, COPIED, Ordering, PRESENTS, Size, TOGGLES, render_scale_percent, session, unpack};

    /// The panel's width in characters with English labels: its values are
    /// laid against it, and [`Panel::fit`] widens the panel when a
    /// translated label needs more. The graph has a bar for each three
    /// pixels of the width before scaling ([`graph`] frames).
    const COLUMNS: u16 = 30;
    /// The frames the graph has bars for at a panel `columns` wide.
    fn graph(columns: u16) -> usize {
        usize::from(columns) * 4
    }
    /// How often the panel is made anew.
    const REFRESH: Duration = Duration::from_millis(250);
    /// The frames the rate and the time are of: the last second's.
    const RATE_OVER_MS: f32 = 1000.0;
    /// The frames the lows and the longest frame are of: the last minute's.
    const LOWS_OVER_MS: f32 = 60_000.0;
    /// The samples of the presents' count the presented rate is over (the
    /// last second's, at [`REFRESH`]).
    const PRESENT_SAMPLES: usize = 5;

    /// What the panel is made from, kept while it shows.
    pub(super) struct Sampler {
        /// The [`session`] it was started in: shown again, it starts anew.
        session: u32,
        last: Instant,
        /// The last frames' times, milliseconds, oldest first.
        times: VecDeque<f32>,
        /// The times of the last [`LOWS_OVER_MS`] of frames, oldest first,
        /// and their sum.
        minute: VecDeque<f32>,
        minute_ms: f32,
        refreshed: Option<Instant>,
        /// The presents' count at the last refreshes, oldest first.
        presents: VecDeque<(Instant, u64)>,
        /// AMD's swap chain's shown total (`crate::fsrfg::shown_total`) at
        /// the last refreshes, oldest first: the exact rate under it.
        fsr_shown: VecDeque<(Instant, u64)>,
        /// Streamline's shown total (`crate::slfg::shown_total`) at the last
        /// refreshes, oldest first: the exact rate under it.
        sl_shown: VecDeque<(Instant, u64)>,
        /// XeSS's shown total (`crate::xefg::shown_total`), likewise.
        xe_shown: VecDeque<(Instant, u64)>,
        /// Who presented the generated pictures at the last refresh: the
        /// samples above are cleared when it changes (frame generation
        /// switched, the swap chain made anew), so no rate is figured over
        /// a stretch spanning the change.
        shown_source: Option<super::GenerationSource>,
        /// The widest the panel was made while it shows: it does not
        /// narrow again as a row comes and goes or a figure loses a digit,
        /// which would move every value at the refresh.
        columns: u16,
    }

    static SAMPLER: Mutex<Option<Sampler>> = Mutex::new(None);

    pub(super) fn lock() -> MutexGuard<'static, Option<Sampler>> {
        SAMPLER.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// One of the title's frames reached the host's present (on either
    /// path).
    pub(crate) fn frame() {
        super::poll_key();
        let size = super::effective_size();
        if size == Size::Off {
            return;
        }
        if size == Size::Small {
            // (The small panel is painted: its record is `painted`'s.)
            super::super::painted::frame(PRESENTS.load(Ordering::Relaxed));
            return;
        }
        let mut held = lock();
        let t = TOGGLES.load(Ordering::Acquire);
        if Size::of(t) != Size::Medium {
            return;
        }
        let now = Instant::now();
        if held.as_ref().is_none_or(|s| s.session != session(t)) {
            *held = Some(Sampler {
                session: session(t),
                last: now,
                times: VecDeque::with_capacity(graph(COLUMNS) + 1),
                minute: VecDeque::new(),
                minute_ms: 0.0,
                refreshed: None,
                presents: VecDeque::with_capacity(PRESENT_SAMPLES + 1),
                fsr_shown: VecDeque::with_capacity(PRESENT_SAMPLES + 1),
                sl_shown: VecDeque::with_capacity(PRESENT_SAMPLES + 1),
                xe_shown: VecDeque::with_capacity(PRESENT_SAMPLES + 1),
                shown_source: None,
                columns: COLUMNS,
            });
        }
        let s = held.as_mut().expect("made above");
        if s.refreshed.is_some() {
            let ms = now.duration_since(s.last).as_secs_f32() * 1000.0;
            s.times.push_back(ms);
            while s.times.len() > graph(s.columns) {
                s.times.pop_front();
            }
            s.minute.push_back(ms);
            s.minute_ms += ms;
            while s.minute.len() > 1 && s.minute_ms - s.minute[0] >= LOWS_OVER_MS {
                s.minute_ms -= s.minute.pop_front().unwrap_or(0.0);
            }
        }
        s.last = now;
        if s.refreshed.is_some_and(|at| now.duration_since(at) < REFRESH) {
            return;
        }
        s.refreshed = Some(now);
        let source = super::generation().3;
        if s.shown_source != Some(source) {
            s.shown_source = Some(source);
            s.presents.clear();
            s.fsr_shown.clear();
            s.sl_shown.clear();
            s.xe_shown.clear();
        }
        s.presents.push_back((now, PRESENTS.load(Ordering::Relaxed)));
        if s.presents.len() > PRESENT_SAMPLES {
            s.presents.pop_front();
        }
        // The other presenters' monotonic totals, sampled at the same
        // refreshes (loads only: each total is left to its owner's count).
        s.fsr_shown.push_back((now, crate::fsrfg::shown_total()));
        if s.fsr_shown.len() > PRESENT_SAMPLES {
            s.fsr_shown.pop_front();
        }
        s.sl_shown.push_back((now, crate::slfg::shown_total()));
        if s.sl_shown.len() > PRESENT_SAMPLES {
            s.sl_shown.pop_front();
        }
        s.xe_shown.push_back((now, crate::xefg::shown_total()));
        if s.xe_shown.len() > PRESENT_SAMPLES {
            s.xe_shown.pop_front();
        }
        let snap = s.medium_snapshot();
        match super::style() {
            super::Style::Wide => super::super::painted::show_wide(snap),
            super::Style::Classic | super::Style::Mini => super::super::painted::show_medium(snap),
        }
    }

    fn span(column: u16, text: impl Into<String>, tone: Tone) -> Span {
        Span {
            column,
            text: text.into(),
            tone,
        }
    }

    /// A span that ends at the panel's right edge.
    fn right(text: impl Into<String>, tone: Tone) -> Span {
        let text = text.into();
        span(COLUMNS.saturating_sub(mothercore_core::i18n::display_width(&text) as u16), text, tone)
    }

    /// A row of a label at the left and its value at the right.
    fn line(label: &str, value: impl Into<String>, tone: Tone) -> Row {
        Row {
            band: Band::Plain,
            spans: vec![span(0, label, Tone::Dim), right(value, tone)],
        }
    }

    /// The rate between the oldest and newest of a monotonic total's
    /// samples: none until there are two (the panel just opened, or the
    /// total made anew), never a stale stretch's.
    fn rate_of(samples: &VecDeque<(Instant, u64)>) -> Option<f64> {
        match (samples.front(), samples.back()) {
            (Some(&first), Some(&second)) => super::rate_between(first, second),
            _ => None,
        }
    }

    /// A frame time as the rate it makes and itself, in the columns every
    /// such row shares: "<rate> fps  <time> ms", the time with a decimal
    /// under 100 ms.
    fn rate_and_time(ms: f32) -> String {
        let time = if ms < 99.95 { format!("{ms:.1}") } else { format!("{ms:.0}") };
        format!("{:>3.0} fps {time:>6} ms", 1000.0 / ms.max(0.001))
    }

    fn gb(bytes: u64) -> f64 {
        bytes as f64 / f64::from(1u32 << 30)
    }

    /// A size as the pools' rows give it: GB with a decimal from 1 GB on,
    /// else MB.
    fn size(bytes: u64) -> String {
        if bytes >= 1 << 30 { format!("{:.1} GB", gb(bytes)) } else { format!("{} MB", bytes >> 20) }
    }

    /// A pool's colour, distinct from the others' on the panel's dark
    /// ground.
    fn colour(pool: Pool) -> [u8; 3] {
        match pool {
            Pool::Streamed => [86, 156, 255],
            Pool::Textures => [255, 146, 72],
            Pool::Copies => [96, 206, 124],
            Pool::FedHeap => [236, 206, 76],
            Pool::Geometry => [184, 124, 255],
            Pool::RayTracing => [255, 98, 124],
            Pool::Bind => [80, 214, 214],
            Pool::FrameGen => [244, 124, 206],
            Pool::Sharpen => [140, 232, 176],
            Pool::Upload => [168, 196, 92],
            Pool::ReadBack => [204, 164, 126],
            Pool::Diagnostics => [164, 164, 196],
            Pool::AliasPool => [226, 232, 120],
        }
    }

    /// The rate frame generation presents at, in the head.
    const GENERATED: [u8; 3] = [56, 232, 255];

    /// The free space of the layer's heaps, what is under [`ROW_LEAST`]
    /// together, and the card's memory no pool names.
    const FREE: [u8; 3] = [66, 153, 225];
    const OTHER: [u8; 3] = [72, 187, 120];
    const UNNAMED: [u8; 3] = [100, 116, 139];

    /// A pool with less than this on the card has no row of its own.
    const ROW_LEAST: u64 = 64 << 20;

    /// The card's memory by the layer's pools, under the `VRAM` row: a bar
    /// of the pools and the free space of the layer's heaps stacked,
    /// largest first, and the memory no pool names after them, on a scale
    /// whose whole width is the larger of `budget` and `used` (or of what
    /// the pools hold), with a mark at the budget; then, largest first, a
    /// row for each of these of [`ROW_LEAST`] or more, its name in its
    /// colour and its size, with a bar of its share of the same scale
    /// under it; the smaller ones, whatever they are, in one row.
    fn memory(rows: &mut Vec<Row>, budget: u64, used: u64) {
        let a = crate::hostmem::now();
        let mut parts: Vec<(&str, u64, [u8; 3])> =
            a.largest(Place::Card).into_iter().map(|(p, bytes)| (p.name(), bytes, colour(p))).collect();
        if a.free[Place::Card as usize] > 0 {
            parts.push((mothercore_core::i18n::text("perf.heaps_free"), a.free[Place::Card as usize], FREE));
        }
        parts.sort_by_key(|&(_, bytes, _)| std::cmp::Reverse(bytes));
        let named = a.total(Place::Card);
        let unnamed = used.saturating_sub(named);
        let scale = budget.max(used).max(named).max(1);
        let share = |bytes: u64| (u128::from(bytes) * u128::from(u16::MAX) / u128::from(scale)) as u16;
        let meter = |parts: Vec<(u16, [u8; 3])>, mark: Option<u16>, thick: u8| Row {
            band: Band::Meter { parts, mark, thick },
            spans: Vec::new(),
        };
        let stacked = parts.iter().map(|&(_, bytes, c)| (share(bytes), c)).chain([(share(unnamed), UNNAMED)]).collect();
        rows.push(meter(stacked, Some(share(budget)), 4));
        if unnamed > 0 {
            let at = parts.iter().position(|p| p.1 < unnamed).unwrap_or(parts.len());
            parts.insert(at, (mothercore_core::i18n::text("perf.unnamed_vram"), unnamed, UNNAMED));
        }
        let small: u64 = parts.iter().filter(|p| p.1 < ROW_LEAST).map(|p| p.1).sum();
        parts.retain(|p| p.1 >= ROW_LEAST);
        if small > 0 {
            parts.push((mothercore_core::i18n::text("perf.smaller_pools"), small, OTHER));
        }
        for (name, bytes, c) in parts {
            // The remainder's name in the panel's dim tone: its colour is
            // dimmer, as its bar's place is.
            let tone = if c == UNNAMED { Tone::Dim } else { Tone::Rgb(c) };
            let spans = vec![span(0, name, tone), right(size(bytes), Tone::Text)];
            rows.push(Row { band: Band::Plain, spans });
            rows.push(meter(vec![(share(bytes), c)], None, 2));
        }
    }

    impl Sampler {
        fn medium_snapshot(&self) -> super::super::painted::medium::MediumSnapshot {
            let (mut n, mut sum) = (0u32, 0.0f32);
            for &ms in self.times.iter().rev() {
                if sum >= RATE_OVER_MS {
                    break;
                }
                (n, sum) = (n + 1, sum + ms);
            }
            let fps = if n > 0 { f64::from(n) * 1000.0 / f64::from(sum.max(0.001)) } else { 0.0 };
            let frame_ms = if n > 0 { f64::from(sum) / f64::from(n) } else { 0.0 };
            let (each, _, _, source, kind) = super::generation();
            let shown_fps = if each <= 1 || n == 0 {
                None
            } else {
                use super::{GenerationSource, ShownRate};
                match (source, kind) {
                    // Counted from the presenter's own monotonic total, over
                    // the same samples as the title's presents.
                    (GenerationSource::FsrProxy, _) => rate_of(&self.fsr_shown),
                    (GenerationSource::Streamline, ShownRate::Exact) => rate_of(&self.sl_shown),
                    (GenerationSource::Xess, _) => rate_of(&self.xe_shown),
                    (GenerationSource::Layer, _) => rate_of(&self.presents),
                    // No total of frames shown reaches us (Streamline with
                    // OptiScaler): the title's rate times the multiplier,
                    // which the panel labels an estimate.
                    _ => Some(fps * f64::from(each)),
                }
            };
            let low1_fps = super::frame_lows(self.minute.iter().copied()).map_or(0.0, |[one, _, _]| 1000.0 / f64::from(one.max(0.001)));
            let mut sorted: Vec<f32> = self.times.iter().copied().collect();
            sorted.sort_by(f32::total_cmp);
            let median = sorted.get(sorted.len() / 2).copied().unwrap_or(0.0);
            let longest = self.times.iter().copied().fold(0.0f32, f32::max);
            let stable = n > 0 && (median <= 0.1 || longest <= median * 1.45);
            let (cpu_name, gpu_name) = crate::overlay::sensors::hardware();
            let reading = crate::overlay::sensors::latest().unwrap_or_default();
            let busy = f32::from_bits(BUSY.load(Ordering::Relaxed));
            let gpu_pct = reading.gpu.or((!busy.is_nan()).then_some(busy));
            let (ram_used_gb, ram_total_gb) = super::ram()
                .map(|[game, _used, total]| (gb(game), gb(total)))
                .unwrap_or((gb(crate::host::private_bytes()), 0.0));
            // Local segment CurrentUsage / Budget, plus the card's physical
            // DedicatedVideoMemory. Shared (non-local) usage is queried by
            // DXGI separately and is not added to the local numerator.
            let (vram_used_gb, vram_budget_gb, vram_physical_gb) = crate::host::host()
                .and_then(|h| {
                    let g = h.video_memory_groups()?;
                    Some((gb(g[0][1]), gb(g[0][0]), gb(h.adapter_memory())))
                })
                .unwrap_or((0.0, 0.0, 0.0));
            let a = crate::hostmem::now();
            let mut tex_b = 0u64;
            let mut geo_b = 0u64;
            let mut oth_b = 0u64;
            for (p, bytes) in a.largest(Place::Card) {
                match p {
                    Pool::Textures | Pool::Streamed => tex_b += bytes,
                    Pool::Geometry | Pool::RayTracing => geo_b += bytes,
                    _ => oth_b += bytes,
                }
            }
            let named = tex_b + geo_b + oth_b;
            let vram_used_bytes = (vram_used_gb * f64::from(1u32 << 30)) as u64;
            let oth_total = oth_b + vram_used_bytes.saturating_sub(named);
            let output = unpack(super::OUTPUT.load(Ordering::Relaxed));
            let upscale_at = super::UPSCALE_FRAME.load(Ordering::Relaxed);
            let render = if upscale_at != 0 && crate::frame::current().saturating_sub(upscale_at) < 120 {
                unpack(super::UPSCALE.load(Ordering::Relaxed) >> 32)
            } else {
                [0, 0]
            };
            let dlss_name = crate::dlss::panel_name();
            let dlss_on = dlss_name.as_deref().is_some_and(|n| n.to_ascii_uppercase().contains("DLSS"));
            let profile_label = crate::profile::current().label().to_ascii_uppercase();
            let rt_on = crate::bvh::hooked();
            let antilag_on = crate::antilag::panel_status().is_some_and(|(on, _)| on);
            let [_, _, pso_active, pso_being_made] = crate::pipeline::host_counts();
            super::super::painted::medium::MediumSnapshot {
                fps,
                shown_fps,
                shown_estimated: kind == super::ShownRate::Estimated,
                fg_dropped: crate::dlssfg::dropped_generated(),
                frame_ms,
                low1_fps,
                series_s: crate::console::current() == crate::console::Console::SeriesS,
                profile_label,
                upscaler: dlss_name.unwrap_or_default(),
                pso_active,
                pso_being_made,
                stable,
                counted: n > 0,
                times: self.times.iter().copied().collect(),
                cpu_name,
                cpu_pct: reading.cpu,
                cpu_mhz: reading.cpu_mhz,
                gpu_name,
                gpu_pct,
                gpu_mhz: reading.gpu_mhz,
                gpu_celsius: reading.gpu_celsius,
                ram_used_gb,
                ram_total_gb,
                vram_used_gb,
                vram_budget_gb,
                vram_physical_gb,
                vram_textures_gb: gb(tex_b),
                vram_geometry_gb: gb(geo_b),
                vram_other_gb: gb(oth_total),
                output_w: output[0],
                output_h: output[1],
                render_w: render[0],
                render_h: render[1],
                hdr: crate::hdr::hdr_active(),
                rt_on,
                dlss_on,
                antilag_on,
                height: output[1].max(720),
            }
        }

        #[allow(dead_code)]
        fn panel(&self) -> Panel {
            // The title's frames: the last second's rate, large, and its
            // frame time; after the rate, in brackets, what the swap chain
            // was given while frame generation runs.
            let (mut n, mut sum) = (0u32, 0.0f32);
            for &ms in self.times.iter().rev() {
                if sum >= RATE_OVER_MS {
                    break;
                }
                (n, sum) = (n + 1, sum + ms);
            }
            let (each, _, _, source, kind) = super::generation();
            let title_fps = if sum > 0.0 { f64::from(n) * 1000.0 / f64::from(sum) } else { 0.0 };
            let shown = if each <= 1 || n == 0 {
                None
            } else {
                use super::{GenerationSource, ShownRate};
                match (source, kind) {
                    // Counted from the presenter's own monotonic total.
                    (GenerationSource::FsrProxy, _) => rate_of(&self.fsr_shown),
                    (GenerationSource::Streamline, ShownRate::Exact) => rate_of(&self.sl_shown),
                    (GenerationSource::Xess, _) => rate_of(&self.xe_shown),
                    (GenerationSource::Layer, _) => rate_of(&self.presents),
                    // No total reaches us: the title's rate times the
                    // multiplier, labelled estimated below.
                    _ => Some(title_fps * f64::from(each)),
                }
            };
            let longest = self.times.iter().copied().fold(0.0f32, f32::max);
            let mut head = Vec::new();
            if n > 0 {
                let rate = format!("{:.0}", n as f32 * 1000.0 / sum);
                let mut after = rate.chars().count() as u16 * 2 + 1;
                head.push(span(0, rate, Tone::Fixed));
                if let Some(shown) = shown {
                    let shown = format!("({})", super::shown_text(shown, kind));
                    let width = shown.chars().count() as u16;
                    head.push(span(after, shown, Tone::Rgb(GENERATED)));
                    after += width + 1;
                }
                head.push(span(after, "FPS", Tone::Fixed));
                head.push(right(format!("{:.1} ms", sum / n as f32), Tone::Value));
            } else {
                head.push(span(0, "-", Tone::Dim));
                head.push(span(3, "FPS", Tone::Dim));
            }
            let mut rows = vec![
                Row {
                    band: Band::Title,
                    spans: vec![span(0, concat!("MOTHERCORE ", env!("CARGO_PKG_VERSION")), Tone::Fixed)],
                },
                Row {
                    band: Band::Plain,
                    spans: vec![span(0, "SYSTEM PERFORMANCE HUD", Tone::Dim)],
                },
                Row { band: Band::Head, spans: head },
            ];
            // The processor and the card, short, so a screenshot says what it was taken on.
            let (cpu, gpu) = crate::overlay::sensors::hardware();
            if !cpu.is_empty() || !gpu.is_empty() {
                let fit = |s: String, n: usize| if s.chars().count() > n { s.chars().take(n).collect() } else { s };
                let room = usize::from(COLUMNS) - 1;
                let gpu = fit(gpu, room.saturating_sub(cpu.chars().count().min(room / 2)));
                let cpu = fit(cpu, room - gpu.chars().count());
                rows.push(Row { band: Band::Plain, spans: vec![span(0, cpu, Tone::Dim), right(gpu, Tone::Dim)] });
            }
            // The frames' times, a bar each, the top of the graph the
            // longest (at least 33.3 ms, a frame at 30 fps); one more than
            // half again as long as the median is a hitch.
            let mut sorted: Vec<f32> = self.times.iter().copied().collect();
            sorted.sort_by(f32::total_cmp);
            let median = sorted.get(sorted.len() / 2).copied().unwrap_or(0.0);
            let top = longest.max(1000.0 / 30.0);
            let bars = self
                .times
                .iter()
                .map(|&ms| {
                    let tone = if ms > 1.5 * median { Tone::Fixed } else { Tone::Value };
                    ((ms / top * 255.0).clamp(0.0, 255.0) as u8, tone)
                })
                .collect();
            rows.push(Row {
                band: Band::Bars(bars),
                spans: Vec::new(),
            });
            // The last minute's frames: the slowest hundredth and the
            // slowest thousandth of them, each as the mean of those
            // frames' times (at least one frame), and the longest.
            if let Some([one, tenth, longest]) = super::frame_lows(self.minute.iter().copied()) {
                rows.push(line(mothercore_core::i18n::text("perf.1pct_low"), rate_and_time(one), Tone::Value));
                rows.push(line(mothercore_core::i18n::text("perf.01pct_low"), rate_and_time(tenth), Tone::Value));
                rows.push(line(mothercore_core::i18n::text("perf.longest"), rate_and_time(longest), Tone::Dim));
            } else {
                for key in ["perf.1pct_low", "perf.01pct_low", "perf.longest"] {
                    rows.push(line(mothercore_core::i18n::text(key), "-", Tone::Dim));
                }
            }
            // The processor and the card, as a hardware monitor shows them (`crate::overlay::sensors`):
            // the processor's load and clock, its busiest logical processor, the game's share;
            // the card's load (from the counters, else the frame line's busy share), clock and
            // temperature, its memory clock, fan and power draw. A figure the system does not
            // give is left out, a row with none of its figures too.
            let text = mothercore_core::i18n::text;
            let reading = crate::overlay::sensors::latest().unwrap_or_default();
            let joined = |parts: &[Option<String>]| {
                let parts: Vec<&str> = parts.iter().flatten().map(String::as_str).collect();
                (!parts.is_empty()).then(|| parts.join("  "))
            };
            let pct = |v: Option<f32>| v.map(|v| format!("{v:.0}%"));
            let mhz = |v: Option<f32>| v.map(|v| if v >= 1000.0 { format!("{:.2} GHz", v / 1000.0) } else { format!("{v:.0} MHz") });
            if let Some(cpu) = joined(&[pct(reading.cpu), mhz(reading.cpu_mhz)]) {
                rows.push(line("CPU", cpu, Tone::Value));
            }
            if let Some(core) = reading.cpu_core {
                rows.push(line(text("perf.cpu_core"), format!("{core:.0}%"), if core >= 95.0 { Tone::Fixed } else { Tone::Value }));
            }
            if let Some(game) = reading.cpu_game {
                rows.push(line(text("perf.cpu_game"), format!("{game:.0}%"), Tone::Value));
            }
            let [busy, copied] =
                [&BUSY, &COPIED].map(|v| f32::from_bits(v.load(Ordering::Relaxed)));
            let load = reading.gpu.or((!busy.is_nan()).then_some(busy));
            let celsius = reading.gpu_celsius.map(|c| format!("{c:.0} \u{b0}C"));
            if let Some(gpu) = joined(&[pct(load), mhz(reading.gpu_mhz), celsius]) {
                rows.push(line("GPU", gpu, if reading.gpu_hot { Tone::Fixed } else { Tone::Value }));
            }
            if let Some(clock) = mhz(reading.vram_mhz) {
                rows.push(line(text("perf.vram_clock"), clock, Tone::Value));
            }
            if let Some(rpm) = reading.fan_rpm {
                rows.push(line(text("perf.fan"), format!("{rpm} rpm"), Tone::Value));
            }
            if let Some(power) = pct(reading.power) {
                rows.push(line(text("perf.power"), power, Tone::Value));
            }
            if !copied.is_nan() {
                rows.push(line(text("perf.copies"), format!("{copied:.0} MB/frame"), Tone::Value));
            }
            // What the picture is: the size the game renders at (while
            // DLSS or FSR upscaled in the last 2 s, with its scale: the
            // square root of its area over the output's), the output's size
            // and range, the upscaler with frame generation, and the memory
            // in the PC.
            let output = unpack(super::OUTPUT.load(Ordering::Relaxed));
            let at = super::UPSCALE_FRAME.load(Ordering::Relaxed);
            if at != 0 && crate::frame::current().saturating_sub(at) < 120 {
                let both = super::UPSCALE.load(Ordering::Relaxed);
                let (render, mut to) = (unpack(both >> 32), unpack(both & 0xFFFF_FFFF));
                if to[0] == 0 {
                    to = output;
                }
                let share = render_scale_percent(render, to).map_or_else(String::new, |p| format!(" ({p}%)"));
                rows.push(line(text("perf.render"), format!("{}x{}{share}", render[0], render[1]), Tone::Value));
            }
            if output[0] > 0 {
                let range = if crate::hdr::hdr_active() { "HDR10" } else { "SDR" };
                rows.push(line(text("perf.output"), format!("{}x{} {range}", output[0], output[1]), Tone::Value));
            }
            let mut upscaler = crate::dlss::panel_name().unwrap_or_else(|| text("perf.game_own").to_owned());
            let (each, generator, ..) = super::generation();
            if each > 1 {
                upscaler = format!("{upscaler} + {generator} {} x{each}", text("perf.frame_gen"));
            }
            rows.push(line(text("perf.upscaler"), upscaler, Tone::Value));
            if each > 1 {
                // The layer's own let-go count, or N/A where its SDK gives
                // no drop count (Streamline, XeSS, AMD's swap chain).
                rows.push(line("FG DROPPED", super::dropped_text(crate::dlssfg::dropped_generated()), Tone::Value));
            }
            if let Some([game, used, total]) = super::ram() {
                let detail = mothercore_core::i18n::format(
                    "perf.ram_detail",
                    &[&format!("{:.1}", gb(game)), &format!("{:.1}", gb(used)), &format!("{:.0}", gb(total))],
                );
                let tone = if used * 10 > total * 9 { Tone::Fixed } else { Tone::Value };
                rows.push(line(text("perf.ram"), detail, tone));
            }
            // Memory: the process's committed private memory, labelled
            // Commit, not RAM: it counts pages committed whether in the PC's
            // physical memory or not, so it reads above the resident figure
            // (`crate::host::private_bytes`: one counter, no walk of the
            // working set on the present thread); the card's own memory in
            // use, the target the layer aims to stay under
            // (`crate::cardmem`) and the budget, then that memory by the
            // layer's pools ([`memory`]); and the PC's memory shared with
            // the card once it is used.
            rows.push(line("Commit", format!("{:.1} GB", gb(crate::host::private_bytes())), Tone::Value));
            if let Some(g) = crate::host::host().and_then(|h| h.video_memory_groups()) {
                let over = |group: [u64; 4]| if group[1] > group[0] { Tone::Fixed } else { Tone::Value };
                let target = crate::cardmem::figures().map_or(g[0][0], |f| f.target());
                rows.push(line("VRAM", format!("{:.1} / {:.1} / {:.1} GB", gb(g[0][1]), gb(target), gb(g[0][0])), over(g[0])));
                memory(&mut rows, g[0][0], g[0][1]);
                if g[1][1] >= 1 << 29 {
                    rows.push(line(
                        mothercore_core::i18n::text("perf.shared"),
                        format!("{:.1} / {:.1} GB", gb(g[1][1]), gb(g[1][0])),
                        over(g[1]),
                    ));
                }
            }
            // Host pipelines made and loaded so far; and, while any is being
            // made, those being made now and those queued behind them (the
            // queue's count holds both).
            let [made, loaded, making, waiting] = crate::pipeline::host_counts();
            rows.push(line(mothercore_core::i18n::text("perf.pipelines"), format!("{}", made + loaded), Tone::Value));
            if waiting > 0 {
                let queued = waiting.saturating_sub(making);
                rows.push(line(
                    mothercore_core::i18n::text("perf.compiling"),
                    mothercore_core::i18n::format("perf.compiling_detail", &[&making, &queued]),
                    Tone::Fixed,
                ));
            }
            // NVIDIA Reflex 2 Frame Warp (Latewarp): live warp angle + sub-frame input boost.
            if let Some(lw) = crate::latewarp::panel_status() {
                let (val, tone) = if lw.paused_fg {
                    ("paused (frame gen)".to_owned(), Tone::Dim)
                } else if lw.active {
                    let sub = match lw.subframe_kind {
                        crate::latewarp::SubframeKind::Mouse => format!(" (+{:.2} deg m)", lw.subframe_deg),
                        crate::latewarp::SubframeKind::Stick => format!(" (+{:.2} deg pad)", lw.subframe_deg),
                        crate::latewarp::SubframeKind::None => String::new(),
                    };
                    (format!("{}  {:.2} deg{sub}", mothercore_core::i18n::text("menu.choice.on"), lw.angle_deg), Tone::Value)
                } else {
                    (mothercore_core::i18n::text("menu.choice.off").to_owned(), Tone::Dim)
                };
                rows.push(line("REFLEX WARP", val, tone));
            }
            // AMD Anti-Lag 2: on with the frames it paced, paused while frame generation runs.
            match crate::antilag::panel_status() {
                Some((true, paced)) => {
                    rows.push(line("ANTI-LAG 2", format!("{} ({paced})", mothercore_core::i18n::text("menu.choice.on")), Tone::Value))
                }
                Some((false, _)) => rows.push(line("ANTI-LAG 2", "paused (frame gen)", Tone::Dim)),
                None => rows.push(line("ANTI-LAG 2", mothercore_core::i18n::text("menu.choice.off"), Tone::Dim)),
            }
            Panel { columns: COLUMNS, rows }
        }
    }
}
