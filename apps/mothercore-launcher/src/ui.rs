//! The window: the seven tabs on top (Home, Display, Performance, Picture, Input, Overlay, Advanced),
//! the tools on the left (Mods, PC Setup, Logs), the footer (PLAY), and the work behind them (the update check, the downloads, the
//! update) on threads of their own so that the window is never held.

use std::collections::VecDeque;
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};

use eframe::egui::{self, Align, Align2, Color32, CornerRadius, FontFamily, FontId, Layout, Rect, RichText, Sense, Stroke, StrokeKind, pos2, vec2};

use crate::paths::{self, Ask, GameExe, Kind, Root};
use crate::settings::Settings;
use crate::system::{self, Hardware, RES_SIZES};
use crate::texts::{Lang, fmt, text, text_in};
use crate::update::{self, Progress, Release};
use crate::{deps, mods, optiscaler, options, play, services};

use crate::theme as c;

/// Point sizes of `launcher.ps1` as pixels at 96 DPI (egui scales by the screen's own).
fn pt(points: f32) -> f32 {
    points * 96.0 / 72.0
}
fn body() -> FontId {
    FontId::new(pt(9.75), FontFamily::Proportional)
}
fn title_font() -> FontId {
    FontId::new(pt(10.0), FontFamily::Proportional)
}
fn desc() -> FontId {
    FontId::new(pt(9.0), FontFamily::Proportional)
}
fn small() -> FontId {
    FontId::new(pt(8.25), FontFamily::Proportional)
}
fn cond(points: f32) -> FontId {
    FontId::new(pt(points), FontFamily::Name("cond".into()))
}
fn head_font(points: f32) -> FontId {
    FontId::new(pt(points), FontFamily::Name("head".into()))
}
fn icon(points: f32) -> FontId {
    FontId::new(pt(points), FontFamily::Name("icons".into()))
}

/// The tabs, in one row over the page: id (kept as `last_tab`), text, and the group of F10's menu
/// ([`options::GROUPS`]) whose other options the tab shows after the launcher's own.
const TABS: [(&str, &str, Option<&str>); 7] = [
    ("home", "set_home", None),
    ("display", "set_display", Some(options::GROUPS[0])),
    ("performance", "set_performance", Some(options::GROUPS[1])),
    ("picture", "set_picture", Some(options::GROUPS[2])),
    ("input", "set_input", Some(options::GROUPS[3])),
    ("overlay", "set_overlay", Some(options::GROUPS[4])),
    ("advanced", "set_advanced", Some(options::GROUPS[5])),
];
/// The pages of the sidebar, numbered on from the tabs: id, name, glyph.
const TOOLS: [(&str, &str, char); 3] = [("mods", "Mods", '\u{EA86}'), ("pcsetup", "PC Setup", '\u{E90F}'), ("logs", "Logs", '\u{E7F4}')];
const PAGES: usize = TABS.len() + TOOLS.len();
const HOME: usize = 0;
/// The tab the card's memory is on.
const PERFORMANCE: usize = 2;
const ADVANCED: usize = 6;
const MODS: usize = 7;
const LOGS: usize = 9;

/// The id of page `n`: a tab's, then a tool's.
fn page_id(n: usize) -> &'static str {
    TABS.get(n).map(|t| t.0).or_else(|| TOOLS.get(n.wrapping_sub(TABS.len())).map(|t| t.0)).unwrap_or(TABS[HOME].0)
}

/// The system fonts the launcher draws with (Segoe UI Variable, then Segoe UI, then Inter
/// where installed, Bahnschrift for the condensed faces, Segoe's icons), egui's own
/// where one is missing. Windows' Chinese fonts (Microsoft YaHei, JhengHei, with MingLiU /
/// SimSun fallbacks) load into the proportional and monospace fallback chains in every UI
/// language so the picker's `简体中文` / `繁體中文` entries render while the UI is English,
/// Spanish, etc.; with `cjk` they stay ahead of egui's own fallback defaults as before.
pub fn fonts(ctx: &egui::Context, cjk: bool) {
    let mut defs = egui::FontDefinitions::default();
    let dir = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into())).join("Fonts");
    let mut load = |name: &str, files: &[&str]| -> bool {
        for f in files {
            if let Ok(bytes) = std::fs::read(dir.join(f)) {
                defs.font_data.insert(name.to_owned(), Arc::new(egui::FontData::from_owned(bytes)));
                return true;
            }
        }
        false
    };
    let var = load("segoe-var", &["SegUIVar.ttf", "segoeui-var.ttf", "seguivar.ttf"]);
    let ui = load("segoe", &["segoeui.ttf"]);
    let inter = load("inter", &["Inter-Regular.otf", "Inter-Regular.ttf", "InterDisplay-Regular.otf"]);
    let semi = load("segoe-semibold", &["seguisb.ttf"]);
    let bahn = load("bahnschrift", &["bahnschrift.ttf"]);
    let icons = load("icons", &["SegoeIcons.ttf", "segmdl2.ttf"]);
    let mut cjk_fonts = Vec::new();
    for (name, files) in [
        ("jhenghei", &["msjh.ttc", "msjh.ttf", "mingliu.ttc", "mingliu.ttf"][..]),
        ("yahei", &["msyh.ttc", "msyh.ttf", "simsun.ttc", "simsun.ttf"][..]),
    ] {
        if load(name, files) {
            cjk_fonts.push(name.to_owned());
        }
    }
    let mut extra_fonts = Vec::new();
    for (name, files) in [
        ("meiryo", &["meiryo.ttc", "meiryo.ttf", "YuGothR.ttc", "YuGothM.ttc"][..]),
        ("malgun", &["malgun.ttf"][..]),
        ("tahoma", &["tahoma.ttf", "tahomabd.ttf"][..]),
    ] {
        if load(name, files) {
            extra_fonts.push(name.to_owned());
        }
    }
    let mut fallback: Vec<String> = defs.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    if cjk {
        for name in extra_fonts.iter().rev() {
            fallback.insert(0, name.clone());
        }
        for name in cjk_fonts.iter().rev() {
            fallback.insert(0, name.clone());
        }
    } else {
        fallback.extend(cjk_fonts.iter().cloned());
        fallback.extend(extra_fonts.iter().cloned());
    }
    if let Some(mono) = defs.families.get_mut(&FontFamily::Monospace) {
        for name in cjk_fonts.iter().chain(extra_fonts.iter()) {
            if !mono.contains(name) {
                mono.push(name.clone());
            }
        }
    }
    let with = |first: &[&str]| -> Vec<String> { first.iter().map(|s| (*s).to_owned()).chain(fallback.iter().cloned()).collect() };
    let chain: Vec<&str> = [var.then_some("segoe-var"), ui.then_some("segoe"), inter.then_some("inter")].into_iter().flatten().collect();
    if !chain.is_empty() {
        defs.families.insert(FontFamily::Proportional, with(&chain));
    }
    let semibold = if semi { with(&["segoe-semibold", "segoe"]) } else { with(&chain) };
    defs.families.insert(FontFamily::Name("semibold".into()), semibold.clone());
    defs.families.insert(FontFamily::Name("cond".into()), if bahn { with(&["bahnschrift"]) } else { semibold.clone() });
    defs.families.insert(FontFamily::Name("head".into()), if bahn { with(&["bahnschrift"]) } else { semibold });
    defs.families.insert(FontFamily::Name("icons".into()), if icons { with(&["icons"]) } else { fallback.clone() });
    ctx.set_fonts(defs);
}

/// One selectable colour scheme for the window's widgets (`theme` in the launcher's own
/// settings): Mothercore's navy and coral, or the near-black violet-grey of the Dora launcher.
/// Only egui's widget colours follow the choice; the panels and cards painted by hand keep
/// Mothercore's colours either way, so the two schemes differ in fields, buttons and lists.
struct Palette {
    page: Color32,
    card: Color32,
    field: Color32,
    field_hover: Color32,
    field_down: Color32,
    field_line: Color32,
    card_line: Color32,
    text: Color32,
    accent: Color32,
    focus: Color32,
}

fn palette(_theme: &str) -> Palette {
    Palette {
        page: c::page(),
        card: c::card(),
        field: c::field(),
        field_hover: c::field_hover(),
        field_down: c::field_down(),
        field_line: c::field_line(),
        card_line: c::card_line(),
        text: c::text(),
        accent: c::accent(),
        focus: c::focus(),
    }
}

/// The dark style: the window's colours on egui's widgets (text fields, lists, scroll bars).
pub fn style(ctx: &egui::Context, theme: &str) {
    crate::theme::set(theme);
    let p = palette(theme);
    ctx.global_style_mut(|s| {
        let v = &mut s.visuals;
        *v = egui::Visuals::dark();
        v.panel_fill = p.page;
        v.window_fill = p.card;
        v.extreme_bg_color = p.field;
        v.override_text_color = Some(p.text);
        v.selection.bg_fill = p.accent;
        v.selection.stroke = Stroke::new(1.0, c::white());
        v.widgets.inactive.weak_bg_fill = p.field;
        v.widgets.inactive.bg_fill = p.field;
        v.widgets.inactive.bg_stroke = Stroke::new(1.0, p.field_line);
        v.widgets.inactive.corner_radius = CornerRadius::same(5);
        v.widgets.hovered.weak_bg_fill = p.field_hover;
        v.widgets.hovered.bg_fill = p.field_hover;
        v.widgets.hovered.bg_stroke = Stroke::new(1.0, p.field_line);
        v.widgets.hovered.corner_radius = CornerRadius::same(5);
        v.widgets.active.weak_bg_fill = p.field_down;
        v.widgets.active.bg_fill = p.field_down;
        v.widgets.active.bg_stroke = Stroke::new(1.0, p.focus);
        v.widgets.active.corner_radius = CornerRadius::same(5);
        v.widgets.open.weak_bg_fill = p.field;
        v.widgets.open.bg_stroke = Stroke::new(1.0, p.focus);
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.card_line);
        s.spacing.item_spacing = vec2(8.0, 4.0);
        s.spacing.button_padding = vec2(16.0, 7.0);
        s.spacing.interact_size = vec2(40.0, 32.0);
        s.text_styles.insert(egui::TextStyle::Body, body());
        s.text_styles.insert(egui::TextStyle::Button, body());
        s.text_styles.insert(egui::TextStyle::Small, small());
        // Scroll bars that stay in sight (a bar beside the page, not one that hides until the
        // mouse is over it), and a fade that takes the text to the page's colour at the edge it
        // runs past, so that it is never cut silently (egui's own fade is half as strong and half
        // as deep). The handle is drawn in the widgets' text colour: in the fields' own it would
        // be lost on the bar's track, which is the fields' colour too.
        s.spacing.scroll = egui::style::ScrollStyle {
            foreground_color: true,
            bar_width: 8.0,
            fade: egui::style::ScrollFadeStyle { strength: 1.0, size: 40.0 },
            ..egui::style::ScrollStyle::solid()
        };
    });
}

/// The window's title bar dark, its caption the header's colour (Windows 10 20H1 and later).
fn dark_title_bar() {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{EnumThreadWindows, IsWindowVisible};
    unsafe extern "system" fn each(hwnd: HWND, _: LPARAM) -> windows_sys::core::BOOL {
        // SAFETY: a window of this thread; attributes of four bytes.
        unsafe {
            if IsWindowVisible(hwnd) != 0 {
                let on: u32 = 1;
                if DwmSetWindowAttribute(hwnd, 20, (&raw const on).cast(), 4) != 0 {
                    DwmSetWindowAttribute(hwnd, 19, (&raw const on).cast(), 4);
                }
                let caption: u32 = 0x0019_100A;
                DwmSetWindowAttribute(hwnd, 35, (&raw const caption).cast(), 4);
            }
        }
        1
    }
    // SAFETY: the windows of this thread, each given to `each`.
    unsafe { EnumThreadWindows(GetCurrentThreadId(), Some(each), 0) };
}

enum Check {
    Idle,
    Checking(Receiver<Result<Option<Release>, String>>),
    Latest,
    New(Release),
    Failed(String),
    Dev,
}

enum Work {
    Deps(Vec<deps::Set>),
    Update(Release),
    /// The shader cache's contents moved from the first folder into the second.
    MoveCache(PathBuf, PathBuf),
    /// OptiScaler (or MFG Unlocker) installed in `bin`; NVIDIA Streamline fetched first (`true`).
    OptiScaler(optiscaler::Part, bool),
    /// Preloaded mods downloaded and installed together (the Mods page).
    Preloads(Vec<mods::PreloadKind>),
}

struct Task {
    work: Work,
    progress: Progress,
    done: Receiver<Result<Vec<String>, String>>,
}

/// What an answer leads to.
enum Then {
    Nothing,
    /// The DLLs of a new folder.
    Deps(Vec<deps::Set>),
    /// The saves of a folder beside, copied in (`Some`) or declined.
    Saves(Option<PathBuf>),
    /// The saves of a folder chosen on the Tools page (a [`play::saves_source`]) put in place
    /// of these, which are backed up first.
    ImportSaves(PathBuf),
    /// The last crash, reported (its crash and its time as shown).
    Report(services::Crash, String),
    /// The suggestion's changes, applied.
    Reco(Vec<(&'static str, String)>),
    /// PLAY again from its check number `n` (see [`App::play`]).
    Play(u8),
    /// This folder's game left running (`pids`), ended; then PLAY goes on.
    EndGame(Vec<u32>),
    /// This folder's running game (`pids`) ended, from the End game button.
    EndOnly(Vec<u32>),
    /// NVIDIA's shader heap: its file shown (true) or declined; then PLAY goes on.
    NvHeap(bool),
    Update(Release),
    /// The shader cache's folder emptied.
    ClearCache(PathBuf),
    /// The shader cache's contents moved to the folder just chosen.
    MoveCache(PathBuf, PathBuf),
    Reset,
    /// The new launcher opened, this one closed (after an update).
    Relaunch,
    /// Windows' Performance Options opened (its Advanced tab has the page file).
    VirtualMemory,
    /// OptiScaler (or MFG Unlocker) downloaded and installed (the Mods page).
    OptiScaler(optiscaler::Part),
    /// Preloaded mods downloaded and installed together (the Mods page).
    Preloads(Vec<mods::PreloadKind>),
}

/// A question or a note, shown in the launcher's own window. Not Windows' message box:
/// called inside a frame, its box never showed (it waits for an idle queue the window's paint
/// never leaves) while it held the window, so that nothing took a click.
struct Dialog {
    text: String,
    kind: Kind,
    ask: Ask,
    yes: Then,
    no: Then,
}

/// What setup lacks before the game can start, the first of these in the order PLAY meets them
/// (the layer, the game's file, the Agility SDK).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Missing {
    /// `mothercore.exe` is not found.
    Layer,
    /// The game folder: none chosen, or no usable game file in it.
    Game(GameExe),
    /// `bin\D3D12` has no D3D12Core.dll.
    Agility,
}

/// Where the Game page goes on a click on what setup lacks (the header's pill, the note beside
/// the hero's PLAY).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Goto {
    /// The game folder's field: scrolled to, with the cursor in it.
    GameFolder,
    /// The Status list, where the layer and the Agility SDK are (and Get it).
    Status,
}

/// A file's cache key: its byte length and last write time, `None` where it is missing.
type FileSig = (u64, Option<std::time::SystemTime>);

fn file_sig(path: &std::path::Path) -> Option<FileSig> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.len(), meta.modified().ok()))
}

const LOG_TAIL_BYTES: u64 = 64 * 1024;
const LOG_TAIL_LINES: usize = 200;

/// The last `max_lines` lines of `path`, reading at most its last `window` bytes. When the read
/// starts past the beginning, its first (partial) line is dropped.
fn read_log_tail(path: &std::path::Path, window: u64, max_lines: usize) -> Vec<String> {
    let Ok(mut file) = std::fs::File::open(path) else { return Vec::new() };
    let Ok(len) = file.metadata().map(|m| m.len()) else { return Vec::new() };
    let start = len.saturating_sub(window);
    if file.seek(SeekFrom::Start(start)).is_err() {
        return Vec::new();
    }
    let mut buf = Vec::new();
    if file.read_to_end(&mut buf).is_err() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&buf);
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    if start > 0 && !lines.is_empty() {
        lines.remove(0);
    }
    let n = lines.len();
    if n > max_lines { lines[n - max_lines..].to_vec() } else { lines }
}

const SAVE_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(500);

#[derive(Debug, PartialEq, Eq)]
enum SaveTick {
    Idle,
    Wait(std::time::Duration),
    Save,
}

/// Holds a dirty settings save until the settings have been unchanged for [`SAVE_DEBOUNCE`].
#[derive(Default)]
struct SaveDebounce {
    pending: Option<(std::time::Instant, Settings)>,
}

impl SaveDebounce {
    fn tick(&mut self, now: std::time::Instant, current: &Settings, saved: &Settings) -> SaveTick {
        if current == saved {
            self.pending = None;
            return SaveTick::Idle;
        }
        if let Some((since, seen)) = self.pending.take() {
            if &seen == current {
                let elapsed = now.saturating_duration_since(since);
                if elapsed >= SAVE_DEBOUNCE {
                    return SaveTick::Save;
                }
                self.pending = Some((since, seen));
                return SaveTick::Wait(SAVE_DEBOUNCE.saturating_sub(elapsed));
            }
        }
        self.pending = Some((now, current.clone()));
        SaveTick::Wait(SAVE_DEBOUNCE)
    }

    fn clear(&mut self) {
        self.pending = None;
    }
}

pub struct App {
    root: Root,
    lang: Lang,
    s: Settings,
    saved: Settings,
    /// Defers disk writes while a setting is still being changed (slider drags).
    save_debounce: SaveDebounce,
    /// The last write of `launcher.ini` failed and was already said once; cleared by the
    /// next write that lands.
    save_failed: bool,
    /// The `theme` the widget colours were last set from; the style is put again only when the
    /// saved choice changes.
    theme_applied: String,
    /// The tray icon while the window is hidden and the game runs (`tray`); None whenever the
    /// window is shown.
    tray: Option<crate::tray::Tray>,
    /// When the window hid to the tray; the game must be seen running before its end brings
    /// the window back.
    tray_since: Option<std::time::Instant>,
    /// What setup lacks, cached and refreshed only when setup may have changed (the header,
    /// the PLAY buttons and Enter go by it).
    setup: Option<Missing>,
    /// The game folder `setup` (and `game`) were last read for, and when.
    setup_dir: String,
    setup_at: Option<std::time::Instant>,
    /// The game-file state cached from the last setup refresh.
    game: GameExe,
    /// Where the Game page is to go next, once drawn.
    goto: Option<Goto>,
    /// The frame-rate cap's field is shown even when the cap is one of the chips (Custom clicked).
    rate_custom: bool,
    has_nvidia: bool,
    has_intel_mfg: bool,
    undo: Vec<(&'static str, String)>,
    hw: Option<Hardware>,
    hw_rx: Option<Receiver<Hardware>>,
    page: usize,
    /// Active Settings sub-tab: 0 Profiles, 1 Display & Overlay, 2 Launch, 3 Advanced.
    /// The Advanced tab's part: the launcher's own settings, or the game's.
    adv_launcher: bool,
    frames: u32,
    check: Check,
    task: Option<Task>,
    cache_mb: Option<u64>,
    reco_pending_first: bool,
    lang_arg: Option<String>,
    /// The questions and notes waiting, the first one shown.
    dialogs: VecDeque<Dialog>,
    /// The folder picker's answer, while it is open (on a thread of its own).
    /// A folder dialog's answer, and the setting it is for (`game_dir`, `cache_dir`).
    folder_rx: Option<(Receiver<Option<PathBuf>>, &'static str)>,
    /// When the power state was last read, and why Windows holds the PC back (`power_r_*`).
    power: (Option<std::time::Instant>, Option<&'static str>),
    /// The Mods page's list, read when the page is shown (again after a change or Refresh).
    mods_view: Option<ModsView>,
    /// Parsed mod-load failures of the last `logs\play.log`, keyed by path and file signature.
    mods_fail_cache: Option<(PathBuf, Option<FileSig>, Vec<mods::Failure>)>,
    /// Preloaded mods ticked for a single batch download.
    preload_sel: Vec<mods::PreloadKind>,
    /// The Game options page: what it shows, and the catalogue being asked for.
    opts: OptionsView,
    /// When this folder's running game was last looked for, and its processes (PLAY becomes
    /// End game while it runs).
    running: (Option<std::time::Instant>, Vec<u32>),
    /// Windows' GPU timeout as last read (`None` inside: not set, 2 s), and the answer of the
    /// Administrator run that changes it, while it runs (on a thread of its own).
    tdr: (Option<Option<u32>>, Option<Receiver<Option<u32>>>),
    /// NVIDIA Inspector shader heap state: live driver value (MiB) and background query/apply receiver.
    nv_heap_state: (Option<u32>, Option<NvHeapRx>),
    /// Selected shader heap size (MiB) in Quality -> Memory (512, 1024, or 2048).
    nv_heap_choice: u32,
    /// True while the elevated `nv-profile` command is running.
    nv_heap_busy: bool,
    /// Inline status message after applying or cancelling the NVIDIA Inspector shader heap.
    nv_heap_note: Option<(String, bool)>,
    /// Set true when clicking MEMORY in the top nav or the Home NVIDIA HEAP chip to scroll straight to Card Memory.
    scroll_to_memory: bool,
    /// A `Preload Shaders` run, in flight or finished, with its last progress.
    preload: Option<PreloadUi>,
    /// Shader-cache file count/size and when they were last counted (the
    /// Library numbers), and the Logs page's last-read log tail.
    cache_files: u64,
    cache_at: Option<std::time::Instant>,
    cache_rx: Option<Receiver<(u64, u64)>>,
    log_tail: Vec<String>,
    log_at: Option<std::time::Instant>,
    log_sig: Option<FileSig>,
}

/// A `Preload Shaders` run: the child, its last `PRELOAD_PROGRESS` counts, and its state.
struct PreloadUi {
    run: play::PreloadRun,
    compiled: u64,
    total: u64,
    remaining: u64,
    state: PreloadState,
}

/// Where a `Preload Shaders` run stands.
#[derive(Clone, PartialEq)]
enum PreloadState {
    Running,
    Done,
    Failed(String),
}

type NvHeapRx = Receiver<(Option<u32>, Option<String>)>;

/// The options the tabs have from F10: its catalogue (asked of `mothercore.exe` once a language) and
/// the values of its files (read again every second, as F10 may change them while the game runs).
#[derive(Default)]
struct OptionsView {
    /// The catalogue of a language: `None` when `mothercore.exe` gave none.
    cat: Option<(Lang, Option<Arc<options::Catalog>>)>,
    rx: Option<(Lang, Receiver<Option<options::Catalog>>)>,
    files: Option<options::Files>,
    values: options::Values,
    read: Option<std::time::Instant>,
    /// (length, modified) of `files.settings`, `.menu`, `.controls` at the last read.
    sig: Option<(Option<FileSig>, Option<FileSig>, Option<FileSig>)>,
    error: Option<String>,
    /// The page's sections drawn so far this frame, and the options in them.
    placed: Vec<&'static str>,
    shown: Vec<options::Opt>,
}

/// F10's options for the page being drawn ([`App::f10_state`]).
enum F10State {
    Ready(Arc<options::Catalog>, options::Files),
    /// The catalogue is being asked for.
    Waiting,
    /// Why there are none: a text's key.
    Without(&'static str),
}

fn options_sig(files: &options::Files) -> (Option<FileSig>, Option<FileSig>, Option<FileSig>) {
    (file_sig(&files.settings), file_sig(&files.menu), file_sig(&files.controls))
}

/// What the Mods page shows of the mods folders.
#[derive(Clone, Default)]
struct ModsView {
    dirs: Vec<PathBuf>,
    list: Vec<mods::Mod>,
    /// The mods the last game's `play.log` says did not load.
    failures: Vec<mods::Failure>,
    /// OptiScaler in `bin`, as the launcher installed it.
    opti: optiscaler::State,
    /// Curated mods waiting in `mods-available`, scanned with the list (not every frame).
    available: Vec<mods::Available>,
}

impl App {
    pub fn new(root: Root, lang_arg: Option<String>, page_arg: Option<usize>) -> App {
        let first_open = !root.ini().is_file();
        let mut s = Settings::load(&root.ini());
        if s.get("game_dir").trim().is_empty() {
            let dir_str = root.dir.display().to_string();
            if paths::game_exe(&dir_str) == GameExe::Ok {
                s.set("game_dir", dir_str.trim_end_matches('\\'));
            }
        }
        let lang = Self::lang_of(lang_arg.as_deref().unwrap_or(s.get("ui_language")));
        let page = page_arg.filter(|&p| p < PAGES).unwrap_or_else(|| (0..PAGES).find(|&n| page_id(n) == s.get("last_tab")).unwrap_or(HOME));
        let layer = root.layer.clone();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(system::hardware(layer.as_ref()));
        });
        let check = if !root.packaged { Check::Dev } else { Check::Idle };
        let has_nvidia = system::has_nvidia();
        let nv_heap_rx = if has_nvidia {
            root.layer.clone().map(|layer| {
                let (htx, hrx) = channel();
                std::thread::spawn(move || {
                    let _ = htx.send((services::nv_heap_mb(&layer), None));
                });
                hrx
            })
        } else {
            None
        };
        let mut app = App {
            saved: s.clone(),
            save_debounce: SaveDebounce::default(),
            save_failed: false,
            theme_applied: s.get("theme").to_owned(),
            tray: None,
            tray_since: None,
            s,
            lang,
            setup: None,
            setup_dir: String::new(),
            setup_at: None,
            game: GameExe::Missing,
            goto: None,
            rate_custom: false,
            has_nvidia,
            has_intel_mfg: system::has_intel_mfg(),
            undo: Vec::new(),
            hw: None,
            hw_rx: Some(rx),
            page,
            adv_launcher: false,
            frames: 0,
            check,
            task: None,
            cache_mb: None,
            reco_pending_first: first_open,
            lang_arg,
            dialogs: VecDeque::new(),
            folder_rx: None,
            power: (None, None),
            mods_view: None,
            mods_fail_cache: None,
            preload_sel: Vec::new(),
            opts: OptionsView::default(),
            running: (None, Vec::new()),
            tdr: (None, None),
            nv_heap_state: (None, nv_heap_rx),
            nv_heap_choice: 2048,
            nv_heap_busy: false,
            nv_heap_note: None,
            scroll_to_memory: false,
            preload: None,
            cache_files: 0,
            cache_at: None,
            cache_rx: None,
            log_tail: Vec::new(),
            log_at: None,
            log_sig: None,
            root,
        };
        app.take_f10_changes();
        app.reconcile_profile();
        app.refresh_setup();
        app
    }

    /// The launcher's choices that F10 changed since the last Play ([`play::f10_changes`]), taken
    /// where the launcher's pages offer the value, so that they show what the game will use and
    /// the next Play passes them (`MOTHERCORE_OVERLAY_STYLE`, which goes first at the game's
    /// start, among them). Only where no choice made here is newer: every launcher choice is in
    /// the game's files ([`play::launcher_in_sync`]; then a value F10 wrote since is the newest of
    /// its key), or the files F10 writes were touched after this launcher last saved its own ini
    /// ([`play::f10_newer_than`]). A choice made here more recently stays, and reaches
    /// `settings.ini` at the next Play, instead of being silently overwritten by an older F10 state.
    /// True when a choice was taken.
    fn take_f10_changes(&mut self) -> bool {
        let Some(layer) = self.root.layer.clone() else { return false };
        let mut taken = false;
        for (key, value) in play::first_shared_of(&layer, &self.s) {
            self.s.set(key, value);
            taken = true;
        }
        if !play::launcher_in_sync(&self.s, &layer) && !play::f10_newer_than(&layer, self.s.get("game_dir"), &self.root.ini()) {
            return taken;
        }
        let dlss = self.has_nvidia && play::has_dlss(Some(&layer));
        for (key, value) in play::f10_changes_of(&layer, self.s.get("game_dir"), dlss) {
            let (values, _) = self.choices(key);
            let offered = if values.is_empty() { value == "on" || value == "off" } else { values.contains(&value) };
            if offered && self.s.get(key) != value {
                self.s.set(key, value);
                taken = true;
            }
        }
        taken
    }

    /// Whether the launcher speaks Chinese, so that the fonts carry Han characters.
    pub fn chinese(&self) -> bool {
        matches!(self.lang, Lang::ZhCn | Lang::ZhTw)
    }

    /// The chosen colour scheme id from `themes/*.json` (Midnight by default).
    pub fn theme(&self) -> &str {
        let t = self.s.get("theme");
        if t.is_empty() { crate::theme::default_id() } else { t }
    }

    /// Hides the window to the tray instead of closing it when the game starts (`tray` with
    /// `close_on_play`): the icon stands in while the game runs.
    fn tray_hide(&mut self, ctx: &egui::Context) {
        if self.tray.is_none() {
            let words = (self.t("t_tray_show").to_owned(), self.t("t_tray_launch").to_owned(), self.t("t_tray_exit").to_owned());
            self.tray = Some(crate::tray::start(words));
        }
        self.tray_since = Some(std::time::Instant::now());
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
    }

    /// Brings the window back from the tray and puts its icon away.
    fn tray_show(&mut self, ctx: &egui::Context) {
        if let Some(t) = self.tray.take() {
            crate::tray::gone(&t.cmd);
        }
        self.tray_since = None;
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }

    /// The tray's asks (Show, Launch, Exit), read once a frame while the window is hidden;
    /// and the game ending brings the window back on its own.
    fn tray_poll(&mut self, ctx: &egui::Context) {
        if self.tray.is_none() {
            return;
        }
        ctx.request_repaint_after(std::time::Duration::from_secs(1));
        let acts: Vec<crate::tray::Act> = match &self.tray {
            Some(t) => std::iter::from_fn(|| t.act.try_recv().ok()).collect(),
            None => Vec::new(),
        };
        for a in acts {
            match a {
                crate::tray::Act::Show => self.tray_show(ctx),
                crate::tray::Act::Launch => {
                    self.tray_show(ctx);
                    self.play(ctx, 0);
                }
                crate::tray::Act::Exit => {
                    if let Some(t) = self.tray.take() {
                        crate::tray::gone(&t.cmd);
                    }
                    self.tray_since = None;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
        if self.tray.is_some()
            && self.tray_since.is_some_and(|t| t.elapsed() > std::time::Duration::from_secs(3))
            && self.running.1.is_empty()
        {
            self.tray_show(ctx);
        }
    }

    fn lang_of(code: &str) -> Lang {
        Lang::from_code(code).unwrap_or_else(|| {
            use windows_sys::Win32::Globalization::GetUserDefaultUILanguage;
            // SAFETY: a plain query.
            Lang::from_windows(unsafe { GetUserDefaultUILanguage() })
        })
    }

    fn t(&self, key: &str) -> &'static str {
        text(self.lang, key)
    }

    /// A note (OK) shown after the ones before it.
    fn say(&mut self, text: impl Into<String>, kind: Kind) {
        self.say_then(text, kind, Then::Nothing);
    }

    fn say_then(&mut self, text: impl Into<String>, kind: Kind, then: Then) {
        self.dialogs.push_back(Dialog { text: text.into(), kind, ask: Ask::Ok, yes: then, no: Then::Nothing });
    }

    /// Writes the settings now, leaving `saved` behind them only once the write landed: a
    /// failed write is retried while the two differ and said once, not every frame. True
    /// when the file on disk now holds these settings.
    fn save_settings(&mut self) -> bool {
        self.reconcile_profile();
        match self.s.save(&self.root.ini()) {
            Ok(()) => {
                self.saved = self.s.clone();
                self.save_debounce.clear();
                self.save_failed = false;
                if let Some(layer) = self.root.layer.clone() {
                    let _ = crate::play::sync_files(&self.s, &layer);
                }
                true
            }
            Err(e) => {
                if !self.save_failed {
                    self.save_failed = true;
                    self.say(fmt(self.t("m_save_failed"), &[&e.to_string(), &self.root.ini().display().to_string()]), Kind::Error);
                }
                false
            }
        }
    }

    /// Writes a still-pending debounced save now (before something reads the files, or on exit).
    fn flush_save(&mut self) {
        self.save_debounce.clear();
        if self.s != self.saved {
            self.save_settings();
        }
    }

    /// A question: `yes` follows a Yes, nothing a No.
    fn ask(&mut self, text: impl Into<String>, kind: Kind, yes: Then) {
        self.ask_or(text, kind, yes, Then::Nothing);
    }

    fn ask_or(&mut self, text: impl Into<String>, kind: Kind, yes: Then, no: Then) {
        self.dialogs.push_back(Dialog { text: text.into(), kind, ask: Ask::YesNo, yes, no });
    }

    /// The first dialog waiting, over the window (which takes nothing else meanwhile); what
    /// its answer leads to once answered. Enter is Yes (OK), Escape No, as Windows' box had.
    fn show_dialog(&mut self, ctx: &egui::Context) -> Option<Then> {
        let d = self.dialogs.front()?;
        let (yes_label, no_label) = match d.ask {
            Ask::Ok => (self.t("b_ok"), None),
            Ask::YesNo => (self.t("b_yes"), Some(self.t("b_no"))),
        };
        let (mark, color) = match d.kind {
            Kind::Info => ("i", c::cyan()),
            Kind::Question => ("?", c::cyan()),
            Kind::Warning => ("!", c::warn()),
            Kind::Error => ("!", c::accent()),
        };
        let mut answer = None;
        let frame = egui::Frame::new().fill(c::card()).stroke(Stroke::new(1.0, c::card_line())).corner_radius(CornerRadius::same(8)).inner_margin(egui::Margin::same(20));
        let shown = egui::Modal::new(egui::Id::unique("dialog")).frame(frame).backdrop_color(Color32::from_black_alpha(150)).show(ctx, |ui| {
            let w = (ctx.content_rect().width() - 120.0).clamp(280.0, 560.0);
            ui.set_width(w);
            ui.horizontal_top(|ui| {
                ui.label(RichText::new(mark).font(head_font(22.0)).color(color));
                ui.add_space(10.0);
                ui.add(egui::Label::new(RichText::new(&d.text).font(body()).color(c::text())).wrap());
            });
            ui.add_space(16.0);
            // As tall as the buttons (a layout of its own would take the height left).
            ui.allocate_ui_with_layout(vec2(ui.available_width(), 34.0), Layout::right_to_left(Align::Center), |ui| {
                if let Some(no) = no_label
                    && button(ui, no, false, 112.0, 34.0).clicked()
                {
                    answer = Some(false);
                }
                ui.add_space(8.0);
                if button(ui, yes_label, true, 112.0, 34.0).clicked() {
                    answer = Some(true);
                }
            });
        });
        if answer.is_none() {
            let enter = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
            if enter {
                answer = Some(true);
            } else if shown.should_close() && !shown.backdrop_response.clicked() {
                // Escape (a click beside the box does not answer it).
                answer = Some(d.ask == Ask::Ok);
            }
        }
        let yes = answer?;
        let d = self.dialogs.pop_front()?;
        Some(if yes { d.yes } else { d.no })
    }

    /// What an answer leads to.
    fn run(&mut self, then: Then, ctx: &egui::Context) {
        match then {
            Then::Nothing => {}
            Then::Deps(sets) => self.start_task(Work::Deps(sets)),
            Then::Saves(None) => self.s.set("saves_import", "declined"),
            Then::Saves(Some(folder)) => self.import_saves(&folder),
            Then::ImportSaves(from) => self.replace_saves(&from),
            Then::Report(crash, when) => self.report(&crash, &when),
            Then::Reco(changes) => {
                self.undo = changes.iter().map(|(k, _)| (*k, self.s.get(k).to_owned())).collect();
                for (k, v) in changes {
                    self.s.set(k, v);
                }
            }
            Then::Play(n) => self.play(ctx, n),
            Then::EndGame(pids) => {
                let left = paths::end_processes(&pids);
                if left.is_empty() {
                    self.play(ctx, 4);
                } else {
                    self.say(self.t("m_running_stuck").to_owned(), Kind::Error);
                }
            }
            Then::EndOnly(pids) => {
                if !paths::end_processes(&pids).is_empty() {
                    self.say(self.t("m_end_stuck").to_owned(), Kind::Error);
                }
                self.running = (None, Vec::new());
            }
            Then::NvHeap(show) => {
                if show {
                    let cmd = self.root.dir.join("nvidia-shader-heap.cmd");
                    if cmd.is_file() {
                        paths::show_in_folder(&cmd);
                    } else {
                        paths::open(&self.root.dir.display().to_string());
                    }
                } else {
                    self.s.set("nv_heap", "declined");
                }
                self.play(ctx, 5);
            }
            Then::Update(rel) => {
                if paths::game_running() {
                    self.say(fmt(self.t("m_update_bad"), &[self.t("m_close_game")]), Kind::Warning);
                } else {
                    self.start_task(Work::Update(rel));
                }
            }
            Then::ClearCache(dir) => {
                services::clear_cache(&dir);
                self.invalidate_cache_stats();
            }
            Then::MoveCache(from, to) => {
                if paths::game_running() {
                    self.say(self.t("m_close_game"), Kind::Warning);
                } else {
                    self.start_task(Work::MoveCache(from, to));
                }
            }
            Then::Reset => {
                let dir = self.s.get("game_dir").to_owned();
                let was_ultra = self.s.on("quality_ultra");
                self.s.reset(&dir);
                // Ultra quality is back to off with the rest: its levels in the game's file with it.
                if was_ultra {
                    self.ultra_back();
                }
            }
            Then::VirtualMemory => {
                let _ = std::process::Command::new("SystemPropertiesPerformance.exe").spawn();
            }
            Then::OptiScaler(part) => {
                if paths::game_running() {
                    self.say(self.t("m_close_game"), Kind::Warning);
                } else {
                    // OptiScaler takes DLSS frame generation's inputs through Streamline: fetched with it.
                    let streamline = part == optiscaler::Part::OptiScaler && !play::has_streamline(self.root.layer.as_ref());
                    self.start_task(Work::OptiScaler(part, streamline));
                }
            }
            Then::Preloads(kinds) => {
                if paths::game_running() {
                    self.say(self.t("m_close_game"), Kind::Warning);
                } else {
                    self.preload_sel.clear();
                    self.start_task(Work::Preloads(kinds));
                }
            }
            Then::Relaunch => {
                // The new process reads this file: relaunch only once it holds the settings,
                // or it would come up on the old ones (and the write's failure goes unsaid).
                if self.save_settings() {
                    let _ = std::process::Command::new(self.root.dir.join(paths::LAUNCHER_EXE)).current_dir(&self.root.dir).spawn();
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
    }

    fn num(&self, v: &str) -> String {
        if self.lang.decimal_comma() { v.replace('.', ",") } else { v.to_owned() }
    }

    fn game_state(&self) -> GameExe {
        self.game
    }

    /// Re-reads the game folder and Agility SDK once and caches the result; called at startup,
    /// when the game folder or a dependency changes, and after a throttle, never every frame.
    fn refresh_setup(&mut self) {
        self.game = paths::game_exe(self.s.get("game_dir"));
        self.setup = self.missing();
        self.setup_dir = self.s.get("game_dir").to_owned();
        self.setup_at = Some(std::time::Instant::now());
    }

    /// Refreshes setup only when the game folder changed or the cached answer is stale.
    fn poll_setup(&mut self) {
        const SETUP_REFRESH: std::time::Duration = std::time::Duration::from_secs(5);
        let dir = self.s.get("game_dir");
        let changed = self.setup_dir != dir;
        let stale = self.setup_at.is_none_or(|at| at.elapsed() >= SETUP_REFRESH);
        if changed || stale {
            self.refresh_setup();
        }
    }

    /// The first thing setup lacks before the game can start, or `None`: the layer, then the game's
    /// file, then the Agility SDK (the order PLAY's own checks meet them in).
    fn missing(&self) -> Option<Missing> {
        let layer = self.root.layer.as_ref();
        if layer.is_none() {
            return Some(Missing::Layer);
        }
        match self.game_state() {
            GameExe::Ok => {}
            other => return Some(Missing::Game(other)),
        }
        (!play::has_agility(layer)).then_some(Missing::Agility)
    }

    /// What setup lacks, as the Status list says it ("Game folder: not chosen").
    fn missing_text(&self, m: Missing) -> String {
        let (item, state) = match m {
            Missing::Layer => ("st_layer", self.t("not_found").to_owned()),
            Missing::Agility => ("st_agility", self.t("agility_missing").to_owned()),
            Missing::Game(GameExe::Empty(n)) => ("st_game", fmt(self.t("game_empty"), &[&paths::format_bytes(n)])),
            Missing::Game(GameExe::Cloud) => ("st_game", self.t("game_cloud").to_owned()),
            Missing::Game(_) => ("st_game", self.t(if self.s.get("game_dir").trim().is_empty() { "game_none" } else { "game_wrong" }).to_owned()),
        };
        format!("{}: {state}", self.t(item))
    }

    /// Whether a `Preload Shaders` run is in flight. Kept separate from the game process check:
    /// the preload child is also `mothercore.exe`, but it is never treated as a running game.
    fn preload_running(&self) -> bool {
        matches!(self.preload.as_ref().map(|p| &p.state), Some(PreloadState::Running))
    }

    /// Whether PLAY takes a click (END GAME, while the game runs): the layer is here, no download
    /// is going on and, to start a game, setup lacks nothing. Enter goes by the same.
    fn play_ready(&self) -> bool {
        self.root.layer.is_some()
            && self.task.is_none()
            && !self.preload_running()
            && (!self.running.1.is_empty() || self.setup.is_none())
    }

    /// PLAY's tooltip: what END GAME does, why PLAY is off, or what PLAY does.
    fn play_tip(&self) -> String {
        if self.preload_running() {
            "Preloading shaders...".to_owned()
        } else if !self.running.1.is_empty() {
            self.t("end_game_tip").to_owned()
        } else if let Some(m) = self.setup {
            fmt(self.t("play_blocked"), &[&self.missing_text(m)])
        } else {
            self.t("play_tip").to_owned()
        }
    }

    /// What setup lacks, taken to its fix: the Game page, scrolled to the game folder's field, or
    /// to the Status list for the rest.
    fn fix_setup(&mut self) {
        self.page = 0;
        self.goto = Some(match self.setup {
            Some(Missing::Game(_)) => Goto::GameFolder,
            _ => Goto::Status,
        });
    }

    /// The longer part of a note (`<note>_more`) in the language, shown behind "Why?": empty where
    /// the language has none, so that its note is whole.
    fn more(&self, note: &str) -> &'static str {
        if note.is_empty() { "" } else { text_in(self.lang, &format!("{note}_more")).unwrap_or("") }
    }

    fn start_check(&mut self) {
        if !self.root.packaged {
            self.check = Check::Dev;
            return;
        }
        let (tx, rx) = channel();
        let tests = self.s.on("update_tests");
        std::thread::spawn(move || {
            let r = if tests { update::latest_with_tests() } else { update::latest() };
            let _ = tx.send(r.map_err(|e| e.to_string()));
        });
        self.check = Check::Checking(rx);
    }

    /// The work of the first frames: the window's title bar, the saves of a folder beside, the
    /// last crash, the update check.
    fn first_frames(&mut self, ctx: &egui::Context) {
        self.frames += 1;
        if self.frames == 2 {
            dark_title_bar();
            update::tidy(&self.root);
        }
        if self.frames != 3 {
            return;
        }
        self.offer_deps();
        self.migrate_legacy_saves();
        self.offer_saves();
        self.offer_crash();
        if self.s.get("update_check") == "on" {
            self.start_check();
        }
        ctx.request_repaint();
    }

    /// No Agility SDK in this folder (a new one): the DLLs from their sources, all at once.
    fn offer_deps(&mut self) {
        let layer = self.root.layer.as_ref();
        if layer.is_none() || play::has_agility(layer) {
            return;
        }
        let mut sets = vec![deps::Set::Agility];
        if !play::has_fsr(layer) {
            sets.push(deps::Set::Fsr);
        }
        if self.has_nvidia && !play::has_dlss(layer) {
            sets.push(deps::Set::Dlss);
        }
        self.ask(self.t("m_deps_first"), Kind::Question, Then::Deps(sets));
    }

    /// Auto-detects legacy saves left in this build folder's `data\<title>` (e.g.
    /// `target\release\data\ABCDEF01`) after the `%LOCALAPPDATA%\mothercore` redirect.
    /// With no active saves they are copied into the active title folder so the game
    /// loads them; when active saves exist, warns with both paths. The legacy files
    /// are left untouched.
    fn migrate_legacy_saves(&mut self) {
        let Some((layer, id, data)) = self.current_title_data() else { return };
        let Some(legacy) = services::legacy_saves(&self.root, &id) else { return };
        let active = services::files_in(&data.join("saves")).0;
        if active > 0 {
            self.say(
                format!(
                    "Legacy saves were found in {} ({} files); this build loads saves from {}. Use Import saves on the Library tab to copy them.",
                    legacy.path.display(),
                    legacy.files,
                    data.display()
                ),
                Kind::Warning,
            );
            return;
        }
        let _ = std::fs::create_dir_all(&data);
        let backups = layer.home.join("backups");
        match play::replace_saves(&legacy.path, &data, &backups, &paths::stamp_now()) {
            Ok(kept) => {
                let mut text = format!(
                    "Legacy saves found in {} were copied to {} so the game loads them.",
                    legacy.path.display(),
                    data.display()
                );
                if let Some(kept) = kept {
                    text.push_str(&format!(" Previous saves backed up to {}.", kept.display()));
                }
                self.say(text, Kind::Info);
            }
            Err(e) => self.say(
                format!(
                    "Legacy saves were found in {} but could not be copied to {}: {e}",
                    legacy.path.display(),
                    data.display()
                ),
                Kind::Warning,
            ),
        }
    }

    fn offer_saves(&mut self) {
        if self.s.get("saves_import") != "ask" {
            return;
        }
        let Some((folder, count, newest)) = services::other_saves(&self.root) else { return };
        let ask = fmt(self.t("m_saves_found"), &[&folder.display().to_string(), &count.to_string(), &paths::local_time(newest)]);
        self.ask_or(ask, Kind::Question, Then::Saves(Some(folder)), Then::Saves(None));
    }

    fn import_saves(&mut self, folder: &std::path::Path) {
        if paths::game_running() {
            self.say(self.t("m_close_game"), Kind::Warning);
            return;
        }
        let Some((_layer, id, data)) = self.current_title_data() else {
            self.say(self.t("opt_no_game"), Kind::Warning);
            return;
        };
        let from = play::saves_source(folder, &id).unwrap_or_else(|| folder.join("data").join(&id));
        if !from.is_dir() {
            self.say(fmt(self.t("m_import_none"), &[&folder.display().to_string()]), Kind::Warning);
            return;
        }
        let code = services::robocopy(&from, &data, &["/E"]);
        if code >= 8 {
            self.say(fmt(self.t("m_saves_failed"), &[&format!("robocopy {code}")]), Kind::Warning);
            return;
        }
        self.s.set("saves_import", "done");
        self.say(self.t("m_saves_copied"), Kind::Info);
    }

    /// The title's data folder (`<home>\data\<title>`) and id from the game folder chosen,
    /// without a dialog when none is known yet.
    fn current_title_data(&self) -> Option<(paths::Layer, String, PathBuf)> {
        let layer = self.root.layer.clone()?;
        let id = paths::title_id(self.s.get("game_dir"))?;
        let data = layer.home.join("data").join(&id);
        Some((layer, id, data))
    }

    /// The title's data folder of this install (`data\<title>`), from the game folder chosen.
    fn title_data(&mut self) -> Option<(paths::Layer, PathBuf)> {
        let layer = self.root.layer.clone()?;
        let Some(id) = paths::title_id(self.s.get("game_dir")) else {
            self.say(self.t("opt_no_game"), Kind::Warning);
            return None;
        };
        let data = layer.home.join("data").join(id);
        Some((layer, data))
    }

    /// A folder chosen to import saves from: where its saves are, and the question.
    fn import_picked(&mut self, picked: &std::path::Path) {
        let Some((_, data)) = self.title_data() else { return };
        let id = data.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let found = play::saves_source(picked, &id).map(|from| {
            let (n, newest) = services::files_in(&from.join("saves"));
            (from, n, newest)
        });
        let Some((from, n, newest)) = found.filter(|f| f.1 > 0) else {
            self.say(fmt(self.t("m_import_none"), &[&picked.display().to_string()]), Kind::Warning);
            return;
        };
        if paths::nested(&from, &data) {
            self.say(self.t("m_import_same"), Kind::Warning);
            return;
        }
        let when = newest.map_or_else(String::new, |t| {
            paths::local_time(t.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64))
        });
        let ask = fmt(self.t("m_import_ask"), &[&from.display().to_string(), &n.to_string(), &when]);
        self.ask(ask, Kind::Question, Then::ImportSaves(from));
    }

    /// The saves of `from` in place of these, which go to the backups first.
    fn replace_saves(&mut self, from: &std::path::Path) {
        if paths::game_running() {
            self.say(self.t("m_close_game"), Kind::Warning);
            return;
        }
        let Some((layer, data)) = self.title_data() else { return };
        let backups = layer.home.join("backups");
        match play::replace_saves(from, &data, &backups, &paths::stamp_now()) {
            Ok(kept) => {
                let mut text = self.t("m_import_done").to_owned();
                if let Some(kept) = kept {
                    text = format!("{text}\n\n{}", fmt(self.t("m_import_kept"), &[&kept.display().to_string()]));
                }
                self.say(text, Kind::Info);
            }
            Err(e) => {
                let text = fmt(self.t("m_import_failed"), &[&e.to_string(), &backups.display().to_string()]);
                self.say(text, Kind::Warning);
            }
        }
    }

    fn offer_crash(&mut self) {
        let Some(crash) = services::last_crash(self.root.layer.as_ref()) else { return };
        if self.s.get("crash_seen").parse::<i64>().unwrap_or(0) >= crash.when {
            return;
        }
        // Kept at once: a launcher closed by force or by a crash would ask about it again.
        self.s.set("crash_seen", crash.when.to_string());
        self.save_settings();
        let mut what = crash.what.clone();
        if what.chars().count() > 300 {
            what = what.chars().take(300).collect::<String>() + "...";
        }
        if what.contains("+0x2237178") || what.contains("+0x2237320") {
            what.push_str("\nCheck that the game executable and intact .rpf packages are in the same folder.");
        }
        let when = paths::local_time(crash.when);
        let ask = fmt(self.t("m_crash_found"), &[&when, &what]);
        self.ask(ask, Kind::Warning, Then::Report(crash, when));
    }

    fn report(&mut self, crash: &services::Crash, when: &str) {
        let Some(layer) = self.root.layer.clone() else { return };
        let zip = services::log_zip(&layer);
        if zip.is_none() {
            self.say(self.t("m_no_zip"), Kind::Warning);
        }
        let hw = self.hw.clone().unwrap_or_else(|| system::hardware(Some(&layer)));
        let version = services::report_version(&self.root.version);
        let url = services::report_url(crash, version, &hw.gpu, hw.vram_gb, hw.ram_gb, when, zip.as_deref());
        paths::open(&url);
    }

    /// The suggestion against the choices now; applied if the player says so. `first`: the
    /// folder's first open (asked once, and only when something would change).
    /// Offers the suggestion for this PC: `first` at the first start and when the suggestion
    /// changed since the one this launcher's settings saw (`again`), asked from the Game page
    /// otherwise. Only the first and the asked one say when nothing would change.
    fn recommend(&mut self, first: bool, again: bool) {
        let Some(hw) = self.hw.clone() else { return };
        let mut lines = Vec::new();
        let mut changes = Vec::new();
        for (key, want) in system::recommendation(&hw) {
            let now = self.s.get(key).to_owned();
            if now != want {
                let name = match key {
                    "resolution" => self.t("resolution"),
                    "upscaler" => self.t("upscaler"),
                    "frame_rate" => self.t("rate"),
                    "console" => self.t("console"),
                    "stream_budget" => self.t("budget"),
                    "frame_generation" => self.t("framegen"),
                    "texture_upgrades" => self.t("upgrades"),
                    _ => self.t("texture"),
                };
                lines.push(format!("{name}: {}  ->  {}", self.label_of(key, &now), self.label_of(key, &want)));
                changes.push((key, want));
            }
        }
        if hw.ram_gb > 0.0 && hw.ram_gb < 15.5 {
            lines.push(self.t("reco_ram").to_owned());
        }
        let pc = format!("{}, {:.0} GB", hw.gpu, hw.vram_gb);
        if changes.is_empty() {
            if !first && !again {
                self.say(fmt(self.t("m_reco_same"), &[&pc]), Kind::Info);
            }
            return;
        }
        let key = if again {
            "m_reco_new"
        } else if first {
            "m_reco_first"
        } else {
            "m_reco"
        };
        self.ask(fmt(self.t(key), &[&pc, &lines.join("\n")]), Kind::Question, Then::Reco(changes));
    }

    /// The label a picker shows for `value` of `key`.
    fn label_of(&self, key: &str, value: &str) -> String {
        let (values, labels) = self.choices(key);
        values.iter().position(|v| v == value).map_or_else(|| value.to_owned(), |i| labels[i].clone())
    }

    /// A picker's values and labels.
    fn choices(&self, key: &str) -> (Vec<String>, Vec<String>) {
        let t = |k| self.t(k).to_owned();
        let pairs: Vec<(String, String)> = match key {
            "console" => vec![
                ("series-s".into(), t("v_series_s")),
                ("series-x".into(), t("v_series_x")),
                ("ps5-pro".into(), "PS5 Pro".into()),
                ("performance".into(), "Performance".into()),
            ],
            "language" => [
                ("auto", t("v_lang_auto")),
                ("en", "English".into()),
                ("es", "Español".into()),
                ("de", "Deutsch".into()),
                ("fr", "Français".into()),
                ("it", "Italiano".into()),
                ("pl", "Polski".into()),
                ("ru", "Русский".into()),
                ("tr", "Türkçe".into()),
                ("zh-CN", "中文 (简体)".into()),
                ("zh-TW", "中文 (繁體)".into()),
            ]
            .into_iter()
            .map(|(v, l)| (v.to_owned(), l))
            .collect(),
            "prompts" => vec![("auto".into(), t("v_prompts_auto")), ("xbox".into(), t("v_xbox")), ("playstation".into(), t("v_playstation")), ("nintendo".into(), t("v_nintendo")), ("keys".into(), t("v_keys"))],
            "window_mode" => vec![("borderless".into(), t("v_borderless")), ("fullscreen".into(), t("v_fullscreen")), ("windowed".into(), t("v_windowed"))],
            // The monitors of the desktop: the primary first (Windows' own choice), then each by
            // its number, size and name.
            "monitor" => {
                let all = system::displays();
                let mut v = vec![("primary".to_owned(), t("v_mon_primary"))];
                for (i, d) in all.iter().enumerate() {
                    let mut label = fmt(&t("v_mon_n"), &[&(i + 1).to_string(), &d.width.to_string(), &d.height.to_string(), &d.hz.to_string()]);
                    if !d.name.is_empty() {
                        label = format!("{label}, {}", d.name);
                    }
                    if d.primary {
                        label = format!("{label} ({})", t("v_mon_is_primary"));
                    }
                    v.push((d.device.clone(), label));
                }
                v
            }
            "resolution" => {
                // On a monitor that is not 16:9 (ultrawide), the sizes of its own shape come
                // first, as full screen; the others keep their shape with black bars.
                let aspect = |s: &str| {
                    let (w, h) = s.split_once('x').unwrap_or(("16", "9"));
                    w.parse::<f64>().unwrap_or(16.0) / h.parse::<f64>().unwrap_or(9.0).max(1.0)
                };
                let screen = self
                    .hw
                    .as_ref()
                    .filter(|h| h.screen_w > 0 && h.screen_h > 0)
                    .map(|h| f64::from(h.screen_w) / f64::from(h.screen_h))
                    .filter(|a| (a - 16.0 / 9.0).abs() > 0.05);
                let mut sizes: Vec<&str> = RES_SIZES.to_vec();
                if let Some(a) = screen {
                    sizes.sort_by_key(|s| (aspect(s) - a).abs() >= 0.05);
                }
                // The monitor's own size, whatever it is (2560x1600, 5120x2160), where the game
                // takes it: always full screen.
                let monitor = system::monitor_resolution(self.s.get("monitor"))
                    .map(|m| ("monitor".to_owned(), fmt(&t("v_res_monitor"), &[&m.replace('x', " × ")])));
                std::iter::once(("default".to_owned(), t("v_res_default")))
                    .chain(monitor)
                    .chain(sizes.into_iter().map(|s| {
                        let shape = match s {
                            "3840x2160" => " (4K)",
                            "5120x2160" | "3840x1600" | "3440x1440" | "2560x1080" => " (21:9)",
                            "5120x1440" | "3840x1080" => " (32:9)",
                            _ => "",
                        };
                        let fit = match screen {
                            Some(a) if (aspect(s) - a).abs() < 0.05 => format!(", {}", t("v_res_full")),
                            Some(_) => format!(", {}", t("v_res_bars")),
                            None => String::new(),
                        };
                        (s.to_owned(), format!("{}{shape}{fit}", s.replace('x', " × ")))
                    }))
                    .collect()
            }
            "frame_rate" => std::iter::once(("default".to_owned(), t("v_default")))
                .chain(["30", "40", "60", "120", "240"].iter().map(|v| ((*v).to_owned(), format!("{v} FPS"))))
                .collect(),
            "ds_triggers" => vec![("auto".into(), t("v_auto")), ("on".into(), t("v_on")), ("off".into(), t("v_off"))],
            "upscaler" => {
                // The sizes have one name each, FSR's here: for the default upscaler (DLSS where the card
                // has it, else FSR) and FidelityFX Direct with their own name in its place. An explicit
                // DLSS choice is a user override, so its label says so.
                let sized = |by: &str, name: &str| {
                    play::MODES.map(|m| (format!("{by} {m}"), self.t(&format!("v_fsr_{}", m.replace(' ', "_"))).replacen("FSR", name, 1)))
                };
                let mut v = vec![("default".to_owned(), t("v_default"))];
                v.extend(sized("default", self.t("v_default")));
                if self.has_nvidia {
                    for m in play::MODES {
                        let key = format!("v_dlss_{}", m.replace(' ', "_"));
                        v.push((format!("dlss {m}"), format!("{} (user override)", self.t(&key))));
                    }
                }
                v.extend(sized("fsr", "FSR"));
                if self.ditto() {
                    v.extend(sized("dittosr", "FidelityFX Direct"));
                }
                v.push(("game taa".into(), t("v_game_taa")));
                v.extend(sized("game taa", "TAA").into_iter().filter(|(k, _)| play::TAA_MODES.iter().any(|m| k.ends_with(&format!("taa {m}")))));
                v
            }
            "fsr_version" => vec![("newest".into(), t("v_newest")), ("3.1".into(), "FSR 3.1".into())],
            "sharpening" => {
                let mut v = vec![("default".to_owned(), t("v_sharp_default")), ("off".to_owned(), t("v_off_f"))];
                for x in ["0.2", "0.4", "0.6", "0.8"] {
                    v.push((x.to_owned(), self.num(x)));
                }
                v.push(("1".to_owned(), format!("1 ({})", t("v_max"))));
                v
            }
            "fg_backend" => vec![("ngx".into(), t("v_fg_mothercore")), ("streamline".into(), "NVIDIA Streamline".into())],
            "frame_generation" => {
                let mut v = vec![
                    ("off".to_owned(), t("v_off_f")),
                    ("fsr 2x".to_owned(), "FSR 2×".to_owned()),
                    ("mvfg 2x".to_owned(), "Built-in FG 2×".to_owned()),
                    ("mvfg 3x".to_owned(), "Built-in FG 3×".to_owned()),
                    ("mvfg 4x".to_owned(), "Built-in FG 4×".to_owned()),
                    ("mvfg 5x".to_owned(), "Built-in FG 5×".to_owned()),
                    ("mvfg 6x".to_owned(), "Built-in FG 6×".to_owned()),
                ];
                if self.ditto() {
                    v.push(("ditto 2x".to_owned(), "FidelityFX Direct 2×".to_owned()));
                }
                // On RTX 40 and 50 cards NVIDIA's own frame generation is the recommended one (it
                // runs on their hardware); Intel XeSS on every other card (1.7.2).
                let rtx = self.hw.as_ref().and_then(|h| system::rtx_series(&h.gpu)).unwrap_or(0);
                let dlss_first = self.has_nvidia && rtx >= 4;
                if self.has_nvidia {
                    // 3x to 6x: NVIDIA's multi frame generation, RTX 50 cards' own (the driver's
                    // DLSSG.MultiFrameCountMax; the layer keeps to it on any card).
                    let most: &[&str] = if rtx >= 5 { &["2", "3", "4", "5", "6"] } else { &["2"] };
                    let note = if dlss_first { format!(" ({})", t("v_recommended")) } else { String::new() };
                    for &n in most {
                        v.push((format!("dlss {n}x"), format!("DLSS {n}×{note}")));
                    }
                }
                if play::has_xess(self.root.layer.as_ref()) {
                    // 3x and 4x are Intel's on its own cards only; elsewhere the library gives 2x.
                    let most: &[&str] = if self.has_intel_mfg { &["2", "3", "4"] } else { &["2"] };
                    // The recommended frame generation but on RTX 40 and 50 cards (the user, 1.7.1-1.7.2).
                    let note = if dlss_first { String::new() } else { format!(" ({})", t("v_recommended")) };
                    for &n in most {
                        v.push((format!("xess {n}x"), format!("Intel XeSS {n}×{note}")));
                    }
                }
                v
            }
            "texture_detail" => vec![("full".into(), t("v_full")), ("1 level down".into(), t("v_1down")), ("2 levels down".into(), t("v_2down"))],
            "stream_budget" => std::iter::once(("default".to_owned(), t("v_default")))
                .chain(play::STREAM_BUDGETS.iter().map(|v| ((*v).to_owned(), format!("{v} MB"))))
                .collect(),
            "texture_upgrades" => std::iter::once(("default".to_owned(), t("v_upgrades_default")))
                .chain(["10", "20", "40"].iter().map(|v| ((*v).to_owned(), (*v).to_owned())))
                .collect(),
            "input" => vec![("auto".into(), t("v_auto")), ("mnk".into(), t("v_mnk")), ("pad".into(), t("v_pad"))],
            "mouse_sens" => ["0.5", "0.75", "1.0", "1.25", "1.5", "2.0"]
                .iter()
                .map(|v| ((*v).to_owned(), if *v == "1.0" { format!("{} ({})", self.num(v), t("v_sens_default")) } else { self.num(v) }))
                .collect(),
            "audio_lock" => vec![("auto".into(), t("v_auto")), ("on".into(), t("v_on")), ("off".into(), t("v_off"))],
            // The Overlay & Interface chips' values, which no picker shows: listed so that a value F10
            // picked is one the launcher offers ([`Self::take_f10_changes`]) and comes back to them.
            "overlay_style" => vec![("classic".into(), "Full".into()), ("wide".into(), "Medium".into()), ("mini".into(), "Small".into())],
            "menu_style" => vec![("new".into(), "Classic".into()), ("modern".into(), "MC Style".into())],
            _ => Vec::new(),
        };
        pairs.into_iter().unzip()
    }

    /// Whether FidelityFX Direct is offered: its library is here, or it is the choice already.
    fn ditto(&self) -> bool {
        play::has_dittosr(&self.s, self.root.layer.as_ref()) || self.s.get("upscaler").starts_with("dittosr ") || self.s.get("frame_generation").starts_with("ditto ")
    }

    /// Whether the chosen upscaler can run here (one of another family stands in for DLSS and
    /// FidelityFX Direct); never for the game's own anti-aliasing.
    fn upscaled(&self) -> bool {
        let layer = self.root.layer.as_ref();
        let fsr = play::has_fsr(layer);
        match self.s.get("upscaler").split(' ').next() {
            Some("dlss" | "default") => play::has_dlss(layer) || fsr,
            Some("dittosr") => play::has_dittosr(&self.s, layer) || fsr,
            Some("fsr") => fsr,
            _ => false,
        }
    }

    // ---- PLAY ----

    /// Starts a `Preload Shaders` run for the chosen game and console: `mothercore.exe
    /// --preload-shaders`, which compiles every discovered pipeline into the on-disk cache and
    /// leaves. The game file must be there, as for PLAY.
    fn start_preload(&mut self) {
        if self.preload_running() {
            return;
        }
        let Some(layer) = self.root.layer.clone() else { return };
        match self.game_state() {
            GameExe::Ok => {}
            other => {
                let msg = match other {
                    GameExe::Empty(n) => fmt(self.t("m_game_empty"), &[&paths::format_bytes(n)]),
                    GameExe::Cloud => self.t("m_game_cloud").to_owned(),
                    _ => self.t("m_folder").to_owned(),
                };
                self.say(msg, Kind::Warning);
                return;
            }
        }
        self.save_settings();
        match play::start_preload(&self.s, &layer) {
            Ok(run) => {
                self.preload = Some(PreloadUi { run, compiled: 0, total: 0, remaining: 0, state: PreloadState::Running });
            }
            Err(e) => self.say(fmt(self.t("m_failed"), &[&e.to_string()]), Kind::Error),
        }
    }

    /// Takes a `Preload Shaders` run's latest progress each frame and settles its state when
    /// the run leaves: drained and successful is cached, anything else is its exit.
    fn poll_preload(&mut self, ctx: &egui::Context) {
        let Some(p) = &mut self.preload else { return };
        while let Ok((compiled, total, remaining)) = p.run.rx.try_recv() {
            p.compiled = compiled;
            p.total = total;
            p.remaining = remaining;
        }
        match p.run.child.try_wait() {
            Ok(Some(status)) => {
                if matches!(p.state, PreloadState::Running) {
                    // Exit code 0 is a complete preload even if the final progress line was not
                    // seen (or the cached count was not reported): never label success as an error.
                    p.state = if status.success() {
                        PreloadState::Done
                    } else {
                        let detail = p.run.last_error_line();
                        let msg = match detail {
                            Some(line) => format!("mothercore.exe exited with {status}: {line}"),
                            None => format!("mothercore.exe exited with {status}"),
                        };
                        PreloadState::Failed(msg)
                    };
                    ctx.request_repaint();
                }
            }
            Ok(None) => {
                if matches!(p.state, PreloadState::Running) {
                    ctx.request_repaint_after(std::time::Duration::from_millis(250));
                }
            }
            Err(e) => {
                if matches!(p.state, PreloadState::Running) {
                    p.state = PreloadState::Failed(e.to_string());
                }
            }
        }
    }

    /// PLAY from its check `from` on: 0 the game's file, 1 the memory, 2 the Agility SDK, 3
    /// a game already running, 4 NVIDIA's shader heap, 5 the start. A question stops it; its
    /// Yes goes on from the next check.
    fn play(&mut self, ctx: &egui::Context, from: u8) {
        let Some(layer) = self.root.layer.clone() else { return };
        if from == 0 {
            match self.game_state() {
                GameExe::Ok => {}
                other => {
                    self.page = 0;
                    let msg = match other {
                        GameExe::Empty(n) => fmt(self.t("m_game_empty"), &[&paths::format_bytes(n)]),
                        GameExe::Cloud => self.t("m_game_cloud").to_owned(),
                        _ => self.t("m_folder").to_owned(),
                    };
                    self.say(msg, Kind::Warning);
                    return;
                }
            }
        }
        if from == 0 && paths::lacks_packages(std::path::Path::new(self.s.get("game_dir").trim())) {
            self.ask("No nonempty .rpf packages were found beside the game executable. Check the game folder and extraction. Start anyway?", Kind::Warning, Then::Play(1));
            return;
        }
        if from <= 1
            && self.s.on("memory_check")
            && let Some((w, block)) = system::memory_check(self.lang)
        {
            // Under 32 GB the game runs out of memory for sure: not started; Windows' page file
            // settings offered (Tools, Memory check turns the check off).
            if block {
                self.ask(w, Kind::Error, Then::VirtualMemory);
            } else {
                self.ask(w, Kind::Warning, Then::Play(2));
            }
            return;
        }
        if from <= 2 && !play::has_agility(Some(&layer)) {
            self.page = 0;
            self.ask(self.t("m_agility"), Kind::Warning, Then::Play(3));
            return;
        }
        if from <= 3 {
            let here = paths::game_processes_of(&layer.exe);
            if !here.is_empty() {
                self.ask(self.t("m_running_here"), Kind::Warning, Then::EndGame(here));
                return;
            }
            if paths::game_running() {
                self.ask(self.t("m_running"), Kind::Warning, Then::Play(4));
                return;
            }
        }
        if from <= 4 && self.nv_heap(&layer) {
            return;
        }
        // The first start of a version that translates many shaders again (`mothercore.exe
        // shader-key`, the translator's version the shader cache keys on): said once.
        if from <= 5
            && let Some(key) = play::shader_key(&layer)
            && self.s.get("shaders_seen") != key.version
        {
            let notice = play::shaders_notice(self.s.get("shaders_seen"), &key);
            self.s.set("shaders_seen", &key.version);
            if notice {
                self.say_then(self.t("m_shaders"), Kind::Info, Then::Play(6));
                return;
            }
        }
        // Resizable BAR off: said once (the Status panel keeps it); the game starts all the same.
        // Only when the card's own BAR is off: on with no way to map it is no BIOS matter.
        if from <= 6
            && self.hw.as_ref().is_some_and(|h| h.rebar == Some(false) && h.bar == Some(false) && !h.bar_none)
            && self.s.get("rebar_seen").is_empty()
        {
            self.s.set("rebar_seen", "1");
            self.say_then(fmt(self.t("m_rebar"), &[self.t("rebar_tip")]), Kind::Info, Then::Play(7));
            return;
        }
        self.save_settings();
        // What F10 changed while the game last ran (the overlay's style among them), taken once
        // the files hold every choice made here: this start passes the game's newest choices,
        // not the launcher's older ones over them.
        if self.take_f10_changes() {
            self.save_settings();
        }
        match play::start(&self.s, &layer) {
            Ok(()) => {
                if self.s.on("rpc") {
                    mods::start_rpc(&layer.bin);
                }
                if self.s.on("close_on_play") && self.s.on("tray") {
                    self.tray_hide(ctx);
                } else if self.s.on("close_on_play") {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
            Err(e) => {
                self.say(fmt(self.t("m_failed"), &[&e.to_string()]), Kind::Error);
            }
        }
    }

    /// NVIDIA's shader heap for `mothercore.exe`: asked about while it is under 1 GB (and once more
    /// after a crash with the card stopped, where it was declined). Once set it is read again
    /// at each start: installing or changing the NVIDIA driver drops the profile, and the heap
    /// is back at 512 MB with nothing said before the game. Never blocks the start: true when
    /// it asks, the start going on from either answer.
    fn nv_heap(&mut self, layer: &crate::paths::Layer) -> bool {
        let mut again = false;
        if self.s.get("nv_heap") == "declined"
            && let Some(crash) = services::last_crash(Some(layer))
            && services::is_gpu_crash(&crash.what)
            && self.s.get("nv_heap_crash").parse::<i64>().unwrap_or(0) < crash.when
        {
            self.s.set("nv_heap_crash", crash.when.to_string());
            again = true;
        }
        let lost = self.s.get("nv_heap") == "done";
        if (self.s.get("nv_heap") != "ask" && !lost && !again) || !self.has_nvidia {
            return false;
        }
        let Some(mb) = services::nv_heap_mb(layer) else { return false };
        if mb >= 1024 {
            self.s.set("nv_heap", "done");
            return false;
        }
        // Set before and gone now: asked as at first ("No" declines it, as there).
        self.s.set("nv_heap", "ask");
        let first = if again {
            "m_nv_heap_crash"
        } else if lost {
            "m_nv_heap_lost"
        } else {
            ""
        };
        let ask = if first.is_empty() { self.t("m_nv_heap").to_owned() } else { format!("{}\n\n{}", self.t(first), self.t("m_nv_heap")) };
        self.ask_or(ask, Kind::Info, Then::NvHeap(true), Then::NvHeap(false));
        true
    }

    // ---- background work ----

    fn start_task(&mut self, work: Work) {
        if self.task.is_some() {
            return;
        }
        let Some(layer) = self.root.layer.clone() else { return };
        let progress: Progress = Arc::new(Mutex::new(String::new()));
        let (tx, rx) = channel();
        let p = progress.clone();
        let root = self.root.clone();
        // Said after a download that never reached its server (a network or provider blocking it).
        let blocked = self.t("m_net_blocked").to_owned();
        let told = move |e: anyhow::Error| if mothercore_net::unreachable(&e) { format!("{e:#}\n\n{blocked}") } else { format!("{e:#}") };
        match &work {
            Work::Deps(sets) => {
                let sets = sets.clone();
                std::thread::spawn(move || {
                    let mut lines = Vec::new();
                    for set in sets {
                        match deps::install(&layer.bin, set, &p) {
                            Ok(mut done) => lines.append(&mut done),
                            Err(e) => {
                                let _ = tx.send(Err(format!("{}{}", lines.iter().map(|l| format!("{l}
")).collect::<String>(), told(e))));
                                return;
                            }
                        }
                    }
                    let _ = tx.send(Ok(lines));
                });
            }
            Work::Update(release) => {
                let release = release.clone();
                std::thread::spawn(move || {
                    let _ = tx.send(update::install(&root, &release, &p).map(|()| Vec::new()).map_err(told));
                });
            }
            Work::MoveCache(from, to) => {
                let (from, to) = (from.clone(), to.clone());
                std::thread::spawn(move || {
                    let _ = tx.send(paths::move_cache(&from, &to, &p).map(|()| Vec::new()).map_err(|e| e.to_string()));
                });
            }
            Work::OptiScaler(part, streamline) => {
                let (part, streamline) = (*part, *streamline);
                std::thread::spawn(move || {
                    let mut lines = Vec::new();
                    if streamline {
                        match deps::install(&layer.bin, deps::Set::Streamline, &p) {
                            Ok(mut done) => lines.append(&mut done),
                            Err(e) => {
                                let _ = tx.send(Err(told(e)));
                                return;
                            }
                        }
                    }
                    let result = optiscaler::install(&layer.bin, part, &p).map(|mut done| {
                        lines.append(&mut done);
                        lines
                    });
                    let _ = tx.send(result.map_err(told));
                });
            }
            Work::Preloads(kinds) => {
                let kinds = kinds.clone();
                let bin = layer.bin.clone();
                let mods_dir = mods::main_dir(&layer);
                std::thread::spawn(move || {
                    let mut lines = Vec::new();
                    let mut failed = false;
                    if let Err(e) = std::fs::create_dir_all(&mods_dir) {
                        failed = true;
                        lines.push(format!("creating {}: {e}", mods_dir.display()));
                    }
                    for kind in kinds {
                        if let Ok(mut g) = p.lock() {
                            *g = format!("{}: starting", mods::preload_name(kind));
                        }
                        match mods::install_preload(kind, &bin, &mods_dir, &p) {
                            Ok(mut done) => {
                                lines.push(format!("{} - installed", mods::preload_name(kind)));
                                lines.append(&mut done);
                            }
                            Err(e) => {
                                failed = true;
                                lines.push(format!("{} - failed: {e:#}", mods::preload_name(kind)));
                            }
                        }
                    }
                    let _ = if failed { tx.send(Err(lines.join("\n"))) } else { tx.send(Ok(lines)) };
                });
            }
        }
        self.task = Some(Task { work, progress, done: rx });
    }

    fn poll(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.hw_rx
            && let Ok(hw) = rx.try_recv()
        {
            self.hw = Some(hw);
            self.hw_rx = None;
            if self.reco_pending_first {
                self.reco_pending_first = false;
                self.s.set("reco_version", system::RECO_VERSION);
                self.recommend(true, false);
            } else if self.s.get("reco_version") != system::RECO_VERSION {
                // A launcher updated past a change of the suggestion: offered once again.
                self.s.set("reco_version", system::RECO_VERSION);
                self.recommend(false, true);
            }
        }
        if let Some(rx) = &self.nv_heap_state.1
            && let Ok((mb, msg)) = rx.try_recv()
        {
            self.nv_heap_state.1 = None;
            self.nv_heap_busy = false;
            if let Some(val) = mb {
                self.nv_heap_state.0 = Some(val);
                if matches!(val, 512 | 1024 | 2048) {
                    self.nv_heap_choice = val;
                }
                if val >= 1024 {
                    self.s.set("nv_heap", "done");
                }
            }
            if let Some(err) = msg {
                self.nv_heap_note = Some((err, true));
            } else if self.nv_heap_note.as_ref().is_some_and(|(_, is_err)| !*is_err)
                && let Some(val) = self.nv_heap_state.0
            {
                self.nv_heap_note = Some((format!("Applied: NVIDIA shader heap is now {val} MB."), false));
            }
            ctx.request_repaint();
        }
        if let Check::Checking(rx) = &self.check
            && let Ok(r) = rx.try_recv()
        {
            let mine = update::order_of(&self.root.version);
            self.check = match r {
                Ok(Some(rel)) if mine.is_some_and(|m| rel.order > m) => Check::New(rel),
                Ok(_) => Check::Latest,
                Err(e) => Check::Failed(e),
            };
        }
        let finished = self.task.as_ref().and_then(|t| t.done.try_recv().ok());
        if let Some(result) = finished {
            let task = self.task.take();
            match (task.map(|t| t.work), result) {
                (Some(Work::Update(rel)), Ok(_)) => {
                    self.say_then(fmt(self.t("m_update_done"), &[&rel.version_text()]), Kind::Info, Then::Relaunch);
                }
                (Some(Work::Update(_)), Err(e)) => {
                    self.say(fmt(self.t("m_update_bad"), &[&e]), Kind::Warning);
                }
                (Some(Work::Deps(_)), Err(e)) => {
                    self.say(e, Kind::Warning);
                }
                (Some(Work::MoveCache(_, to)), Ok(_)) => {
                    self.invalidate_cache_stats();
                    self.say(fmt(self.t("m_cache_moved"), &[&to.display().to_string()]), Kind::Info);
                }
                (Some(Work::MoveCache(..)), Err(e)) => {
                    self.invalidate_cache_stats();
                    self.say(fmt(self.t("m_cache_move_bad"), &[&e]), Kind::Warning);
                }
                (Some(Work::OptiScaler(part, _)), result) => {
                    self.mods_view = None;
                    match (part, result) {
                        (optiscaler::Part::OptiScaler, Ok(_)) => self.say(fmt(self.t("m_os_done"), &[optiscaler::VERSION]), Kind::Info),
                        (optiscaler::Part::Unlocker, Ok(_)) => self.say(fmt(self.t("m_mfg_done"), &[optiscaler::UNLOCKER_VERSION]), Kind::Info),
                        (_, Err(e)) => self.say(fmt(self.t("m_os_failed"), &[&e]), Kind::Warning),
                    }
                }
                (Some(Work::Preloads(_)), Ok(lines)) => {
                    self.mods_view = None;
                    self.say(format!("Downloads finished:\n{}", lines.join("\n")), Kind::Info);
                }
                (Some(Work::Preloads(_)), Err(e)) => {
                    self.mods_view = None;
                    self.say(format!("Download failed:\n{e}"), Kind::Error);
                }
                (Some(Work::Deps(_)), Ok(lines)) => {
                    self.refresh_setup();
                    self.say(fmt(self.t("m_deps_done"), &[&lines.join("
")]), Kind::Info);
                }
                _ => {}
            }
        }
        if let Some((rx, key)) = &self.folder_rx
            && let Ok(picked) = rx.try_recv()
        {
            let key = *key;
            self.folder_rx = None;
            match (picked, key) {
                (Some(p), "cache_dir") => self.cache_folder_chosen(p),
                (Some(p), "import") => self.import_picked(&p),
                (Some(p), _) => self.s.set("game_dir", p.display().to_string().trim_end_matches('\\')),
                (None, _) => {}
            }
        }
        if let Some(rx) = &self.tdr.1
            && let Ok(code) = rx.try_recv()
        {
            self.tdr = (Some(paths::tdr_delay()), None);
            match code {
                Some(0) => self.say(self.t("m_tdr_done"), Kind::Info),
                Some(_) => self.say(self.t("m_tdr_failed"), Kind::Error),
                // The Administrator question declined: nothing changed, nothing to say.
                None => {}
            }
        }
        // This folder's game, looked for once a second (a process list each frame would cost).
        let mut closed = false;
        if let Some(layer) = &self.root.layer
            && self.running.0.is_none_or(|at| at.elapsed() >= std::time::Duration::from_secs(1))
        {
            let mut pids = paths::game_processes_of(&layer.exe);
            if let Some(p) = &self.preload
                && matches!(&p.state, PreloadState::Running)
            {
                let preload_pid = p.run.child.id();
                pids.retain(|pid| *pid != preload_pid);
            }
            closed = !self.running.1.is_empty() && pids.is_empty();
            self.running = (Some(std::time::Instant::now()), pids);
        }
        // The game closed: what F10 changed while it ran shows on the launcher's pages now, so a
        // choice made here starts from what the game last used.
        if closed {
            self.flush_save();
            self.take_f10_changes();
        }
        // Smooth 60 FPS animation when focused, low-power refresh when unfocused/minimized.
        let focused = ctx.input(|i| i.focused);
        let minimized = ctx.input(|i| i.viewport().minimized.unwrap_or(false));
        if self.tray.is_some() || minimized {
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
        } else if focused {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
        if self.task.is_some() || matches!(self.check, Check::Checking(_)) || self.hw_rx.is_some() || self.folder_rx.is_some() || self.tdr.1.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }

    fn on_update(&mut self) {
        let Check::New(rel) = &self.check else {
            self.start_check();
            return;
        };
        let rel = rel.clone();
        let bytes = mothercore_net::size(&rel.zip_url()).unwrap_or(18 << 20);
        let mb = ((bytes as f64) / f64::from(1u32 << 20)).round().max(1.0);
        let ask = fmt(self.t("m_update"), &[&self.root.version, &rel.version_text(), &format!("{mb:.0}")]);
        self.ask(ask, Kind::Question, Then::Update(rel));
    }

    fn keys(&mut self, ctx: &egui::Context) -> bool {
        let mut play = false;
        ctx.input(|i| {
            if i.modifiers.ctrl && !i.modifiers.alt {
                use egui::Key;
                let keys = [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9, Key::Num0];
                for (n, k) in keys.iter().enumerate() {
                    if i.key_pressed(*k) {
                        self.page = n;
                    }
                }
                if i.key_pressed(egui::Key::PageDown) {
                    self.page = (self.page + 1) % PAGES;
                }
                if i.key_pressed(egui::Key::PageUp) {
                    self.page = (self.page + PAGES - 1) % PAGES;
                }
            } else if i.key_pressed(egui::Key::Enter) && !i.modifiers.any() {
                play = true;
            }
        });
        // Enter in a text field (the game's folder, the cache's, the extra variables) is the field's:
        // it ends the typing, and does not start the game (nor, with the cache's folder just typed,
        // before the question of moving the cache is answered).
        play && !egui::Popup::is_any_open(ctx) && !ctx.text_edit_focused() && self.task.is_none() && self.dialogs.is_empty() && self.folder_rx.is_none()
    }
}

// ---- widgets ----

fn paint_text(ui: &egui::Ui, pos: egui::Pos2, anchor: Align2, s: &str, font: FontId, color: Color32) -> Rect {
    ui.painter().text(pos, anchor, s, font, color)
}

/// A section heading (upper case, secondary text colour, with subtle horizontal rule;
/// the accent is kept for the active tab, primary buttons and status indicators only).
fn head(ui: &mut egui::Ui, s: &str, first: bool) {
    if !first {
        ui.add_space(8.0);
    }
    let text = s.to_uppercase();
    let font = cond(11.5);
    let tw = ui.fonts_mut(|f| f.layout_no_wrap(text.clone(), font.clone(), c::sub()).size().x);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width().max(120.0), 20.0), Sense::hover());
    let p = ui.painter();
    p.text(pos2(rect.left(), rect.center().y), Align2::LEFT_CENTER, text, font, c::sub());
    let line_x = rect.left() + tw + 12.0;
    if line_x < rect.right() {
        p.hline(line_x..=rect.right(), rect.center().y, Stroke::new(1.0, c::line()));
    }
}

/// The room between two cards, over the row spacing.
const CARD_GAP: f32 = 2.0;

/// A card's frame: every card of every page has the same, and so the same edges.
fn card_frame() -> egui::Frame {
    egui::Frame::new().fill(c::card()).stroke(Stroke::new(1.0, c::card_line())).corner_radius(CornerRadius::same(6)).inner_margin(egui::Margin::symmetric(14, 8))
}

/// What a card drew, for the tests: its title and the places of its frame, texts and control.
#[cfg(test)]
struct Drawn {
    title: String,
    card: Rect,
    text: Rect,
    control: Rect,
}

#[cfg(test)]
thread_local! {
    static DRAWN: std::cell::RefCell<Vec<Drawn>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// A content card: the title and note on top (full width, never squeezed by a wide control),
/// and the control on its own full-width row below (for text fields, info rows and similar).
fn card(ui: &mut egui::Ui, title: &str, note: &str, enabled: bool, control: impl FnOnce(&mut egui::Ui)) {
    let _drawn = card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.vertical(|ui| {
            ui.label(RichText::new(title).font(title_font()).color(if enabled { c::text() } else { c::dim() }));
            if !note.is_empty() {
                ui.add(egui::Label::new(RichText::new(note).font(desc()).color(c::sub())).wrap());
            }
            let text = ui.min_rect();
            ui.add_space(2.0);
            let control = ui.add_enabled_ui(enabled, |ui| {
                ui.set_width(ui.available_width());
                control(ui);
            });
            (text, control.response.rect)
        })
        .inner
    });
    #[cfg(test)]
    DRAWN.with_borrow_mut(|d| d.push(Drawn { title: title.to_owned(), card: _drawn.response.rect, text: _drawn.inner.0, control: _drawn.inner.1 }));
    ui.add_space(CARD_GAP);
}

/// The least room a setting's texts have beside its control: with less the control goes under them.
const TEXT_ROOM: f32 = 250.0;

/// A setting row: the label, description and `Why?` link on the left, and the control right-aligned
/// and centred beside them, or right-aligned under them where it would leave them less than
/// [`TEXT_ROOM`]. `control_w` is the width the control takes (toggle, dropdown or button group); it
/// adds its widgets right to left.
fn card_why(
    ui: &mut egui::Ui,
    title: &str,
    note: &str,
    more: &str,
    why: &str,
    enabled: bool,
    control_w: f32,
    control: impl FnOnce(&mut egui::Ui),
) {
    const GAP: f32 = 24.0;
    const ROW: f32 = 32.0;
    let _drawn = card_frame().show(ui, |ui| {
        let total = ui.available_width();
        ui.set_width(total);
        let beside = total - control_w - GAP >= TEXT_ROOM;
        let top = ui.cursor().min;
        // A title alone is less high than the control: in the row's middle.
        let alone = beside && note.is_empty() && more.is_empty();
        let title_h = ui.fonts_mut(|f| f.row_height(&title_font()));
        let text_top = if alone { top.y + ((ROW - title_h) / 2.0).max(0.0) } else { top.y };
        let text_room = Rect::from_min_size(pos2(top.x, text_top), vec2(if beside { total - control_w - GAP } else { total }, 10_000.0));
        let mut texts = ui.new_child(egui::UiBuilder::new().max_rect(text_room).layout(Layout::top_down(Align::LEFT)));
        texts.add(egui::Label::new(RichText::new(title).font(title_font()).color(if enabled { c::text() } else { c::dim() })).wrap());
        if !note.is_empty() {
            texts.add(egui::Label::new(RichText::new(note).font(desc()).color(c::sub())).wrap());
        }
        if !more.is_empty() {
            why_link(&mut texts, title, why, more);
        }
        let text = texts.min_rect();
        let room = if beside {
            Rect::from_min_max(pos2(top.x + total - control_w, top.y), pos2(top.x + total, text.bottom().max(top.y + ROW)))
        } else {
            Rect::from_min_size(pos2(top.x, text.bottom() + 6.0), vec2(total, ROW))
        };
        let mut side = ui.new_child(egui::UiBuilder::new().max_rect(room).layout(Layout::right_to_left(Align::Center)));
        if !enabled {
            side.disable();
        }
        control(&mut side);
        let bottom = room.bottom().max(side.min_rect().bottom());
        ui.allocate_rect(Rect::from_min_max(top, pos2(top.x + total, bottom)), Sense::hover());
        (text, side.min_rect())
    });
    #[cfg(test)]
    DRAWN.with_borrow_mut(|d| d.push(Drawn { title: title.to_owned(), card: _drawn.response.rect, text: _drawn.inner.0, control: _drawn.inner.1 }));
    ui.add_space(CARD_GAP);
}

/// The font of a [`button`].
fn button_font() -> FontId {
    FontId::new(pt(10.5), FontFamily::Name("semibold".into()))
}

/// The width of a [`chip`] of `s`.
fn chip_width(ui: &egui::Ui, s: &str, min_width: f32) -> f32 {
    (ui.fonts_mut(|f| f.layout_no_wrap(s.to_owned(), body(), c::text()).size().x) + 2.0 * ui.spacing().button_padding.x + 2.0).max(min_width)
}

/// The width of a [`button`] of `s`.
fn button_width(ui: &egui::Ui, s: &str, min_width: f32) -> f32 {
    (ui.fonts_mut(|f| f.layout_no_wrap(s.to_owned(), button_font(), c::text()).size().x) + 2.0 * ui.spacing().button_padding.x + 2.0).ceil().max(min_width)
}

/// A setting row whose control is one or more buttons, all as wide as the widest: which was clicked.
fn actions(ui: &mut egui::Ui, title: &str, note: &str, enabled: bool, labels: &[&str]) -> Option<usize> {
    let w = labels.iter().map(|l| button_width(ui, l, 110.0)).fold(0.0, f32::max);
    let gap = ui.spacing().item_spacing.x;
    let mut hit = None;
    card_why(ui, title, note, "", "", enabled, labels.len() as f32 * (w + gap) - gap, |ui| {
        for (i, label) in labels.iter().enumerate().rev() {
            if button(ui, label, false, w, 32.0).clicked() {
                hit = Some(i);
            }
        }
    });
    hit
}

/// A row of tabs that is always one line: the padding of the tabs, then their font, gives way until
/// all of them fit the width. The tab clicked, if any.
fn tab_row(ui: &mut egui::Ui, labels: &[&str], selected: usize) -> Option<usize> {
    const GAP: f32 = 6.0;
    let n = labels.len() as f32;
    let room = ui.available_width() - GAP * (n - 1.0) - 2.0;
    let widths = |ui: &egui::Ui, font: &FontId| -> f32 { labels.iter().map(|l| ui.fonts_mut(|f| f.layout_no_wrap((*l).to_owned(), font.clone(), c::text()).size().x).ceil()).sum() };
    let mut font = body();
    while widths(ui, &font) + 2.0 * 6.0 * n > room && font.size > 8.0 {
        font.size -= 0.5;
    }
    let pad = ((room - widths(ui, &font)) / (2.0 * n)).floor().clamp(2.0, 16.0);
    let mut hit = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = GAP;
        ui.spacing_mut().button_padding.x = pad;
        for (i, label) in labels.iter().enumerate() {
            let on = i == selected;
            let tab = egui::Button::new(RichText::new(*label).font(font.clone()).color(if on { c::text() } else { c::sub() }))
                .fill(c::field())
                .stroke(Stroke::new(if on { 1.5 } else { 1.0 }, if on { c::accent() } else { c::field_line() }))
                .corner_radius(CornerRadius::same(5))
                .min_size(vec2(0.0, 32.0));
            if ui.add(tab).clicked() {
                hit = Some(i);
            }
        }
    });
    hit
}

/// "Why?" under a short note: a click opens the rest of what the note said, and closes it again.
fn why_link(ui: &mut egui::Ui, title: &str, why: &str, more: &str) {
    let id = egui::Id::unique(("why", title));
    let open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    let tw = ui.fonts_mut(|f| f.layout_no_wrap(why.to_owned(), desc(), c::cyan()).size().x);
    let (rect, resp) = ui.allocate_exact_size(vec2(tw + 22.0, 22.0), Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let color = if resp.hovered() { c::cyan_hover() } else if open { c::sub() } else { c::cyan() };
    paint_text(ui, pos2(rect.left(), rect.center().y), Align2::LEFT_CENTER, why, desc(), color);
    // A chevron after the words: down to open, up to close.
    let (cx, cy, dy) = (rect.left() + tw + 11.0, rect.center().y, if open { 2.0 } else { -2.0 });
    let stroke = Stroke::new(1.5, color);
    ui.painter().line_segment([pos2(cx - 4.0, cy + dy), pos2(cx, cy - dy)], stroke);
    ui.painter().line_segment([pos2(cx, cy - dy), pos2(cx + 4.0, cy + dy)], stroke);
    if resp.clicked() {
        ui.data_mut(|d| d.insert_temp(id, !open));
    }
    if open {
        ui.add(egui::Label::new(RichText::new(more).font(desc()).color(c::sub())).wrap());
    }
}

/// An on/off switch (42 x 22) with "On"/"Off" beside it; true when it changed.
fn toggle(ui: &mut egui::Ui, value: &mut bool, on: &str, off: &str) -> bool {
    let enabled = ui.is_enabled();
    let word = if *value { on } else { off };
    let word_w = ui.fonts_mut(|f| f.layout_no_wrap(on.to_owned(), body(), c::text()).size().x.max(f.layout_no_wrap(off.to_owned(), body(), c::text()).size().x));
    let (rect, resp) = ui.allocate_exact_size(vec2(44.0 + 12.0 + word_w + 4.0, 30.0), Sense::click());
    let mut changed = false;
    if resp.clicked() {
        *value = !*value;
        changed = true;
    }
    let sw = Rect::from_min_size(pos2(rect.right() - 3.0 - 42.0, rect.center().y - 11.0), vec2(42.0, 22.0));
    let hover = resp.hovered();
    let p = ui.painter();
    if !enabled {
        p.rect_filled(sw, CornerRadius::same(11), c::field_off());
        p.rect_stroke(sw, CornerRadius::same(11), Stroke::new(1.5, c::card_line()), StrokeKind::Inside);
    } else if *value {
        p.rect_filled(sw.expand(1.5), CornerRadius::same(12), Color32::from_rgba_unmultiplied(56, 232, 255, 36));
        p.rect_filled(sw, CornerRadius::same(11), if hover { c::cyan_hover() } else { c::cyan() });
    } else {
        p.rect_stroke(sw, CornerRadius::same(11), Stroke::new(1.5, if hover { c::cyan() } else { c::field_line() }), StrokeKind::Inside);
    }
    let d = 12.0;
    let x = if *value { sw.right() - 5.0 - d } else { sw.left() + 5.0 };
    let knob = if !enabled {
        c::dim()
    } else if *value {
        c::base()
    } else if hover {
        c::text()
    } else {
        c::sub()
    };
    p.circle_filled(pos2(x + d / 2.0, sw.center().y), d / 2.0, knob);
    let color = if !enabled {
        c::dim()
    } else if *value {
        c::text()
    } else {
        c::sub()
    };
    paint_text(ui, pos2(sw.left() - 12.0, rect.center().y), Align2::RIGHT_CENTER, word, body(), color);
    if resp.has_focus() {
        ui.painter().rect_stroke(rect.shrink(1.0), CornerRadius::same(4), Stroke::new(1.0, c::focus()), StrokeKind::Inside);
    }
    changed
}

/// A list of choices (250 wide); true when it changed.
fn picker(ui: &mut egui::Ui, id: &str, values: &[String], labels: &[String], current: &mut String, width: f32) -> bool {
    // A value the choices do not offer (an older build's, or DLSS on a card whose DLL is not
    // here right now) is shown as itself and kept: only a pick the player makes replaces it.
    // Falling back to the first choice here silently rewrote a saved DLSS choice to the FSR
    // default on the first frame the Quality page was shown.
    let index = values.iter().position(|v| v == current);
    let shown = index.and_then(|i| labels.get(i).cloned()).unwrap_or_else(|| current.clone());
    let mut picked = index.unwrap_or(usize::MAX);
    egui::ComboBox::from_id_salt(id).width(width).height(400.0).truncate().selected_text(RichText::new(shown).font(body())).show_ui(ui, |ui| {
        for (i, l) in labels.iter().enumerate() {
            ui.selectable_value(&mut picked, i, RichText::new(l).font(body()));
        }
    });
    if picked != usize::MAX && values.get(picked).is_some_and(|v| v != current) {
        *current = values[picked].clone();
        return true;
    }
    false
}

/// A button: the accent's (`primary`) or the fields' colours. Both at a standard
/// 13-14px semibold size; the primary stands out by its solid accent fill, a crisp
/// 1px inner highlight and generous horizontal padding, not by giant text.
fn button(ui: &mut egui::Ui, s: &str, primary: bool, min_width: f32, height: f32) -> egui::Response {
    let enabled = ui.is_enabled();
    let (fill, stroke, color) = if primary {
        (
            if enabled { c::accent() } else { c::off() },
            Stroke::new(1.0, Color32::from_white_alpha(70)),
            if enabled { Color32::WHITE } else { c::dim() },
        )
    } else {
        (if enabled { c::field() } else { c::field_off() }, Stroke::new(1.0, c::field_line()), if enabled { c::text() } else { c::dim() })
    };
    let font = button_font();
    let b = egui::Button::new(RichText::new(s).color(color).font(font))
        .fill(fill)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(if primary { 6 } else { 5 }))
        .min_size(vec2(min_width, height));
    let r = ui.add(b);
    if primary && enabled && r.hovered() {
        ui.painter().rect_filled(r.rect, CornerRadius::same(6), Color32::from_white_alpha(14));
    }
    r
}

/// One of a few choices as a small button: the one chosen outlined in the accent, as the Quality
/// page's presets are.
fn chip(ui: &mut egui::Ui, s: &str, selected: bool, min_width: f32, height: f32) -> egui::Response {
    let b = egui::Button::new(RichText::new(s).font(body()).color(if selected { c::text() } else { c::sub() }))
        .fill(c::field())
        .stroke(Stroke::new(if selected { 1.5 } else { 1.0 }, if selected { c::accent() } else { c::field_line() }))
        .corner_radius(CornerRadius::same(5))
        .min_size(vec2(min_width, height));
    ui.add(b)
}

/// An information bar (`warn`: the warning's colour and glyph).
fn banner(ui: &mut egui::Ui, s: &str, warn: bool) {
    egui::Frame::new().fill(c::card()).corner_radius(CornerRadius::same(6)).inner_margin(egui::Margin { left: 44, right: 16, top: 11, bottom: 11 }).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.add(egui::Label::new(RichText::new(s).font(desc()).color(c::banner_text())).wrap());
        let r = ui.min_rect();
        let outer = r.expand2(vec2(0.0, 11.0));
        let left = outer.left() - 44.0;
        ui.painter().rect_filled(Rect::from_min_size(pos2(left, outer.top() + 6.0), vec2(3.0, outer.height() - 12.0)), 1.0, if warn { c::warn() } else { c::sub() });
        paint_text(ui, pos2(left + 24.0, outer.center().y), Align2::CENTER_CENTER, if warn { "\u{E7BA}" } else { "\u{E946}" }, icon(11.0), if warn { c::warn() } else { c::sub() });
    });
    ui.add_space(4.0);
}

/// `s` with its end kept and a leading ellipsis where it was cut, to fit `max_w` in `font`:
/// a game path ends in the game's name, which `fit_text` would cut off.
fn tail_text(ui: &egui::Ui, s: &str, font: &FontId, max_w: f32) -> String {
    let width = |t: &str| ui.fonts_mut(|f| f.layout_no_wrap(t.to_owned(), font.clone(), Color32::WHITE).size().x);
    if width(s) <= max_w {
        return s.to_owned();
    }
    let chars: Vec<char> = s.chars().collect();
    let tail = |kept: usize| format!("…{}", chars[chars.len() - kept..].iter().collect::<String>());
    // The longest tail that fits, found by halving what is left to look at.
    let (mut fits, mut over) = (1, chars.len());
    while fits < over {
        let mid = (fits + over).div_ceil(2);
        if width(&tail(mid)) <= max_w {
            fits = mid;
        } else {
            over = mid - 1;
        }
    }
    tail(fits)
}

impl App {
    fn toggle_card(&mut self, ui: &mut egui::Ui, key: &str, title: &str, note: &str, enabled: bool) {
        let (on, off) = (self.t("on"), self.t("off"));
        let mut v = self.s.on(key);
        card_why(ui, self.t(title), if note.is_empty() { "" } else { self.t(note) }, self.more(note), self.t("why"), enabled, 190.0, |ui| {
            if toggle(ui, &mut v, on, off) {}
        });
        self.s.set(key, if v { "on" } else { "off" });
    }

    fn picker_card(&mut self, ui: &mut egui::Ui, key: &str, title: &str, note: &str, enabled: bool) -> bool {
        let (values, labels) = self.choices(key);
        let mut cur = self.s.get(key).to_owned();
        let mut changed = false;
        card_why(ui, self.t(title), if note.is_empty() { "" } else { self.t(note) }, self.more(note), self.t("why"), enabled, 270.0, |ui| {
            changed = picker(ui, key, &values, &labels, &mut cur, 250.0);
        });
        if changed {
            self.s.set(key, cur);
        }
        changed
    }

    /// The display name of the active console/performance profile.
    fn profile_label(&self) -> &'static str {
        crate::profiles::label(&crate::play::effective_console(&self.s))
    }

    /// Keeps the Console profile in step with the choices: a preset profile (`PS5 Pro`,
    /// `Performance`) whose preset choice was changed falls back to its base console, so
    /// `launcher.ini`, the environment and `settings.ini` agree on the profile in effect.
    fn reconcile_profile(&mut self) -> bool {
        let base = {
            let s = &self.s;
            crate::profiles::drifted_base(s.get("console"), |key| s.get(key))
        };
        let Some(base) = base else { return false };
        self.s.set("console", base);
        true
    }

    /// Applies the profile's preset hooks.
    fn apply_profile_hooks(&mut self, id: &str) {
        let Some(def) = crate::profiles::get(id) else { return };
        let was_ultra = self.s.on("quality_ultra");
        for &(key, value) in def.hooks {
            self.s.set(key, value);
        }
        if was_ultra && !self.s.on("quality_ultra") {
            self.ultra_back();
        }
    }

    /// Selects a profile and applies its preset hooks (Series S/X keep their existing behaviour).
    fn set_profile(&mut self, id: &str) {
        self.s.set("console", id);
        self.apply_profile_hooks(id);
    }

    /// The Console profile picker with a subtitle that follows the active profile.
    fn console_picker_card(&mut self, ui: &mut egui::Ui) -> bool {
        let (values, labels) = self.choices("console");
        let mut cur = self.s.get("console").to_owned();
        let mut desc = crate::profiles::get(&cur).map_or("", |p| p.description).to_owned();
        if let Some(def) = crate::profiles::get(&cur).filter(|p| !p.hooks.is_empty()) {
            let hooks: Vec<String> = def.hooks.iter().map(|(k, v)| format!("{k}: {v}")).collect();
            desc = format!("{desc} Preset over {}: {}.", def.base_console, hooks.join(", "));
        }
        let mut changed = false;
        card_why(ui, self.t("console"), &desc, "", "", true, 270.0, |ui| {
            changed = picker(ui, "console", &values, &labels, &mut cur, 250.0);
        });
        if changed {
            self.set_profile(&cur);
        }
        changed
    }

    fn header(&mut self, ui: &mut egui::Ui) {
        let rect = ui.max_rect();
        ui.painter().hline(rect.x_range(), rect.top()+1.0, Stroke::new(2.0, c::cyan()));
        ui.horizontal_centered(|ui| {
            ui.add_space(18.0);
            if ui.selectable_label(self.page == HOME, RichText::new("Mothercore").font(head_font(16.0))).clicked() {
                if self.setup.is_some() { self.fix_setup(); } else { self.page = HOME; }
            }
            ui.label(RichText::new(format!("v{}", self.root.version)).color(c::sub()));
            for (i, (_, label, _)) in TOOLS.iter().enumerate() {
                let n = TABS.len() + i;
                if ui.selectable_label(self.page == n, *label).clicked() { self.page = n; }
            }
            if let Some(hw) = &self.hw {
                let room = (rect.right() - ui.cursor().left() - 180.0).max(0.0);
                let label = crate::theme_fx::fit_text(ui, &hw.gpu, &small(), room);
                ui.label(RichText::new(label).font(small()).color(c::cyan()));
            }
        });
        let mut lang_value = self.lang.code().to_owned();
        let langs: Vec<String> = Lang::ALL.iter().map(|l| l.code().to_owned()).collect();
        let names: Vec<String> = Lang::ALL.iter().map(|l| l.name().to_owned()).collect();
        let mut changed = false;
        let lang_rect = Rect::from_min_size(pos2(rect.right()-164.0, rect.top()+8.0), vec2(150.0, 30.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(lang_rect), |ui| {
            ui.horizontal(|ui| {
                changed = picker(ui, "ui_language", &langs, &names, &mut lang_value, lang_rect.width());
            });
        })
        .response
        .on_hover_text(self.t("lang_tip"));
        if changed {
            self.s.set("ui_language", &lang_value);
            self.lang = App::lang_of(&lang_value);
            if matches!(self.lang, Lang::ZhCn | Lang::ZhTw) {
                fonts(ui.ctx(), true);
            }
            self.lang_arg = None;
        }
    }

    /// Starts counting the on-disk shader cache (files and megabytes) on a worker thread, so a
    /// large cache never blocks the UI thread.
    fn refresh_cache_stats(&mut self) {
        let Some(layer) = self.root.layer.clone() else {
            self.cache_rx = None;
            self.cache_files = 0;
            self.cache_mb = Some(0);
            self.cache_at = Some(std::time::Instant::now());
            return;
        };
        let dir = paths::cache_dir(&layer.home, self.s.get("cache_dir"));
        let (tx, rx) = channel();
        self.cache_rx = Some(rx);
        self.cache_at = Some(std::time::Instant::now());
        std::thread::spawn(move || {
            let _ = tx.send(paths::folder_stats(&dir));
        });
    }

    /// Takes a finished background cache count, and starts a new one at startup, after an
    /// invalidation, or every 60 seconds. Never blocks the UI thread.
    fn poll_cache_stats(&mut self) {
        if let Some(rx) = &self.cache_rx {
            match rx.try_recv() {
                Ok((files, mb)) => {
                    self.cache_rx = None;
                    self.cache_files = files;
                    self.cache_mb = Some(mb);
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.cache_rx = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        const CACHE_STATS_EVERY: std::time::Duration = std::time::Duration::from_secs(60);
        if self.cache_rx.is_none()
            && self.cache_at.is_none_or(|at| at.elapsed() >= CACHE_STATS_EVERY)
        {
            self.refresh_cache_stats();
        }
    }

    /// Drops the cached cache count and any in-flight scan after the cache changed.
    fn invalidate_cache_stats(&mut self) {
        self.cache_rx = None;
        self.cache_at = None;
        self.cache_files = 0;
        self.cache_mb = None;
    }

    /// The page of tab `n`: the launcher's cards with F10's options of the same sections among them, then
    /// F10's other sections of its group.
    fn page_tab(&mut self, ui: &mut egui::Ui, n: usize) {
        self.opts.placed.clear();
        self.opts.shown.clear();
        match n {
            1 => self.settings_display(ui),
            PERFORMANCE => self.settings_performance(ui),
            3 => self.settings_picture(ui),
            4 => self.settings_input(ui),
            5 => self.settings_overlay(ui),
            _ => {
                let parts = [self.t("adv_game"), self.t("adv_launcher")];
                if let Some(part) = tab_row(ui, &parts, usize::from(self.adv_launcher)) {
                    self.adv_launcher = part == 1;
                }
                ui.add_space(4.0);
                if self.adv_launcher {
                    self.settings_launcher(ui);
                    return;
                }
                self.settings_advanced(ui);
            }
        }
        if let Some((_, _, Some(group))) = TABS.get(n) {
            self.page_options(ui, group);
        }
    }

    /// Overlay tab: the performance panel, the menu's look, languages and button icons.
    fn settings_overlay(&mut self, ui: &mut egui::Ui) {
        head(ui, self.t("set_overlay"), true);
        self.toggle_card(ui, "perf_panel", "perf", "perf_note", true);
        {
            // As the game takes it: `steam`, Medium's value until 0.3.6-beta, is Medium here too.
            let style_now = play::overlay_style_of(self.s.get("overlay_style"));
            let set_style = &mut self.s;
            card_why(
                ui,
                "Overlay mode",
                "Full (Cyber-Glass HUD), Medium (compact two-row bar) or Small (one-line panel); shared with F10 in settings.ini.",
                "",
                "",
                true,
                350.0,
                |ui| {
                    ui.horizontal(|ui| {
                        // Added right to left so the row reads Full, Medium, Small.
                        if chip(ui, "Small", style_now == "mini", 110.0, 32.0).clicked() {
                            set_style.set("overlay_style", "mini");
                        }
                        if chip(ui, "Medium", style_now == "wide", 110.0, 32.0).clicked() {
                            set_style.set("overlay_style", "wide");
                        }
                        if chip(ui, "Full", style_now == "classic", 110.0, 32.0).clicked() {
                            set_style.set("overlay_style", "classic");
                        }
                    });
                },
            );
        }
        self.f10_here(ui, &["look.section.panels", "look.section.panel_small"]);
        {
            let menu_style_now = self.s.get("menu_style").to_owned();
            let set_style = &mut self.s;
            card_why(
                ui,
                "Menu style",
                "The look of the F10 menu: Classic (dark card with round corners) or MC Style (square stone blocks and pixel letters).",
                "",
                "",
                true,
                350.0,
                |ui| {
                    ui.horizontal(|ui| {
                        if chip(ui, "MC Style", menu_style_now == "modern", 110.0, 32.0).clicked() {
                            set_style.set("menu_style", "modern");
                        }
                        if chip(ui, "Classic", menu_style_now != "modern", 110.0, 32.0).clicked() {
                            set_style.set("menu_style", "new");
                        }
                    });
                },
            );
        }
        self.picker_card(ui, "language", "game_language", "game_language_note", true);
        self.picker_card(ui, "prompts", "prompts", "prompts_note", true);
        self.f10_here(ui, &["look.section.language"]);
    }

    /// Advanced tab, the launcher's settings: its window, updates, the shader cache's folder, saves and
    /// backups, the add-ons it starts, and variables and arguments for the game.
    fn settings_launcher(&mut self, ui: &mut egui::Ui) {
        head(ui, self.t("grp_launcher"), true);
        {
            let theme_now = self.theme().to_owned();
            let themes: Vec<(String, String)> = crate::theme::catalogue().iter().map(|e| (e.id.clone(), e.name.clone())).collect();
            let (theme_title, theme_note) = (self.t("t_theme").to_owned(), self.t("t_theme_note").to_owned());
            let set_theme = &mut self.s;
            card_why(ui, &theme_title, &theme_note, "", "", true, themes.len() as f32 * 118.0 - 8.0, |ui| {
                ui.horizontal(|ui| {
                    // Added right to left so the row keeps the catalogue's left-to-right order.
                    for (id, name) in themes.iter().rev() {
                        if chip(ui, name, theme_now.eq_ignore_ascii_case(id), 110.0, 32.0).clicked() {
                            set_theme.set("theme", id.as_str());
                        }
                    }
                });
            });
        }
        self.toggle_card(ui, "close_on_play", "close_on_play", "", true);
        self.toggle_card(ui, "tray", "t_tray", "t_tray_note", true);
        self.page_tools(ui, 1);
        self.saves_section(ui);
        head(ui, self.t("grp_preload"), false);
        self.toggle_card(ui, "rpc", "m_rpc_auto", "m_rpc_note", true);
        self.toggle_card(ui, "owned_dlc", "m_owned_dlc", "m_owned_dlc_note", true);
        head(ui, self.t("grp_extra"), false);
        let field = |ui: &mut egui::Ui, text: &mut String| {
            ui.add_sized(vec2(ui.available_width(), 32.0), egui::TextEdit::singleline(text).font(body()).align(Align2::LEFT_CENTER).margin(vec2(10.0, 6.0))).changed()
        };
        let mut extra = self.s.get("extra").to_owned();
        card(ui, self.t("extra_title"), self.t("extra"), true, |ui| {
            field(ui, &mut extra);
        });
        if let Some(note) = play::non_parity_note(&extra) {
            banner(ui, &note, true);
        }
        self.s.set("extra", extra.trim());
        if let Some(layer) = self.root.layer.as_ref() {
            let has_native = layer.native_exe().is_some();
            let has_classic = layer.classic_exe().is_some();
            let current = match self.s.get("engine").trim().to_ascii_lowercase().as_str() {
                "classic" | "hle" => "classic",
                "native" => "native",
                _ if has_native => "native",
                _ => "classic",
            };
            let note = match (has_native, has_classic) {
                (true, true) => "Choose between Mothercore Native (0.5) and Classic HLE in this folder.",
                (true, false) => "Mothercore Native (0.5) engine detected.",
                (false, true) => "Classic HLE engine detected (drop mothercore-native.exe beside it to switch).",
                (false, false) => "No engine binary found.",
            };
            let mut pick = current.to_owned();
            card(ui, "Engine", note, true, |ui| {
                egui::ComboBox::from_id_salt("engine_mode")
                    .selected_text(if pick == "native" { "Native (0.5)" } else { "Classic (HLE)" })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut pick, "native".to_owned(), "Native (0.5)");
                        ui.selectable_value(&mut pick, "classic".to_owned(), "Classic (HLE)");
                    });
            });
            if pick != current {
                self.s.set("engine", &pick);
            }
        }
        let mut args = self.s.get("custom_args").to_owned();
        let mut changed = false;
        card(ui, "Custom launch args", "Extra engine arguments, split on whitespace.", true, |ui| changed = field(ui, &mut args));
        if changed {
            self.s.set("custom_args", &args);
        }
        head(ui, self.t("t_reset"), false);
        if actions(ui, self.t("t_reset"), self.t("t_reset_note"), true, &[self.t("b_reset")]).is_some() {
            self.ask(self.t("m_reset"), Kind::Question, Then::Reset);
        }
        if actions(ui, self.t("t_page"), self.t("t_page_note"), true, &[self.t("b_open")]).is_some() {
            paths::open(paths::REPO_URL);
        }
    }

    /// Advanced tab, the game's part: the console profile, the start, and the experimental,
    /// processor and diagnostics switches; F10's own follow.
    fn settings_advanced(&mut self, ui: &mut egui::Ui) {
        head(ui, "Profiles", true);
        self.console_picker_card(ui);
        self.toggle_card(ui, "skip_intro", "skip_intro", "skip_intro_note", true);
        self.page_advanced(ui);
    }

    /// Home: the launch-only bench console.
    fn bench_card(&mut self, ui: &mut egui::Ui) {
        let mut bench = self.s.get("bench_mode").to_owned();
        let values: Vec<String> = ["off", "series-s", "series-x"].iter().map(|s| (*s).to_owned()).collect();
        let labels: Vec<String> = ["Off", "Series S", "Series X"].iter().map(|s| (*s).to_owned()).collect();
        let mut changed = false;
        card_why(ui, "Bench profile", "Launch-only console override for benchmark passes; leaves the saved Console profile unchanged.", "", "", true, 270.0, |ui| {
            changed = picker(ui, "bench_mode", &values, &labels, &mut bench, 250.0);
        });
        if changed {
            self.s.set("bench_mode", &bench);
        }
    }

    /// Dora's PC Setup page: what the PC has (from the hardware probe), then the
    /// memory/cache diagnostics from Tools.
    fn page_pcsetup(&mut self, ui: &mut egui::Ui) {
        fn row(ui: &mut egui::Ui, cap: &str, val: &str, col: egui::Color32) {
            ui.spacing_mut().interact_size.y = 20.0;
            ui.horizontal(|ui| {
                ui.label(RichText::new(cap.to_owned()).font(desc()).color(c::dim()));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new(val.to_owned()).font(body()).color(col));
                });
            });
        }
        fn drive_of(p: &str) -> String {
            let b = p.as_bytes();
            if b.len() >= 2 && b[1] == b':' {
                p[..2].to_owned()
            } else {
                "—".into()
            }
        }
        ui.label(RichText::new("PC Setup").font(head_font(22.0)).color(c::text()));
        ui.label(
            RichText::new("What the PC has, and whether the game's runtime pieces are there.")
                .font(desc())
                .color(c::sub()),
        );
        ui.add_space(8.0);
        if button(ui, "Refresh", false, 120.0, 32.0).clicked() {
            self.hw = Some(system::hardware(self.root.layer.as_ref()));
        }
        ui.add_space(8.0);
        match &self.hw {
            None => {
                card(ui, "Collecting hardware info…", "", true, |ui| {
                    ui.label(RichText::new("One moment — the probe is still running.").font(desc()).color(c::dim()));
                });
            }
            Some(hw) => {
                let driver = hw
                    .driver
                    .as_ref()
                    .map(|d| format!("{} · {}", d.version, d.month_year()))
                    .unwrap_or_else(|| "—".into());
                let driver_col = if hw.driver.as_ref().is_some_and(|d| d.age_days() > 180) {
                    c::warn()
                } else {
                    c::text()
                };
                let (rebar, rebar_col) = match hw.rebar {
                    Some(true) => ("Enabled", c::good()),
                    _ => ("Not detected", c::sub()),
                };
                card(ui, "GPU and display", "", true, |ui| {
                    row(ui, "Adapter", &hw.gpu, c::text());
                    row(ui, "VRAM", &format!("{:.1} GB", hw.vram_gb), c::text());
                    row(ui, "Driver", &driver, driver_col);
                    row(ui, "Display", &format!("{}×{} @ {} Hz", hw.screen_w, hw.screen_h, hw.hz), c::text());
                    row(ui, "Resizable BAR", rebar, rebar_col);
                });
                card(ui, "Memory", "", true, |ui| {
                    row(ui, "System RAM", &format!("{:.1} GB", hw.ram_gb), c::text());
                    row(ui, "Pagefile", &format!("{:.1} of {:.1} GB free", hw.pagefile_avail_gb, hw.pagefile_total_gb), c::text());
                    row(ui, "Shader cache", &format!("{} pipelines · {} MB", self.cache_files, self.cache_mb.unwrap_or(0)), c::text());
                });
                let (setup_txt, setup_col) = match self.setup {
                    Some(m) => (self.missing_text(m), c::warn()),
                    None => ("All pieces present".to_owned(), c::good()),
                };
                let game_drive = drive_of(&self.s.get("game_dir"));
                let cache_drive = self
                    .root
                    .layer
                    .as_ref()
                    .map(|l| drive_of(&paths::cache_dir(&l.home, self.s.get("cache_dir")).display().to_string()))
                    .unwrap_or_else(|| "—".into());
                card(ui, "Runtime and storage", "", true, |ui| {
                    row(ui, "Runtime", &setup_txt, setup_col);
                    row(ui, "Game drive", &game_drive, c::sub());
                    row(ui, "Cache drive", &cache_drive, c::sub());
                });
            }
        }
        self.page_tools(ui, 2);
    }

    /// Dora's Logs tab: the tail of the run log, then the Tools file actions.
    fn page_logs(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("Logs").font(head_font(22.0)).color(c::text()));
        ui.label(
            RichText::new("The end of logs\\play.log — the game writes it while it runs.")
                .font(desc())
                .color(c::sub()),
        );
        ui.add_space(8.0);
        let mut open = false;
        ui.horizontal(|ui| {
            if button(ui, "Refresh", false, 110.0, 32.0).clicked() {
                self.log_at = None;
                self.log_sig = None;
            }
            if button(ui, "Open log folder", false, 150.0, 32.0).clicked() {
                open = true;
            }
        });
        if open {
            if let Some(l) = self.root.layer.clone() {
                let d = l.home.join("logs");
                let _ = std::fs::create_dir_all(&d);
                paths::open(&d.display().to_string());
            }
        }
        if self.log_at.is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(1)) {
            self.log_at = Some(std::time::Instant::now());
            let path = self.root.layer.as_ref().map(|l| l.home.join("logs").join("play.log"));
            let sig = path.as_ref().and_then(|p| file_sig(p));
            if sig.is_none() {
                self.log_sig = None;
                self.log_tail = Vec::new();
            } else if self.log_sig != sig {
                self.log_tail = path.as_ref().map(|p| read_log_tail(p, LOG_TAIL_BYTES, LOG_TAIL_LINES)).unwrap_or_default();
                self.log_sig = sig;
            }
        }
        ui.add_space(8.0);
        egui::Frame::new()
            .fill(c::page())
            .stroke(Stroke::new(1.0, c::line()))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(egui::Margin::same(10))
            .show(ui, |ui| {
                egui::ScrollArea::vertical().max_height(420.0).auto_shrink([false, false]).show(ui, |ui| {
                    if self.log_tail.is_empty() {
                        ui.label(RichText::new("No log yet — play once and the run log appears here.").font(desc()).color(c::dim()));
                    } else {
                        let text = self.log_tail.join("\n");
                        ui.label(RichText::new(text).font(egui::FontId::monospace(11.0)).color(c::sub()));
                    }
                });
            });
        let path_txt = self
            .root
            .layer
            .as_ref()
            .map(|l| l.home.join("logs").join("play.log").display().to_string())
            .unwrap_or_default();
        ui.label(RichText::new(path_txt).font(small()).color(c::dim()));
        self.page_tools(ui, 0);
    }

    fn footer(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let rect = ui.max_rect();
        let cy = rect.center().y;
        ui.painter().hline(rect.x_range(), rect.top() + 0.5, Stroke::new(1.0, c::line()));

        let preloading = self.preload_running();
        let ending = !preloading && !self.running.1.is_empty();
        let play_label = if preloading { "PRELOADING..." } else if ending { self.t("end_game") } else { self.t("play") };
        let play_w = if preloading { 190.0_f32 } else { 148.0_f32 };
        // The split pill: PLAY, a 4px seam, then the chevron's 36px half, which ends 24 in from
        // the window's edge. The chevron never takes any of PLAY's place.
        let (chev_w, chev_gap) = (36.0_f32, 4.0_f32);
        let chev_rect = Rect::from_min_max(pos2(rect.right() - 24.0 - chev_w, cy - 19.0), pos2(rect.right() - 24.0, cy + 19.0));
        let play_rect = Rect::from_min_max(pos2(chev_rect.left() - chev_gap - play_w, cy - 19.0), pos2(chev_rect.left() - chev_gap, cy + 19.0));
        let enabled = !preloading && self.play_ready();
        let clicked = crate::theme_fx::paint_play_pill(ui, play_rect, play_label, ending, enabled, "footer_play")
            .on_hover_text(self.play_tip())
            .clicked();

        // Dora's split pill: the chevron carries the same actions behind one menu. Its button
        // is bare and exactly the chevron's place, so no frame of its own spreads over the seam
        // or PLAY: the pill's colours and the glyph are painted below.
        let chev = ui
            .scope_builder(egui::UiBuilder::new().max_rect(chev_rect), |ui| {
                ui.with_layout(egui::Layout::centered_and_justified(egui::Direction::TopDown), |ui| {
                    egui::menu::MenuButton::from_button(egui::Button::new("").frame(false).min_size(chev_rect.size()))
                        .ui(ui, |ui| {
                            let preload_running = self.preload_running();
                            let preload_label = if preload_running { "Preloading..." } else { "Preload Shaders" };
                            if ui.add_enabled(!preload_running && self.play_ready(), egui::Button::new(preload_label)).clicked() {
                                ui.close();
                                self.start_preload();
                            }
                            if ending {
                                if ui.button(self.t("end_game")).clicked() {
                                    ui.close();
                                    self.ask(self.t("m_end_game"), Kind::Question, Then::EndOnly(self.running.1.clone()));
                                }
                            } else if ui.button(self.t("play")).clicked() {
                                ui.close();
                                self.play(ctx, 0);
                            }
                            ui.separator();
                            if ui.button("Open logs folder").clicked() {
                                ui.close();
                                if let Some(l) = self.root.layer.clone() {
                                    let d = l.home.join("logs");
                                    let _ = std::fs::create_dir_all(&d);
                                    paths::open(&d.display().to_string());
                                }
                            }
                            if ui.button("Logs & diagnostics").clicked() {
                                ui.close();
                                self.page = LOGS;
                            }
                        })
                        .0
                })
            })
            .inner
            .inner;
        // As the PLAY pill is painted: tinted in the accent while a game runs, otherwise in the
        // theme's colour. It stays lit while PLAY is off: logs and the console choice are then
        // what it is for.
        let (fill, stroke, ink) = if ending {
            (if chev.hovered() { c::alpha(c::accent(), 62) } else { c::alpha(c::accent(), 38) }, c::alpha(c::accent(), 155), c::white())
        } else {
            let fill = if chev.is_pointer_button_down_on() {
                c::alpha(c::cyan(), 72)
            } else if chev.hovered() {
                c::alpha(c::cyan(), 54)
            } else {
                c::alpha(c::cyan(), 34)
            };
            let stroke = if chev.hovered() { c::alpha(c::cyan_hover(), 165) } else { c::alpha(c::cyan_hover(), 95) };
            (fill, stroke, c::white())
        };
        let corner = CornerRadius::same(19);
        ui.painter().rect_filled(chev_rect, corner, fill);
        ui.painter().rect_stroke(chev_rect, corner, Stroke::new(1.0, stroke), StrokeKind::Inside);
        // The head font has no glyph for a down chevron, so two strokes stand in for it.
        let (cx, cy_glyph) = (chev_rect.center().x, chev_rect.center().y);
        let glyph = Stroke::new(1.6, ink);
        ui.painter().line_segment([pos2(cx - 4.0, cy_glyph - 2.0), pos2(cx, cy_glyph + 2.0)], glyph);
        ui.painter().line_segment([pos2(cx, cy_glyph + 2.0), pos2(cx + 4.0, cy_glyph - 2.0)], glyph);

        // Status indicator and the Enter keycap left of PLAY, both only where the row has
        // room for them.
        let t = ui.input(|i| i.time);
        let kw = ui.fonts_mut(|f| f.layout_no_wrap("Enter".to_owned(), small(), c::sub()).size().x) + 16.0;
        let key = Rect::from_min_size(pos2(play_rect.left() - 12.0 - kw, cy - 11.0), vec2(kw, 22.0));
        let ok = self.setup.is_none();
        let dot_pos = pos2(rect.left() + 28.0, cy);
        let status_w = if ok { 150.0 } else { 120.0 };
        if dot_pos.x + 12.0 + status_w + 12.0 < key.left() {
            if ok {
                crate::theme_fx::paint_pulse_dot(ui, dot_pos, c::good(), t);
                paint_text(ui, pos2(dot_pos.x + 12.0, cy), Align2::LEFT_CENTER, "ALL SYSTEMS OPTIMAL", small(), c::sub());
            } else {
                ui.painter().circle_filled(dot_pos, 3.5, c::accent());
                paint_text(ui, pos2(dot_pos.x + 12.0, cy), Align2::LEFT_CENTER, "SETUP REQUIRED", small(), c::accent());
            }
            // Dim while PLAY is off: Enter does nothing then.
            let (line, ink) = if enabled { (c::keycap(), c::sub()) } else { (c::line(), c::dim()) };
            ui.painter().rect_stroke(key, CornerRadius::same(4), Stroke::new(1.0, line), StrokeKind::Inside);
            paint_text(ui, key.center(), Align2::CENTER_CENTER, "Enter", small(), ink);
        }

        if clicked && ending {
            self.ask(self.t("m_end_game"), Kind::Question, Then::EndOnly(self.running.1.clone()));
        } else if clicked {
            self.play(ctx, 0);
        }
    }

    // ---- pages ----

    fn page_game(&mut self, ui: &mut egui::Ui, _ctx: &egui::Context) {
        ui.columns(3, |cols| {
            for (i, col) in cols.iter_mut().enumerate() {
                card_frame().show(col, |ui| {
                    ui.set_min_height(160.0);
                    ui.set_width(ui.available_width());
                    match i {
                        0 => {
                            ui.label(RichText::new(self.profile_label()).color(c::cyan()).font(title_font()));
                            ui.label(format!("{}  /  {}", self.s.get("resolution"), self.s.get("upscaler")));
                            ui.label(self.play_tip());
                            if let Some(missing) = self.setup {
                                if ui.button(self.missing_text(missing)).clicked() { self.fix_setup(); }
                            } else if self.running.1.is_empty() && ui.add_enabled(self.play_ready(), egui::Button::new(self.t("play")).fill(c::cyan()).min_size(vec2(ui.available_width(), 34.0))).clicked() {
                                self.play(_ctx, 0);
                            }
                        }
                        1 => {
                            ui.label(RichText::new(self.t("reco")).font(title_font()));
                            if let Some(hw) = &self.hw {
                                ui.label(format!("{} / {:.0} GB", hw.gpu, hw.vram_gb));
                                if ui.button(self.t("b_reco")).clicked() { self.recommend(false, false); }
                            } else { ui.label(self.t("reco_wait")); }
                            if ui.add_enabled(!self.undo.is_empty(), egui::Button::new("Restore previous settings")).clicked() {
                                for (key, value) in self.undo.drain(..) { self.s.set(key, value); }
                            }
                        }
                        _ => {
                            ui.label(RichText::new("Mothercore").font(title_font()));
                            for (key, value) in [
                                ("F9  Performance", self.label_of("overlay_style", play::overlay_style_of(self.s.get("overlay_style")))),
                                ("F10  Settings", self.label_of("menu_style", self.s.get("menu_style"))),
                                ("Owned DLC", self.s.get("owned_dlc").to_owned()),
                            ] {
                                ui.horizontal(|ui| {
                                    ui.label(key);
                                    ui.label(RichText::new(value).color(c::cyan()));
                                });
                            }
                            if self.has_nvidia && let Some(mb) = self.nv_heap_state.0 {
                                ui.label(format!("NVIDIA shader heap  {mb} MB"));
                            }
                            if ui.button(self.t("grp_memory")).clicked() {
                                self.page = PERFORMANCE;
                                self.scroll_to_memory = true;
                            }
                        }
                    }
                });
            }
        });
        ui.add_space(10.0);
        // Dora's three numbers under the hero: equal-width cards, one label size and one
        // value size so they line up, and every value cut to its card at the default width.
        {
            let session = self
                .running
                .0
                .map(|t| {
                    let s = t.elapsed().as_secs();
                    format!("{}:{:02}", s / 60, s % 60)
                })
                .unwrap_or_else(|| "—".into());
            let game_name = if self.s.get("game_dir").is_empty() {
                "—".to_owned()
            } else {
                "Game executable".to_owned()
            };
            let gap = 8.0_f32;
            let w = ((ui.available_width() - 2.0 * gap) / 3.0).max(80.0);
            let value_font = FontId::new(pt(11.0), FontFamily::Name("semibold".into()));
            // The frame's margins and its line, both sides.
            let inner_w = (w - 30.0).max(20.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for (cap, val) in [
                    ("SHADER CACHE", format!("{} · {} MB", self.cache_files, self.cache_mb.unwrap_or(0))),
                    ("SESSION", session),
                    ("GAME", game_name),
                ] {
                    egui::Frame::new()
                        .fill(c::card())
                        .stroke(Stroke::new(1.0, c::card_line()))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(egui::Margin::symmetric(14, 10))
                        .show(ui, |ui| {
                            ui.set_width(inner_w);
                            ui.vertical(|ui| {
                                ui.label(RichText::new(cap).font(cond(9.5)).color(c::dim()));
                                ui.add_space(2.0);
                                let shown = crate::theme_fx::fit_text(ui, &val, &value_font, inner_w);
                                ui.label(RichText::new(shown).font(value_font.clone()).color(c::text()));
                            });
                        });
                }
            });
            ui.add_space(10.0);
        }
        {
            const PRELOAD_NOTE: &str =
                "Compiles every pipeline into the on-disk shader cache now, so the game starts without the hitches.";
            let preload_running = self.preload_running();
            let (mut start_clicked, mut cancel_clicked) = (false, false);
            if preload_running {
                card(ui, "Preload Shaders", PRELOAD_NOTE, true, |ui| {
                    if let Some(p) = &self.preload {
                        let fraction = if p.total > 0 { (p.compiled as f32 / p.total as f32).clamp(0.0, 1.0) } else { 0.0 };
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(format!("Compiling shaders: {} / {}", p.compiled, p.total)).font(body()).color(c::text()));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if button(ui, "Cancel", false, 96.0, 28.0).clicked() {
                                    cancel_clicked = true;
                                }
                                ui.add_space(8.0);
                                ui.label(RichText::new(format!("{:.0}%", fraction * 100.0)).font(body()).color(c::cyan()));
                            });
                        });
                        ui.add_space(6.0);
                        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 8.0), egui::Sense::hover());
                        let rad = CornerRadius::same(4);
                        ui.painter().rect_filled(rect, rad, c::card_line());
                        if fraction > 0.0 {
                            let fill = Rect::from_min_max(rect.min, pos2(rect.left() + rect.width() * fraction, rect.bottom()));
                            ui.painter().rect_filled(fill, rad, c::cyan());
                        }
                    }
                });
            } else {
                let note = match self.preload.as_ref().map(|p| &p.state) {
                    Some(PreloadState::Done) => format!("Preload complete. Shaders cached. {PRELOAD_NOTE}"),
                    Some(PreloadState::Failed(msg)) => format!("{PRELOAD_NOTE} Error: {msg}"),
                    _ => PRELOAD_NOTE.to_owned(),
                };
                card_why(ui, "Preload Shaders", &note, "", "", self.play_ready(), 170.0, |ui| {
                    if button(ui, "Preload Shaders", true, 150.0, 32.0).clicked() {
                        start_clicked = true;
                    }
                });
            }
            if cancel_clicked && let Some(mut p) = self.preload.take() {
                // Cancel ends only this preload child (never a separately launched game) and
                // reaps it so its process id disappears from the running check at once. The
                // game's own running state is left alone.
                let _ = p.run.child.kill();
                let _ = p.run.child.wait();
            }
            if start_clicked {
                self.start_preload();
            }
        }
        head(ui, self.t("grp_game"), false);
        // The game folder: a field and Browse.
        let mut dir = self.s.get("game_dir").to_owned();
        let mut browse = false;
        let mut find_game = false;
        let mut field = None;
        // Outlined in the accent while this is what setup lacks.
        let lacks_folder = matches!(self.setup, Some(Missing::Game(_)));
        let line = if lacks_folder { c::accent() } else { c::card_line() };
        let folder = card_frame().stroke(Stroke::new(1.0, line)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(self.t("game_folder")).font(title_font()));
                ui.add_space(14.0);
                ui.label(RichText::new(self.t("browse_desc")).font(desc()).color(c::sub()));
            });
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                let bw = button_width(ui, self.t("browse"), 0.0);
                let fw = button_width(ui, "Find game", 0.0);
                field = Some(ui.add_sized(vec2(ui.available_width() - bw - fw - 20.0, 32.0), egui::TextEdit::singleline(&mut dir).font(body()).align(Align2::LEFT_CENTER).margin(vec2(10.0, 6.0))));
                browse = button(ui, self.t("browse"), false, bw, 32.0).clicked();
                find_game = button(ui, "Find game", false, fw, 32.0).clicked();
            });
        });
        ui.add_space(CARD_GAP);
        let typing = field.as_ref().is_some_and(egui::Response::has_focus);
        // Sent here by the header's pill or the hero's note: the field in view, the cursor in it.
        if self.goto == Some(Goto::GameFolder) {
            self.goto = None;
            // Scrolled to only where it is not in view, clear of the fades at the page's edges.
            if !ui.clip_rect().shrink2(vec2(0.0, 48.0)).contains_rect(folder.response.rect) {
                ui.scroll_to_rect(folder.response.rect, Some(Align::Center));
            }
            if let Some(field) = field {
                field.request_focus();
            }
        }
        if browse && self.folder_rx.is_none() {
            let (tx, rx) = channel();
            let (title, start) = (self.t("browse_desc"), dir.clone());
            std::thread::spawn(move || {
                let _ = tx.send(paths::pick_folder(title, &start, false));
            });
            self.folder_rx = Some((rx, "game_dir"));
        }
        if find_game && self.folder_rx.is_none() {
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let _ = tx.send(crate::paths::find_game());
            });
            self.folder_rx = Some((rx, "game_dir"));
        }
        // A trailing backslash comes off a folder picked or pasted, but not off one being typed:
        // taken off as it is typed, `D:\` would lose its backslash and the next letter join `D:`.
        self.s.set("game_dir", if typing { dir.as_str() } else { dir.trim_end_matches('\\') });
        if let Check::New(r) = &self.check {
            let mut title = fmt(self.t("home_upd"), &[&r.version_text()]);
            if r.is_test() {
                title = format!("{title} ({})", self.t("upd_tests"));
            }
            let b = fmt(self.t("b_update"), &[&r.version_text()]);
            let url = r.notes_url();
            match actions(ui, &title, self.t("home_upd_note"), self.task.is_none(), &[&b, self.t("b_notes")]) {
                Some(0) => self.on_update(),
                Some(_) => paths::open(&url),
                None => {}
            }
        }
        // A driver of the card older than half a year: said, with the maker's page, until the
        // player dismisses it for that driver (a laptop maker's driver may be all there is).
        if let Some(d) = self.hw.as_ref().and_then(|h| h.driver.clone())
            && d.age_days() > system::DRIVER_OLD_DAYS
            && self.s.get("driver_dismissed") != d.version
        {
            let note = fmt(self.t("drv_old_note"), &[&d.month_year(), &d.version]);
            match actions(ui, self.t("drv_old"), &note, true, &[self.t("b_driver"), self.t("b_driver_dismiss")]) {
                Some(0) => paths::open(d.page),
                Some(_) => self.s.set("driver_dismissed", d.version.as_str()),
                None => {}
            }
        }
        // Windows holding the PC below its speed (battery saver, the battery, a saving plan or
        // power mode): said while it lasts, read again every few seconds.
        if self.power.0.is_none_or(|t| t.elapsed() > std::time::Duration::from_secs(5)) {
            self.power = (Some(std::time::Instant::now()), system::power_limit());
        }
        if let Some(why) = self.power.1 {
            banner(ui, &fmt(self.t("power_note"), &[self.t(why)]), true);
        }
        // The profile named, with the way to where it is chosen.
        let profile = format!("{}: {}", self.t("console"), self.profile_label());
        let about = crate::profiles::get(self.s.get("console")).map_or("", |p| p.description);
        if actions(ui, &profile, about, true, &[self.t("b_change")]).is_some() {
            self.page = ADVANCED;
            self.adv_launcher = false;
        }
        self.bench_card(ui);
        let status_top = ui.cursor().top();
        head(ui, self.t("grp_status"), false);
        self.status(ui);
        // Sent here for what the Status list holds (the layer, the Agility SDK and its Get it).
        if self.goto == Some(Goto::Status) {
            self.goto = None;
            ui.scroll_to_rect(Rect::from_min_size(pos2(ui.min_rect().left(), status_top), vec2(ui.available_width(), 120.0)), Some(Align::TOP));
        }
    }

    fn status(&mut self, ui: &mut egui::Ui) {
        let layer = self.root.layer.clone();
        let l = layer.as_ref();
        #[derive(Clone, Copy, PartialEq)]
        enum Dot {
            Good,
            Warn,
            Bad,
        }
        let mut rows: Vec<(&str, Dot, String, String, Option<deps::Set>)> = Vec::new();
        let found = self.t("found").to_owned();
        match l {
            Some(layer) => rows.push(("st_layer", Dot::Good, found.clone(), layer.exe.display().to_string(), None)),
            None => rows.push(("st_layer", Dot::Bad, self.t("not_found").to_owned(), String::new(), None)),
        }
        if play::has_agility(l) {
            rows.push(("st_agility", Dot::Good, found.clone(), l.map(|l| l.bin.join("D3D12").join("D3D12Core.dll").display().to_string()).unwrap_or_default(), None));
        } else {
            rows.push(("st_agility", Dot::Bad, self.t("agility_missing").to_owned(), String::new(), Some(deps::Set::Agility)));
        }
        if play::has_fsr(l) {
            rows.push(("st_fsr", Dot::Good, found.clone(), l.map(|l| l.bin.join("fsr").display().to_string()).unwrap_or_default(), None));
        } else {
            rows.push(("st_fsr", Dot::Warn, self.t("fsr_missing").to_owned(), String::new(), Some(deps::Set::Fsr)));
        }
        if self.has_nvidia {
            if play::has_dlss(l) {
                rows.push(("st_dlss", Dot::Good, found.clone(), l.map(|l| l.bin.join("dlss").display().to_string()).unwrap_or_default(), None));
            } else {
                rows.push(("st_dlss", Dot::Warn, self.t("dlss_missing").to_owned(), String::new(), Some(deps::Set::Dlss)));
            }
        }
        if play::has_xess(l) {
            rows.push(("st_xess", Dot::Good, found.clone(), l.map(|l| l.bin.join("xess").display().to_string()).unwrap_or_default(), None));
        } else {
            rows.push(("st_xess", Dot::Warn, self.t("xess_missing").to_owned(), String::new(), Some(deps::Set::Xess)));
        }
        // Streamline: NVIDIA cards only (DLSS frame generation's other backend, OptiScaler's way in).
        if self.has_nvidia {
            if play::has_streamline(l) {
                rows.push(("st_streamline", Dot::Good, found.clone(), l.map(|l| l.bin.join("streamline").display().to_string()).unwrap_or_default(), None));
            } else {
                rows.push(("st_streamline", Dot::Warn, self.t("streamline_missing").to_owned(), String::new(), Some(deps::Set::Streamline)));
            }
        }
        if self.s.on("sdl_pads") {
            if play::has_sdl(l) {
                rows.push(("st_sdl", Dot::Good, found.clone(), l.map(|l| l.bin.join("sdl").display().to_string()).unwrap_or_default(), None));
            } else {
                rows.push(("st_sdl", Dot::Warn, self.t("sdl_missing").to_owned(), String::new(), Some(deps::Set::Sdl)));
            }
        }
        // Resizable BAR: the game's buffers written straight into the card's memory (1.7.1);
        // without it each frame takes longer to prepare.
        // Off in use but on in the card (or unknown): this Windows or driver gives no way to map
        // it, not the BIOS (1.7.5: the card was said off when it was on).
        match self.hw.as_ref().map(|h| (h.rebar, h.bar)) {
            // A card with no Resizable BAR at all: nothing to turn on, said plainly.
            _ if self.hw.as_ref().is_some_and(|h| h.bar_none) => {
                rows.push(("st_rebar", Dot::Warn, self.t("rebar_none").to_owned(), self.t("rebar_none_tip").to_owned(), None))
            }
            Some((Some(true), _)) => rows.push(("st_rebar", Dot::Good, self.t("rebar_on").to_owned(), self.t("rebar_tip").to_owned(), None)),
            Some((Some(false), Some(false))) => rows.push(("st_rebar", Dot::Warn, self.t("rebar_off").to_owned(), self.t("rebar_tip").to_owned(), None)),
            Some((Some(false), _)) => rows.push(("st_rebar", Dot::Warn, self.t("rebar_unused").to_owned(), self.t("rebar_unused_tip").to_owned(), None)),
            _ => {}
        }
        if let Some(d) = self.hw.as_ref().and_then(|h| h.driver.clone()) {
            let old = d.age_days() > system::DRIVER_OLD_DAYS;
            let text = fmt(self.t(if old { "drv_state_old" } else { "drv_state" }), &[&d.month_year(), &d.version]);
            rows.push(("st_driver", if old { Dot::Warn } else { Dot::Good }, text, d.page.to_owned(), None));
        }
        let dir = self.s.get("game_dir").trim().to_owned();
        let game = match self.game_state() {
            GameExe::Ok => (Dot::Good, self.t("game_ok").to_owned()),
            GameExe::Empty(n) => (Dot::Bad, fmt(self.t("game_empty"), &[&paths::format_bytes(n)])),
            GameExe::Cloud => (Dot::Bad, self.t("game_cloud").to_owned()),
            GameExe::Missing => (Dot::Bad, if dir.is_empty() { self.t("game_none") } else { self.t("game_wrong") }.to_owned()),
        };
        rows.push(("st_game", game.0, game.1, dir, None));
        match (l, self.cache_mb) {
            (Some(layer), Some(mb)) => rows.push((
                "st_cache",
                Dot::Good,
                if mb == 0 { self.t("cache_empty").to_owned() } else { fmt(self.t("cache_mb"), &[&mb.to_string()]) },
                paths::cache_dir(&layer.home, self.s.get("cache_dir")).display().to_string(),
                None,
            )),
            _ => rows.push(("st_cache", Dot::Bad, "-".to_owned(), String::new(), None)),
        }
        let busy = self.task.is_some();
        let mut get: Option<deps::Set> = None;
        egui::Frame::new().fill(c::card()).stroke(Stroke::new(1.0, c::card_line())).corner_radius(CornerRadius::same(6)).inner_margin(egui::Margin::symmetric(14, 6)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let name_w = rows.iter().map(|r| ui.fonts_mut(|f| f.layout_no_wrap(self.t(r.0).to_owned(), body(), c::text()).size().x)).fold(0.0, f32::max) + 24.0;
            for (key, dot, value, tip, set) in &rows {
                ui.horizontal(|ui| {
                    ui.set_min_height(28.0);
                    let (r, _) = ui.allocate_exact_size(vec2(14.0, 28.0), Sense::hover());
                    ui.painter().circle_filled(r.center(), 5.0, match dot {
                        Dot::Good => c::good(),
                        Dot::Warn => c::warn(),
                        Dot::Bad => c::bad(),
                    });
                    let w = name_w.min(ui.available_width() * 0.45);
                    ui.allocate_ui_with_layout(vec2(w, 28.0), Layout::left_to_right(Align::Center), |ui| {
                        ui.set_min_width(w);
                        ui.add(egui::Label::new(RichText::new(self.t(key)).font(body())).truncate());
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if let Some(set) = set {
                            let url = match set {
                                deps::Set::Agility => paths::AGILITY_PAGE,
                                deps::Set::Fsr => paths::FSR_PAGE,
                                deps::Set::Dlss => paths::DLSS_PAGE,
                                deps::Set::Xess => paths::XESS_PAGE,
                                deps::Set::Sdl => paths::SDL_PAGE,
                                deps::Set::Streamline => paths::STREAMLINE_PAGE,
                            };
                            let r = ui.add_enabled_ui(!busy && self.root.layer.is_some(), |ui| button(ui, self.t("get_it"), false, 60.0, 26.0)).inner;
                            if r.on_hover_text(format!("{}\n{url}", self.t("get_it_tip"))).clicked() {
                                get = Some(*set);
                            }
                        }
                        let resp = ui.add(egui::Label::new(RichText::new(value).font(body()).color(c::sub())).truncate());
                        if !tip.is_empty() {
                            resp.on_hover_text(tip);
                        }
                    });
                });
            }
        });
        ui.add_space(4.0);
        if let Some(task) = &self.task
            && let Work::Deps(_) = task.work
        {
            let p = task.progress.lock().map(|p| p.clone()).unwrap_or_default();
            banner(ui, &format!("… {p}"), false);
        }
        if let Some(set) = get {
            self.start_task(Work::Deps(vec![set]));
        }
    }

    /// Display & Scaling tab: the window, HDR and the upscaler.
    fn settings_display(&mut self, ui: &mut egui::Ui) {
        head(ui, self.t("grp_window"), true);
        self.picker_card(ui, "window_mode", "window", "window_note", true);
        if system::displays().len() > 1 || self.s.get("monitor") != "primary" {
            self.picker_card(ui, "monitor", "monitor", "monitor_note", true);
        }
        self.picker_card(ui, "resolution", "resolution", "resolution_note", true);
        self.toggle_card(ui, "screen_size", "screen", "screen_note", true);
        self.toggle_card(ui, "hdr", "hdr", "hdr_note", true);
        self.f10_here(ui, &["look.section.output", "look.section.hdr"]);
        self.page_upscaler(ui);
        self.f10_here(ui, &["look.section.upscaler"]);
    }

    /// Performance tab: frames, frame generation, the card's memory and the pipelines.
    fn settings_performance(&mut self, ui: &mut egui::Ui) {
        head(ui, self.t("rate"), true);
        // The cap: any whole number of frames a second. Default (the game's own rate), 30,
        // 40 and 60 are chips; any other number is typed, dragged or stepped one by one in a field
        // that shows beside them while it is the cap, or once Custom is clicked: the number is shown
        // by one control at a time, not by a chip and a field both.
        let saved = play::rate_choice(self.s.get("frame_rate"));
        let mut rate = saved.unwrap_or(60);
        let mut custom = self.rate_custom || ![30, 40, 60].contains(&rate);
        let mut own = saved.is_none() && !custom;
        let custom_label = self.t("rate_custom");
        let own_label = self.t("v_default");
        let chips = chip_width(ui, own_label, 0.0) + chip_width(ui, custom_label, 0.0) + 3.0 * chip_width(ui, "60", 44.0) + 4.0 * 8.0;
        let room = chips + if custom { 8.0 + 2.0 * 46.0 + 90.0 + 4.0 * 8.0 } else { 0.0 };
        // The least window with long words (Russian): the chips give up padding.
        let tight = room > ui.available_width() - 30.0;
        card_why(ui, self.t("rate"), self.t("rate_note"), self.more("rate_note"), self.t("why"), true, room, |ui| {
            if tight {
                ui.spacing_mut().button_padding.x = 8.0;
            }
            // One horizontal row, right-aligned against the card edge. (The row comes before the
            // right region, so chips are added right to left to read Default, 30, 40, 60, Custom.)
            ui.horizontal(|ui| {
                if chip(ui, custom_label, custom, 0.0, 32.0).clicked() {
                    custom = true;
                    own = false;
                }
                for v in [60, 40, 30] {
                    if chip(ui, &v.to_string(), rate == v && !custom && !own, 44.0, 32.0).clicked() {
                        rate = v;
                        custom = false;
                        own = false;
                    }
                }
                if chip(ui, own_label, own, 0.0, 32.0).clicked() {
                    own = true;
                    custom = false;
                }
                if custom {
                    ui.add_space(8.0);
                    if button(ui, "+", false, 32.0, 32.0).clicked() {
                        rate += 1;
                    }
                    ui.add_sized(vec2(88.0, 32.0), egui::DragValue::new(&mut rate).range(play::RATE_RANGE).speed(0.25).suffix(" FPS"));
                    if button(ui, "\u{2212}", false, 32.0, 32.0).clicked() {
                        rate -= 1;
                    }
                }
            });
        });
        self.rate_custom = custom;
        let rate = rate.clamp(*play::RATE_RANGE.start(), *play::RATE_RANGE.end());
        self.s.set("frame_rate", if own { "default".to_owned() } else { rate.to_string() });
        self.toggle_card(ui, "vsync", "vsync", "vsync_note", true);
        self.toggle_card(ui, "even_pacing", "pacing", "pacing_note", true);
        // Frame generation takes its pictures from the upscaler: off with the game's own anti-aliasing.
        let upscaled = self.upscaled();
        self.picker_card(ui, "frame_generation", "framegen", "framegen_note", upscaled);
        self.f10_here(ui, &["look.section.frames", "look.section.generation"]);
        head(ui, self.t("grp_memory"), false);
        if self.scroll_to_memory {
            ui.scroll_to_cursor(Some(Align::TOP));
            self.scroll_to_memory = false;
        }
        self.picker_card(ui, "texture_detail", "texture", "texture_note", true);
        self.picker_card(ui, "stream_budget", "budget", "budget_note", true);
        self.picker_card(ui, "texture_upgrades", "upgrades", "upgrades_note", true);
        if self.has_nvidia {
            self.nv_heap_card(ui);
        }
        self.f10_here(ui, &["look.section.detail", "look.section.memory"]);
        head(ui, self.t("grp_pipelines"), false);
        self.toggle_card(ui, "pipelines_all", "all_pipes", "all_pipes_note", true);
    }

    /// Picture tab: exposure, the view and Ultra quality.
    fn settings_picture(&mut self, ui: &mut egui::Ui) {
        head(ui, self.t("set_picture"), true);
        self.toggle_card(ui, "first_person", "first_person", "first_person_note", true);
        let mut tenths = (self.s.get("exposure").parse::<f64>().unwrap_or(0.0) * 10.0).round() as i32;
        let lang = self.lang;
        card_why(ui, self.t("exposure"), self.t("exposure_note"), "", "", true, 270.0, |ui| {
            let v = f64::from(tenths) / 10.0;
            let mut shown = if tenths == 0 { "0.0".to_owned() } else { format!("{v:+.1}") };
            if lang.decimal_comma() {
                shown = shown.replace('.', ",");
            }
            ui.spacing_mut().slider_width = 194.0;
            let r = ui.add(egui::Slider::new(&mut tenths, -20..=20).show_value(false).handle_shape(egui::style::HandleShape::Circle).trailing_fill(true));
            if r.double_clicked() {
                tenths = 0;
            }
            ui.label(RichText::new(shown).font(body()));
        });
        let v = f64::from(tenths) / 10.0;
        self.s.set("exposure", if tenths == 0 { "0".to_owned() } else { format!("{v:.1}") });
        self.f10_here(ui, &["look.section.image", "look.section.camera"]);
        banner(ui, self.t("live_note"), false);
        head(ui, self.t("grp_ultra"), false);
        let was_ultra = self.s.on("quality_ultra");
        self.toggle_card(ui, "quality_ultra", "ultra", "ultra_note", true);
        if was_ultra && !self.s.on("quality_ultra") {
            self.ultra_back();
        }
    }

    fn page_upscaler(&mut self, ui: &mut egui::Ui) {
        ui.add_space(8.0);
        let fsr = play::has_fsr(self.root.layer.as_ref());
        ui.horizontal(|ui| {
            ui.label(RichText::new(self.t("grp_aa").to_uppercase()).font(cond(11.5)).color(c::sub()));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                for (key, value, label) in [("pre_fps", "fsr performance", "v_fsr_performance"), ("pre_balanced", "fsr quality", "v_fsr_quality"), ("pre_best", "fsr native", "v_fsr_native")] {
                    let sel = self.s.get("upscaler") == value && self.s.get("fsr_version") == "newest" && self.s.get("sharpening") == "default";
                    let r = ui.add_enabled_ui(fsr, |ui| {
                        egui::Button::new(RichText::new(self.t(key)).font(head_font(10.0)).color(if sel { c::text() } else { c::sub() }))
                            .fill(c::field())
                            .stroke(Stroke::new(if sel { 1.5 } else { 1.0 }, if sel { c::accent() } else { c::field_line() }))
                            .corner_radius(CornerRadius::same(5))
                            .min_size(vec2(60.0, 30.0))
                            .ui(ui)
                    });
                    if r.inner.on_hover_text(fmt(self.t("pre_tip"), &[self.t(label)])).clicked() {
                        self.s.set("upscaler", value);
                        self.s.set("fsr_version", "newest");
                        self.s.set("sharpening", "default");
                    }
                }
                ui.label(RichText::new(self.t("presets")).font(desc()).color(c::sub()));
            });
        });
        // One card for the upscaler, its controls under the texts: the family as chips, then that family's
        // quality in a dropdown (the mode word carries across a family switch), and below only the options
        // that belong to the chosen family. "game taa" is the title's own temporal upscaler: a
        // render size like the others', no upscaler options under it.
        let dlss = play::has_dlss(self.root.layer.as_ref());
        let chosen = self.s.get("upscaler").to_owned();
        let family = match chosen.split(' ').next() {
            Some(by @ ("dlss" | "fsr" | "dittosr" | "default")) => by,
            _ => "game taa",
        };
        // "game taa" alone has no mode word, so a family switch from it starts at native instead of
        // writing an invalid "fsr taa"/"dlss taa". The default alone renders at the layer's own size,
        // performance.
        let mode = match family {
            "game taa" => chosen.strip_prefix("game taa ").unwrap_or("native"),
            _ => chosen.split_once(' ').map_or("performance", |(_, m)| m),
        }
        .to_owned();
        let upscaled = self.upscaled();
        let (all_values, all_labels) = self.choices("upscaler");
        let fam_prefix = format!("{family} ");
        let of_family = |v: &str| v == family || v.starts_with(&fam_prefix);
        let fam_values: Vec<String> = all_values.iter().filter(|v| of_family(v)).cloned().collect();
        let fam_labels: Vec<String> = all_values.iter().zip(&all_labels).filter(|(v, _)| of_family(v)).map(|(_, l)| l.clone()).collect();
        let (has_nvidia, ditto) = (self.has_nvidia, self.ditto());
        let families: Vec<(&str, &str)> = [
            ("default", self.t("v_default"), true),
            ("dlss", "DLSS", has_nvidia),
            ("fsr", "FSR", true),
            ("dittosr", "FidelityFX Direct", ditto),
            ("game taa", "TAA", true),
        ]
        .into_iter()
        .filter(|&(by, _, shown)| shown || by == family)
        .map(|(by, label, _)| (by, label))
        .collect();
        let mut quality = chosen.clone();
        card(ui, self.t("upscaler"), self.t("upscaler_note"), true, |ui| {
            ui.horizontal_wrapped(|ui| {
                for &(by, label) in &families {
                    if chip(ui, label, by == family, 64.0, 32.0).clicked() && by != family {
                        quality = match by {
                            "default" | "game taa" => by.to_owned(),
                            _ => format!("{by} {mode}"),
                        };
                    }
                }
                if fam_values.len() > 1 {
                    let mut of_the_family = chosen.clone();
                    if picker(ui, "upscaler", &fam_values, &fam_labels, &mut of_the_family, 230.0) {
                        quality = of_the_family;
                    }
                }
            });
        });
        if quality != chosen {
            self.s.set("upscaler", quality);
        }
        // FSR 4 is AMD's: on any other card the newest is FSR 3.1 whatever is chosen, so there
        // the card says that, off, in place of a choice that does nothing. (The saved choice is
        // left alone: it counts again on an AMD card.) A card not read yet keeps the choice.
        if family == "fsr" {
            if self.hw.as_ref().is_none_or(|h| system::is_amd(&h.gpu)) {
                self.picker_card(ui, "fsr_version", "fsr_version", "fsr_version_note", fsr);
            } else {
                let (values, labels) = self.choices("fsr_version");
                let mut effective = "3.1".to_owned();
                card_why(ui, self.t("fsr_version"), self.t("fsr_version_other"), "", "", false, 270.0, |ui| {
                    picker(ui, "fsr_version", &values, &labels, &mut effective, 250.0);
                });
            }
        }
        // Sharpening belongs to the upscaler's dispatch: with the game's own anti-aliasing there is
        // nothing for it to attach to, so it is not shown at all.
        if family != "game taa" {
            self.picker_card(ui, "sharpening", "sharpening", "sharpening_note", upscaled);
        }
        let up = self.s.get("upscaler");
        if !fsr && !dlss {
            banner(ui, self.t("no_upscaler"), true);
        } else if !upscaled && family != "game taa" {
            banner(ui, self.t("no_fsr"), true);
        } else if up.ends_with(" native") && self.s.get("console") == "series-s" {
            // The Series S profile has no room for native size at boot: PLAY makes it quality.
            banner(ui, self.t("native_series_s"), true);
        } else if !up.ends_with(" native") && family != "game taa" {
            banner(ui, self.t("upscaling_note"), false);
        }
        if up.starts_with("dlss ") {
            banner(ui, "User override: an explicit DLSS choice differs from the console default (Default).", true);
        }
    }

    /// NVIDIA Profile Inspector shader heap control inside Quality -> Card Memory.
    fn nv_heap_card(&mut self, ui: &mut egui::Ui) {
        let enabled = self.root.layer.is_some() && !self.nv_heap_busy;
        let active_mb = self.nv_heap_state.0;
        let mut choice = self.nv_heap_choice;
        let mut apply_clicked = false;

        egui::Frame::new()
            .fill(c::card())
            .stroke(Stroke::new(1.0, c::card_line()))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(egui::Margin::symmetric(14, 8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                egui::Sides::new().shrink_left().spacing(20.0).show(
                    ui,
                    |ui| {
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("NVIDIA Inspector Shader Heap").font(title_font()).color(c::text()));
                                let (badge, col, bg) = match active_mb {
                                    Some(mb) if mb >= 1024 => (
                                        format!("Driver: {mb} MB"),
                                        c::good(),
                                        Color32::from_rgba_unmultiplied(52, 211, 153, 24),
                                    ),
                                    Some(mb) => (
                                        format!("Driver: {mb} MB"),
                                        c::warn(),
                                        Color32::from_rgba_unmultiplied(245, 196, 66, 24),
                                    ),
                                    None => (
                                        "Driver: unknown".to_owned(),
                                        c::dim(),
                                        Color32::from_rgba_unmultiplied(134, 154, 174, 20),
                                    ),
                                };
                                egui::Frame::new()
                                    .fill(bg)
                                    .stroke(Stroke::new(1.0, Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), 80)))
                                    .corner_radius(CornerRadius::same(4))
                                    .inner_margin(egui::Margin::symmetric(6, 2))
                                    .show(ui, |ui| {
                                        ui.label(RichText::new(badge).font(small()).color(col));
                                    });
                            });
                            ui.add(
                                egui::Label::new(
                                    RichText::new("Sets the NVIDIA driver shader heap (0x001ABC0F) for mothercore.exe to prevent 0x887A0005 Device Lost crashes.")
                                        .font(desc())
                                        .color(c::sub()),
                                )
                                .wrap(),
                            );
                            if let Some((msg, is_err)) = &self.nv_heap_note {
                                ui.add_space(4.0);
                                ui.label(RichText::new(msg).font(small()).color(if *is_err { c::warn() } else { c::good() }));
                            }
                        });
                    },
                    |ui| {
                        ui.add_enabled_ui(enabled, |ui| {
                            ui.horizontal(|ui| {
                                // Added right to left.
                                let apply_label = if self.nv_heap_busy { "Applying..." } else { "Apply (Admin)" };
                                if button(ui, apply_label, false, 108.0, 30.0).clicked() {
                                    apply_clicked = true;
                                }
                                for (mb, label) in [(2048u32, "2048 MB"), (1024u32, "1024 MB"), (512u32, "512 MB")] {
                                    let sel = choice == mb;
                                    let btn = egui::Button::new(
                                        RichText::new(label).font(small()).color(if sel { c::cyan_hover() } else { c::sub() }),
                                    )
                                    .fill(if sel { Color32::from_rgb(17, 32, 46) } else { c::field() })
                                    .stroke(Stroke::new(1.0, if sel { c::cyan() } else { c::field_line() }))
                                    .corner_radius(CornerRadius::same(5))
                                    .min_size(vec2(62.0, 30.0))
                                    .ui(ui);
                                    if btn.clicked() {
                                        choice = mb;
                                    }
                                }
                            });
                        });
                    },
                );
            });
        ui.add_space(CARD_GAP);
        self.nv_heap_choice = choice;

        if apply_clicked && let Some(layer) = self.root.layer.clone() {
            self.nv_heap_busy = true;
            self.nv_heap_note = Some((format!("Applying {choice} MB via administrator prompt..."), false));
            let (tx, rx) = channel();
            std::thread::spawn(move || {
                let err = services::apply_nv_heap_elevated(&layer, choice).err();
                let updated = services::nv_heap_mb(&layer);
                let _ = tx.send((updated, err));
            });
            self.nv_heap_state.1 = Some(rx);
        }
    }

    /// The Ultra quality switch turned off: the levels it put in the game's file back to the title's
    /// own ([`play::ultra_off`]).
    fn ultra_back(&self) {
        if let Some(layer) = &self.root.layer
            && let Err(e) = play::ultra_off(layer, self.s.get("game_dir"))
        {
            eprintln!("ultra quality not put back: {e}");
        }
    }

    /// Input & Audio tab: the input mode, the mouse, controllers and the game's audio.
    fn settings_input(&mut self, ui: &mut egui::Ui) {
        head(ui, self.t("grp_input"), true);
        self.picker_card(ui, "input", "input", "input_note", true);
        head(ui, self.t("grp_mouse"), false);
        self.picker_card(ui, "mouse_sens", "sens", "", true);
        self.toggle_card(ui, "invert_y", "invert", "invert_note", true);
        self.f10_here(ui, &["look.section.mouse"]);
        head(ui, self.t("grp_pad"), false);
        // Under SDL the DualSense's trigger effects and light bar are not sent: the switch is off there.
        let sdl = self.s.on("sdl_pads");
        self.picker_card(ui, "ds_triggers", "triggers", if sdl { "triggers_sdl" } else { "triggers_note" }, !sdl);
        let was = self.s.on("sdl_pads");
        self.toggle_card(ui, "sdl_pads", "sdl", "sdl_note", true);
        // Turned on with SDL3 not here: fetched at once (as the status row's Get would).
        if !was && self.s.on("sdl_pads") && !play::has_sdl(self.root.layer.as_ref()) && self.task.is_none() && self.root.layer.is_some() {
            self.start_task(Work::Deps(vec![deps::Set::Sdl]));
        }
        if let Some(task) = &self.task
            && let Work::Deps(_) = task.work
        {
            let p = task.progress.lock().map(|p| p.clone()).unwrap_or_default();
            banner(ui, &format!("… {p}"), false);
        }
        self.f10_here(ui, &["look.section.pad"]);
        banner(ui, self.t("pad_note"), false);
        head(ui, self.t("grp_audio"), false);
        self.picker_card(ui, "audio_lock", "audio_lock", "audio_lock_note", true);
    }

    /// F10's options: the catalogue in the launcher's language, asked for where it is not here yet, and
    /// the values of its files, read again where they changed.
    fn f10_state(&mut self, ui: &egui::Ui) -> F10State {
        let Some(layer) = self.root.layer.clone() else { return F10State::Without("opt_no_layer") };
        let lang = self.lang;
        self.flush_save();
        let o = &mut self.opts;
        if let Some((l, rx)) = &o.rx
            && let Ok(cat) = rx.try_recv()
        {
            o.cat = Some((*l, cat.map(Arc::new)));
            o.rx = None;
            o.read = None;
        }
        if o.cat.as_ref().is_none_or(|(l, _)| *l != lang) && o.rx.as_ref().is_none_or(|(l, _)| *l != lang) {
            let (tx, rx) = channel();
            let code = lang.code();
            let asked = layer.clone();
            std::thread::spawn(move || {
                let _ = tx.send(options::load(&asked, code));
            });
            o.rx = Some((lang, rx));
        }
        let cat = match &o.cat {
            Some((l, Some(cat))) if *l == lang => cat.clone(),
            Some((l, None)) if *l == lang => return F10State::Without("opt_unavailable"),
            _ => {
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
                return F10State::Waiting;
            }
        };
        let Some(files) = options::Files::of(&layer, self.s.get("game_dir")) else { return F10State::Without("opt_no_game") };
        let o = &mut self.opts;
        let sig = options_sig(&files);
        if o.files.as_ref() != Some(&files) || o.read.is_none() {
            o.values = options::Values::read(&cat, &files);
            o.files = Some(files.clone());
            o.sig = Some(sig);
            o.read = Some(std::time::Instant::now());
        } else if o.read.is_some_and(|t| t.elapsed().as_secs_f32() >= 1.0) {
            o.read = Some(std::time::Instant::now());
            if o.sig.as_ref() != Some(&sig) {
                o.values = options::Values::read(&cat, &files);
                o.files = Some(files.clone());
                o.sig = Some(sig);
            }
        }
        ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
        F10State::Ready(cat, files)
    }

    /// The options of `section` the launcher's own cards do not choose, as cards: a change is written to
    /// F10's file at once ([`options`]).
    fn f10_cards(&mut self, ui: &mut egui::Ui, section: &options::Section, files: &options::Files) {
        let (not_written, next_start) = (self.t("opt_not_written"), self.t("opt_next_start"));
        let managed = options::managed(&self.s);
        for opt in section.opts.iter().filter(|o| !managed.contains(&o.key.as_str())) {
            let values: Vec<String> = opt.values.iter().map(|v| v.0.clone()).collect();
            let labels: Vec<String> = opt.values.iter().map(|v| v.1.clone()).collect();
            let mut cur = self.opts.values.get(opt).to_owned();
            // The catalogue says when a change counts; only what waits for the next start says so.
            let note = if opt.when == options::When::Start { format!("{} {next_start}", opt.help) } else { opt.help.clone() };
            let mut changed = false;
            card_why(ui, &opt.name, &note, "", "", true, 270.0, |ui| {
                changed = picker(ui, &format!("opt_{}", opt.key), &values, &labels, &mut cur, 250.0);
            });
            let o = &mut self.opts;
            if changed {
                o.error = options::write(files, &mut o.values, opt, &cur).err().map(|e| format!("{not_written}: {e}"));
            }
            o.shown.push(opt.clone());
        }
    }

    /// F10's sections `ids` under the launcher's heading they belong to, with no heading of their own.
    /// Nothing while the catalogue is not here: [`App::page_options`], at the page's end, says why.
    fn f10_here(&mut self, ui: &mut egui::Ui, ids: &[&'static str]) {
        self.opts.placed.extend_from_slice(ids);
        if let F10State::Ready(cat, files) = self.f10_state(ui) {
            for section in cat.tabs.iter().flat_map(|t| &t.sections).filter(|s| ids.contains(&s.id.as_str())) {
                self.f10_cards(ui, section, &files);
            }
        }
    }

    /// The rest of F10's group `group`: its sections no launcher heading took in ([`App::f10_here`]), each
    /// under its own, and the page's F10 options back to their defaults.
    fn page_options(&mut self, ui: &mut egui::Ui, group: &str) {
        let (cat, files) = match self.f10_state(ui) {
            F10State::Ready(cat, files) => (cat, files),
            F10State::Waiting => {
                ui.label(RichText::new("…").font(body()).color(c::sub()));
                return;
            }
            F10State::Without(why) => {
                banner(ui, self.t(why), true);
                return;
            }
        };
        let managed = options::managed(&self.s);
        for section in cat.sections_of(group) {
            if self.opts.placed.contains(&section.id.as_str()) || section.opts.iter().all(|o| managed.contains(&o.key.as_str())) {
                continue;
            }
            head(ui, &section.title, false);
            if section.untested() {
                banner(ui, self.t("opt_untested"), true);
            }
            self.f10_cards(ui, section, &files);
        }
        if let Some(e) = &self.opts.error {
            banner(ui, e, true);
        }
        if self.opts.shown.is_empty() {
            return;
        }
        ui.add_space(8.0);
        if button(ui, self.t("opt_reset"), false, 0.0, 30.0).on_hover_text(self.t("opt_reset_tip")).clicked() {
            let not_written = self.t("opt_not_written");
            let o = &mut self.opts;
            o.error = None;
            for opt in &o.shown {
                if o.values.get(opt) != opt.default
                    && let Err(e) = options::write(&files, &mut o.values, opt, &opt.default)
                {
                    o.error = Some(format!("{not_written}: {e}"));
                }
            }
        }
    }

    fn page_advanced(&mut self, ui: &mut egui::Ui) {
        // DLSS frame generation's backend: Streamline only on an NVIDIA card with it fetched and
        // DLSS's frames asked for; otherwise the picker is off and Mothercore's own is used.
        if self.has_nvidia && self.s.get("frame_generation").starts_with("dlss") {
            let usable = play::streamline_usable(&self.s, self.root.layer.as_ref());
            self.picker_card(ui, "fg_backend", "fg_backend", "fg_backend_note", usable);
        }
        head(ui, self.t("grp_weather"), false);
        self.toggle_card(ui, "weather_fix", "weather", "weather_note", true);
        self.f10_here(ui, &["look.section.weather"]);
        head(ui, self.t("grp_rt"), false);
        self.toggle_card(ui, "rt_omm", "rt_omm", "rt_omm_note", true);
        head(ui, self.t("grp_cpu"), false);
        self.toggle_card(ui, "priority", "prio", "prio_note", true);
        self.toggle_card(ui, "mmcss", "mmcss", "mmcss_note", true);
        head(ui, self.t("grp_debug"), false);
        self.toggle_card(ui, "metrics", "metrics", "metrics_note", true);
    }

    /// Where the shader cache lives: Mothercore's own `cache` folder by default, or one chosen (another
    /// drive with room, a faster one). Typed or picked; Default goes back to Mothercore's folder.
    fn cache_folder_card(&mut self, ui: &mut egui::Ui, bw: f32) {
        let Some(layer) = self.root.layer.clone() else { return };
        let mut dir = paths::cache_dir(&layer.home, self.s.get("cache_dir")).display().to_string();
        let (mut browse, mut default, mut typed) = (false, false, None);
        card(ui, self.t("cache_folder"), self.t("cache_folder_note"), true, |ui| {
            ui.horizontal(|ui| {
                let field = ui.available_width() - 2.0 * bw - 20.0;
                let edit = ui.add_sized(vec2(field, 32.0), egui::TextEdit::singleline(&mut dir).font(body()).align(Align2::LEFT_CENTER).margin(vec2(10.0, 6.0)));
                browse = button(ui, self.t("browse"), false, bw, 32.0).clicked();
                default = button(ui, self.t("b_default"), false, bw, 32.0).clicked();
                // A typed folder counts when the field is left: no moving, as a typed path may be
                // half written.
                if edit.lost_focus() && !dir.trim().is_empty() {
                    typed = Some(PathBuf::from(dir.trim().trim_end_matches('\\')));
                }
            });
        });
        if let Some(t) = typed
            && t != paths::cache_dir(&layer.home, self.s.get("cache_dir"))
        {
            self.cache_folder_chosen(t);
        }
        if browse && self.folder_rx.is_none() {
            let (tx, rx) = channel();
            let (title, start) = (self.t("cache_folder_note").to_owned(), dir.clone());
            std::thread::spawn(move || {
                let _ = tx.send(paths::pick_folder(&title, &start, true));
            });
            self.folder_rx = Some((rx, "cache_dir"));
        }
        if default {
            self.cache_folder_chosen(layer.home.join("cache"));
        }
    }

    /// A new folder for the shader cache: kept, and what the old one holds offered to move there
    /// (a cache left behind means every shader compiled again).
    fn cache_folder_chosen(&mut self, to: PathBuf) {
        let Some(layer) = self.root.layer.clone() else { return };
        let from = paths::cache_dir(&layer.home, self.s.get("cache_dir"));
        if paths::nested(&from, &to) && from != to {
            self.say(self.t("m_cache_nested"), Kind::Warning);
            return;
        }
        if to == layer.home.join("cache") {
            self.s.set("cache_dir", "");
        } else {
            self.s.set("cache_dir", to.display().to_string().trim_end_matches('\\'));
        }
        self.invalidate_cache_stats();
        let mb = paths::folder_mb(&from);
        if from != to && mb > 0 {
            let ask = fmt(self.t("m_cache_move"), &[&mb.to_string(), &to.display().to_string()]);
            self.ask(ask, Kind::Question, Then::MoveCache(from, to));
        }
    }

    /// The last `play.log`'s mod-load failures, parsed again only when the log's file signature changes.
    fn mod_failures(&mut self, layer: &crate::paths::Layer) -> Vec<mods::Failure> {
        let path = layer.home.join("logs").join("play.log");
        let sig = file_sig(&path);
        if let Some((cached_path, cached_sig, failures)) = &self.mods_fail_cache
            && *cached_path == path && *cached_sig == sig
        {
            return failures.clone();
        }
        let failures = if sig.is_some() {
            std::fs::read(&path).map(|b| mods::failures(&String::from_utf8_lossy(&b))).unwrap_or_default()
        } else {
            Vec::new()
        };
        self.mods_fail_cache = Some((path, sig, failures.clone()));
        failures
    }

    /// The mods `mothercore.exe` loads from its mods folders, each with its switch (a mod turned off
    /// is renamed to `.off`), the switch for all of them, and the folder.
    fn page_mods(&mut self, ui: &mut egui::Ui) {
        let Some(layer) = self.root.layer.clone() else {
            banner(ui, self.t("m_no_layer"), true);
            return;
        };
        let view = match &self.mods_view {
            Some(v) => v.clone(),
            None => {
                let dirs = mods::dirs(&layer);
                let list = mods::list(&dirs);
                let failures = self.mod_failures(&layer);
                let v = ModsView { failures, dirs, list, opti: optiscaler::state(&layer.bin), available: mods::available(&mods::available_dir(&layer)) };
                self.mods_view = Some(v.clone());
                v
            }
        };
        self.optiscaler_cards(ui, &layer, &view.opti);
        self.available_cards(ui, &layer, &view.list, &view.available);
        self.preload_cards(ui, &layer);
        head(ui, self.t("grp_mods"), false);
        self.toggle_card(ui, "mods", "mods_load", "mods_load_note", true);
        let folders: Vec<String> = view.dirs.iter().map(|d| d.display().to_string()).collect();
        let note = fmt(self.t("mods_folders_note"), &[&folders.join("\n")]);
        let act = match actions(ui, self.t("mods_folders"), &note, true, &[self.t("b_open"), self.t("b_refresh")]) {
            Some(0) => "open",
            Some(_) => "refresh",
            None => "",
        };
        banner(ui, self.t("mods_trust"), true);
        if view.list.is_empty() {
            banner(ui, self.t("mods_none"), false);
        }
        let (on_word, off_word) = (self.t("on"), self.t("off"));
        let catalog = mods::catalog_notes(&view.dirs);
        let mut flip: Option<(usize, bool)> = None;
        for (i, m) in view.list.iter().enumerate() {
            let kb = paths::thousands(m.size.div_ceil(1024), self.lang.thousands());
            let mut note = format!("{}  ·  {kb} KB", m.dir.display());
            if let Some(t) = m.modified {
                note = format!("{note}  ·  {}", paths::local_time(t));
            }
            let cat = catalog.get(&m.name.to_ascii_lowercase());
            let title = match cat {
                Some(c) if !c.display_name.eq_ignore_ascii_case(&m.name) => format!("{} ({})", c.display_name, m.name),
                _ => m.name.clone(),
            };
            if let Some(first) = &m.shadowed_by {
                note = format!("{note}\n{}", fmt(self.t("mod_shadowed"), &[&first.display().to_string()]));
            } else if let Some(f) = mods::failure_of(m, &view.failures) {
                note = format!("{note}\n{}", fmt(self.t("mod_failed"), &[&f.code.to_string()]));
            } else if let Some(warn) = cat.and_then(|c| c.warning.as_deref()) {
                note = format!("{note}\n{warn}");
            }
            let mut on = m.on;
            card_why(ui, &title, &note, "", "", true, 190.0, |ui| {
                if toggle(ui, &mut on, on_word, off_word) {
                    flip = Some((i, on));
                }
            });
        }
        match act {
            "open" => {
                let dir = mods::main_dir(&layer);
                let _ = std::fs::create_dir_all(&dir);
                paths::open(&dir.display().to_string());
            }
            "refresh" => self.mods_view = None,
            _ => {}
        }
        if let Some((i, on)) = flip
            && let Some(m) = view.list.get(i)
        {
            if paths::game_running() {
                self.say(self.t("m_close_game"), Kind::Warning);
            } else if let Err(e) = mods::set_on(m, on) {
                self.say(fmt(self.t("m_mod_rename"), &[&m.path().display().to_string(), &e.to_string()]), Kind::Warning);
            }
            self.mods_view = None;
        }
    }

    /// Curated mods waiting in `mods-available` beside the mods folder: each can be installed
    /// with one click (its `.dll`/`.asi` files are copied into the mods folder, replacing
    /// nothing), and is then toggled like any mod there. Nothing is downloaded here.
    fn available_cards(&mut self, ui: &mut egui::Ui, layer: &paths::Layer, installed: &[mods::Mod], found: &[mods::Available]) {
        if found.is_empty() {
            return;
        }
        head(ui, self.t("grp_mods_available"), false);
        let mut pending: Option<usize> = None;
        for (i, a) in found.iter().enumerate() {
            let done = mods::is_installed(a, installed);
            let note = if done {
                self.t("m_mod_installed").to_owned()
            } else {
                fmt(self.t("m_mod_files"), &[&a.files.len().to_string()])
            };
            card(ui, &a.name, &note, true, |ui| {
                if !done && button(ui, self.t("m_mod_install"), false, 110.0, 32.0).clicked() {
                    pending = Some(i);
                }
            });
        }
        if let Some(i) = pending
            && let Some(a) = found.get(i)
        {
            if paths::game_running() {
                self.say(self.t("m_close_game"), Kind::Warning);
            } else if let Err(e) = mods::install(a, &mods::main_dir(layer)) {
                self.say(fmt(self.t("m_mod_install_failed"), &[&a.name, &e.to_string()]), Kind::Warning);
            }
            self.mods_view = None;
        }
    }

    /// Preloaded mods (SixM, Kerosene, VISE and the Discord Rich Presence bridge): each downloads
    /// from its own GitHub release, SHA-256 checked, and is put where its installer puts it. When
    /// the bridge is installed the launcher also starts it with the game (the `rpc` switch, in the
    /// launcher's settings, as the owned-DLC one is).
    fn preload_cards(&mut self, ui: &mut egui::Ui, layer: &paths::Layer) {
        head(ui, self.t("grp_preload"), false);
        banner(ui, self.t("m_preload_note"), false);
        let busy = self.task.is_some();
        let mods_dir = mods::main_dir(layer);
        let done_word = self.t("m_mod_installed").to_owned();
        let mut start = false;
        // Drop ticks for mods that are already installed (or were installed meanwhile).
        self.preload_sel.retain(|k| !mods::preload_installed(*k, &layer.bin, &mods_dir));
        for p in &mods::PRELOADS {
            let done = mods::preload_installed(p.kind, &layer.bin, &mods_dir);
            let note = if done {
                done_word.clone()
            } else {
                format!("{} · {} MB", p.version, (p.size >> 20).max(1))
            };
            let mut ticked = self.preload_sel.contains(&p.kind);
            let before = ticked;
            card_why(ui, p.name, &note, "", "", true, 160.0, |ui| {
                if done {
                    ui.label(RichText::new(done_word.as_str()).font(body()).color(c::good()));
                } else {
                    ui.checkbox(&mut ticked, RichText::new("Select").font(body()).color(c::text()));
                }
            });
            if !done && ticked != before {
                if ticked {
                    self.preload_sel.push(p.kind);
                } else {
                    self.preload_sel.retain(|k| *k != p.kind);
                }
            }
        }
        let count = self.preload_sel.len();
        if count > 0 {
            ui.add_enabled_ui(!busy, |ui| {
                if button(ui, &format!("Download selected ({count})"), true, 200.0, 34.0).clicked() {
                    start = true;
                }
            });
            ui.add_space(4.0);
        }
        if let Some(task) = &self.task
            && let Work::Preloads(..) = task.work
        {
            let p = task.progress.lock().map(|p| p.clone()).unwrap_or_default();
            banner(ui, &format!("… {p}"), false);
        }
        if start && !self.preload_sel.is_empty() {
            if paths::game_running() {
                self.say(self.t("m_close_game"), Kind::Warning);
            } else {
                let kinds = self.preload_sel.clone();
                let mut parts = Vec::new();
                for kind in &kinds {
                    if let Some(p) = mods::PRELOADS.iter().find(|p| p.kind == *kind) {
                        parts.push(fmt(self.t("m_preload_get"), &[p.name, p.version, &((p.size >> 20).max(1)).to_string(), p.url]));
                    }
                }
                let ask = format!("Download and install {} mods?\n\n{}", kinds.len(), parts.join("\n\n"));
                self.ask(ask, Kind::Question, Then::Preloads(kinds));
            }
        }
    }

    /// OptiScaler for frame generation on RTX 20 and 30 cards, and MFG Unlocker with it: each a
    /// switch that downloads and installs it into `bin` (asked first), or removes what the
    /// launcher installed. Off on a card that is not NVIDIA's (Streamline is NVIDIA's), unless
    /// installed: it can always be turned off.
    fn optiscaler_cards(&mut self, ui: &mut egui::Ui, layer: &paths::Layer, st: &optiscaler::State) {
        use optiscaler::Part;
        head(ui, self.t("grp_fg_tools"), true);
        let busy = self.task.is_some();
        let (on_word, off_word) = (self.t("on"), self.t("off"));
        let installed = st.manifest.optiscaler.is_some();
        let mut state = match &st.manifest.optiscaler {
            Some(v) if st.changed.is_empty() => fmt(self.t("os_state_on"), &[v]),
            Some(v) => fmt(self.t("os_state_changed"), &[v, &st.changed.join(", ")]),
            None if !st.foreign.is_empty() => fmt(self.t("os_state_foreign"), &[&st.foreign.join(", ")]),
            None => self.t("os_state_none").to_owned(),
        };
        if installed && !play::has_streamline(Some(layer)) {
            state = format!("{state}. {}", self.t("os_no_streamline"));
        }
        let key = if self.has_nvidia { "os_note" } else { "os_note_other" };
        let note = format!("{}\n{state}", self.t(key));
        let mut os_on = installed;
        let mut click: Option<(Part, bool)> = None;
        card_why(ui, self.t("os_title"), &note, self.more(key), self.t("why"), (self.has_nvidia || installed) && !busy, 190.0, |ui| {
            if toggle(ui, &mut os_on, on_word, off_word) {
                click = Some((Part::OptiScaler, os_on));
            }
        });
        let unlocker = st.manifest.unlocker.is_some();
        let mfg_state = match &st.manifest.unlocker {
            Some(v) => fmt(self.t("mfg_state_on"), &[v]),
            None if !st.foreign_unlocker.is_empty() => self.t("mfg_state_foreign").to_owned(),
            None => self.t("os_state_none").to_owned(),
        };
        let mfg_note = format!("{}\n{mfg_state}", fmt(self.t("mfg_note"), &[optiscaler::UNLOCKER_VERSION]));
        let mut mfg_on = unlocker;
        card_why(ui, self.t("mfg_title"), &mfg_note, "", "", (installed || unlocker) && !busy, 190.0, |ui| {
            if toggle(ui, &mut mfg_on, on_word, off_word) {
                click = Some((Part::Unlocker, mfg_on));
            }
        });
        if let Some(task) = &self.task
            && let Work::OptiScaler(..) = task.work
        {
            let p = task.progress.lock().map(|p| p.clone()).unwrap_or_default();
            banner(ui, &format!("… {p}"), false);
        }
        let Some((part, on)) = click else { return };
        if paths::game_running() {
            self.say(self.t("m_close_game"), Kind::Warning);
            return;
        }
        let bin = layer.bin.display().to_string();
        let foreign = match part {
            Part::OptiScaler => &st.foreign,
            Part::Unlocker => &st.foreign_unlocker,
        };
        if on && !foreign.is_empty() {
            self.say(fmt(self.t("m_os_foreign"), &[&foreign.join(", "), &bin]), Kind::Warning);
        } else if on {
            let ask = match part {
                Part::OptiScaler => fmt(self.t("m_os_get"), &[optiscaler::VERSION, &(optiscaler::SIZE >> 20).to_string(), &bin, optiscaler::PAGE]),
                Part::Unlocker => fmt(self.t("m_mfg_get"), &[optiscaler::UNLOCKER_VERSION, &(optiscaler::UNLOCKER_SIZE >> 20).max(1).to_string(), &bin, optiscaler::UNLOCKER_PAGE]),
            };
            self.ask(ask, Kind::Question, Then::OptiScaler(part));
        } else {
            match optiscaler::remove(&layer.bin, part) {
                Ok(r) => {
                    let removed = if r.removed.is_empty() { "-".to_owned() } else { r.removed.join(", ") };
                    let mut text = fmt(self.t("m_os_removed"), &[&bin, &removed]);
                    if !r.kept.is_empty() {
                        text = format!("{text}\n\n{}", fmt(self.t("m_os_kept"), &[&r.kept.join(", ")]));
                    }
                    self.say(text, Kind::Info);
                }
                Err(e) => self.say(fmt(self.t("m_os_failed"), &[&format!("{e:#}")]), Kind::Warning),
            }
            self.mods_view = None;
        }
    }

    /// Windows' GPU timeout: how long a card may take before Windows resets it (the run then
    /// ends with a device removal), read from the registry; raised to 10 s, or back to Windows'
    /// own, by `mothercore.exe tdr` run as Administrator.
    fn tdr_card(&mut self, ui: &mut egui::Ui) {
        let now = *self.tdr.0.get_or_insert_with(paths::tdr_delay);
        let note = fmt(self.t("t_tdr_note"), &[&now.unwrap_or(2).to_string()]);
        let busy = self.tdr.1.is_some();
        let mut run: Option<&'static str> = None;
        let bw = ["b_tdr_raise", "b_tdr_reset"].iter().map(|k| button_width(ui, self.t(k), 110.0)).fold(0.0, f32::max);
        card_why(ui, self.t("t_tdr"), &note, "", "", true, 2.0 * bw + 8.0, |ui| {
            // Added right to left.
            if now.is_some() {
                ui.add_enabled_ui(!busy, |ui| {
                    if button(ui, self.t("b_tdr_reset"), false, bw, 32.0).clicked() {
                        run = Some("tdr --reset");
                    }
                });
            }
            ui.add_enabled_ui(!busy && now.is_none_or(|s| s < 10), |ui| {
                if button(ui, self.t("b_tdr_raise"), false, bw, 32.0).clicked() {
                    run = Some("tdr --delay 10");
                }
            });
        });
        if let (Some(args), Some(layer)) = (run, &self.root.layer) {
            let exe = layer.exe.clone();
            let (tx, rx) = channel();
            std::thread::spawn(move || {
                let _ = tx.send(paths::run_elevated(&exe, args));
            });
            self.tdr.1 = Some(rx);
        } else if run.is_some() {
            self.say(self.t("m_no_layer"), Kind::Warning);
        }
    }

    /// Saves: open the saves folder, import saves from another build or
    /// launcher (backed up first), and the pre-launch backup switch.
    fn saves_section(&mut self, ui: &mut egui::Ui) {
        let layer = self.root.layer.clone();
        let saves_target = self.current_title_data().map(|(_, _, data)| data);
        let legacy = self.current_title_data().and_then(|(_, id, data)| {
            services::legacy_saves(&self.root, &id).map(|legacy| (legacy, data))
        });
        let note = if let (Some((legacy, _)), Some(active)) = (legacy, &saves_target) {
            format!(
                "{} Legacy saves found in {} — this build uses {}.",
                self.t("t_saves_note"),
                legacy.path.display(),
                active.display()
            )
        } else {
            self.t("t_saves_note").to_owned()
        };
        head(ui, self.t("t_saves"), false);
        let act = match actions(ui, self.t("t_saves"), &note, true, &[self.t("b_open"), self.t("b_import")]) {
            Some(0) => "saves",
            Some(_) => "import",
            None => "",
        };
        self.toggle_card(ui, "save_backup", "save_backup", "save_backup_note", true);
        if (act == "saves" || act == "import") && layer.is_none() {
            self.say(self.t("m_no_layer"), Kind::Warning);
        } else if act == "saves" {
            if let Some(l) = layer {
                let d = saves_target.unwrap_or_else(|| l.home.join("data"));
                let _ = std::fs::create_dir_all(&d);
                paths::open(&d.display().to_string());
            }
        } else if act == "import" {
            // A backup is the likeliest pick: the dialog opens on the backups folder.
            if paths::game_running() {
                self.say(self.t("m_close_game"), Kind::Warning);
            } else if let Some((layer, _)) = self.title_data()
                && self.folder_rx.is_none()
            {
                let backups = layer.home.join("backups");
                let start = if backups.is_dir() { backups } else { self.root.dir.clone() };
                let (tx, rx) = channel();
                let (title, start) = (self.t("import_pick").to_owned(), start.display().to_string());
                std::thread::spawn(move || {
                    let _ = tx.send(paths::pick_folder(&title, &start, false));
                });
                self.folder_rx = Some((rx, "import"));
            }
        }
    }

    /// The launcher's own work, by where it is: 0 the Logs page's, 1 the launcher's settings (updates and
    /// the shader cache), 2 the PC Setup page's.
    fn page_tools(&mut self, ui: &mut egui::Ui, part: u8) {
        let layer = self.root.layer.clone();
        let mut act = "";
        if part == 0 {
            head(ui, self.t("grp_files"), false);
            if actions(ui, self.t("t_logs"), self.t("t_logs_note"), true, &[self.t("b_open")]).is_some() {
                act = "logs";
            }
            if actions(ui, self.t("t_zip"), self.t("t_zip_note"), true, &[self.t("b_zip")]).is_some() {
                act = "zip";
            }
        }
        if part == 2 {
            head(ui, self.t("t_tdr"), false);
            self.tdr_card(ui);
        }
        if part == 1 {
            self.toggle_card(ui, "memory_check", "mem_check", "mem_check_note", true);
            head(ui, self.t("t_update"), false);
            let note = format!(
                "{}{}",
                fmt(self.t("upd_current"), &[&self.root.version]),
                match &self.check {
                    Check::Idle => String::new(),
                    Check::Checking(_) => self.t("upd_checking").to_owned(),
                    Check::Latest => self.t("upd_latest").to_owned(),
                    Check::New(r) => fmt(self.t("upd_new"), &[&r.version_text()]),
                    Check::Failed(e) => fmt(self.t("upd_failed"), &[e]),
                    Check::Dev => self.t("upd_dev").to_owned(),
                }
            );
            let can = !matches!(self.check, Check::Dev | Check::Checking(_)) && self.task.is_none();
            let mut labels = vec![match &self.check {
                Check::New(r) => fmt(self.t("b_update"), &[&r.version_text()]),
                _ => self.t("b_check").to_owned(),
            }];
            let notes = if let Check::New(r) = &self.check { Some(r.notes_url()) } else { None };
            if notes.is_some() {
                labels.push(self.t("b_notes").to_owned());
            }
            let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
            match (actions(ui, self.t("t_update"), &note, can, &labels), notes) {
                (Some(0), _) => act = "update",
                (Some(_), Some(url)) => paths::open(&url),
                _ => {}
            }
            // The test channel: test builds (pre-releases) offered as updates too; a check again
            // when it changes.
            let tests_were = self.s.on("update_tests");
            self.toggle_card(ui, "update_tests", "upd_tests", "upd_tests_note", true);
            if tests_were != self.s.on("update_tests") && self.task.is_none() && !matches!(self.check, Check::Dev) {
                self.start_check();
            }
            if let Some(task) = &self.task
                && let Work::Update(_) = task.work
            {
                let p = task.progress.lock().map(|p| p.clone()).unwrap_or_default();
                banner(ui, &format!("… {p}"), false);
            }
            head(ui, self.t("t_cache"), false);
            let bw = ["browse", "b_default"].iter().map(|k| button_width(ui, self.t(k), 110.0)).fold(0.0, f32::max);
            self.cache_folder_card(ui, bw);
            if actions(ui, self.t("t_cache"), self.t("t_cache_note"), true, &[self.t("b_clear")]).is_some() {
                act = "cache";
            }
        }
        if matches!(act, "logs" | "zip" | "cache") && layer.is_none() {
            self.say(self.t("m_no_layer"), Kind::Warning);
            return;
        }
        match act {
            "logs" => {
                if let Some(l) = layer {
                    let d = l.home.join("logs");
                    let _ = std::fs::create_dir_all(&d);
                    paths::open(&d.display().to_string());
                }
            }
            "zip" => {
                if let Some(l) = layer
                    && services::log_zip(&l).is_none()
                {
                    self.say(self.t("m_no_zip"), Kind::Warning);
                }
            }
            "cache" => {
                if let Some(l) = layer {
                    if paths::game_running() {
                        self.say(self.t("m_close_game"), Kind::Warning);
                    } else {
                        let dir = paths::cache_dir(&l.home, self.s.get("cache_dir"));
                        let ask = fmt(self.t("m_clear"), &[&paths::folder_mb(&dir).to_string()]);
                        self.ask(ask, Kind::Question, Then::ClearCache(dir));
                    }
                }
            }
            "update" => self.on_update(),
            _ => {}
        }
    }
}

use egui::Widget as _;

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // The chosen theme, put on egui's widgets when it changes (the start does it in lib.rs).
        let want = self.s.get("theme").to_owned();
        if want != self.theme_applied {
            style(&ctx, &want);
            self.theme_applied = want;
        }
        self.first_frames(&ctx);
        self.poll(&ctx);
        self.poll_preload(&ctx);
        self.tray_poll(&ctx);
        // What setup lacks, from the cached check (refreshed only when the folder or a
        // dependency changes, or after a throttle): the sidebar's logo, PLAY buttons and Enter
        // go by it. Cache stats are polled non-blocking from the worker thread.
        self.poll_setup();
        self.poll_cache_stats();
        let enter = self.keys(&ctx);
        egui::Panel::top("header").exact_size(48.0).resizable(false).frame(egui::Frame::new().fill(c::side())).show(ui, |ui| self.header(ui));
        egui::Panel::bottom("footer").exact_size(56.0).resizable(false).frame(egui::Frame::new().fill(c::base())).show(ui, |ui| self.footer(ui, &ctx));
        egui::CentralPanel::default().frame(egui::Frame::new().fill(c::page())).show(ui, |ui| {
            // The tabs stay over the page, which scrolls under them.
            egui::Frame::new().inner_margin(egui::Margin { left: 24, right: 24, top: 12, bottom: 6 }).show(ui, |ui| {
                let labels = TABS.map(|(_, label, _)| self.t(label));
                if let Some(n) = tab_row(ui, &labels, self.page) {
                    self.page = n;
                }
            });
            // Each page keeps its own place: one scrolled down leaves the others where they were. Its cards
            // are as wide with the scroll bar as without: the bar has its room beside them on every page.
            let gutter = ui.spacing().scroll.allocated_width();
            let width = (ui.available_width() - 48.0).max(360.0);
            egui::ScrollArea::vertical().id_salt(("page", self.page, self.adv_launcher)).auto_shrink([false, false]).show(ui, |ui| {
                egui::Frame::new().inner_margin(egui::Margin { left: 24, right: (24.0 - gutter).max(0.0) as i8, top: 4, bottom: 16 }).show(ui, |ui| {
                    ui.set_width(width);
                    match self.page {
                        HOME => self.page_game(ui, &ctx),
                        n if n < TABS.len() => self.page_tab(ui, n),
                        MODS => self.page_mods(ui),
                        LOGS => self.page_logs(ui),
                        _ => self.page_pcsetup(ui),
                    }
                });
            });
        });
        self.s.set("last_tab", page_id(self.page));
        // The mods folders read again when the Mods page is next shown.
        if self.page != MODS {
            self.mods_view = None;
        }
        // Ctrl+Alt+P toggles play (Dora's hotkey): ends the game when one is running.
        if ctx.input(|i| i.modifiers.ctrl && i.modifiers.alt && !i.modifiers.shift && i.key_pressed(egui::Key::P))
            && self.task.is_none()
            && self.dialogs.is_empty()
            && self.folder_rx.is_none()
            && !ctx.text_edit_focused()
        {
            if !self.running.1.is_empty() {
                self.ask(self.t("m_end_game"), Kind::Question, Then::EndOnly(self.running.1.clone()));
            } else if self.play_ready() {
                self.play(&ctx, 0);
            }
        }
        // Enter is PLAY's key: it does nothing while PLAY is off (setup lacks something).
        if enter && self.play_ready() {
            self.play(&ctx, 0);
        }
        if let Some(then) = self.show_dialog(&ctx) {
            self.run(then, &ctx);
            ctx.request_repaint();
        }
        self.reconcile_profile();
        match self.save_debounce.tick(std::time::Instant::now(), &self.s, &self.saved) {
            SaveTick::Idle => {}
            SaveTick::Wait(wait) => ctx.request_repaint_after(wait),
            SaveTick::Save => {
                self.save_settings();
                if self.s != self.saved {
                    ctx.request_repaint_after(SAVE_DEBOUNCE);
                }
            }
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.flush_save();
    }
}

/// The window's icon: the embedded Mothercore logo (32 x 32).
pub fn window_icon() -> egui::IconData {
    crate::theme_fx::window_icon()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A release folder as the launcher finds it: `bin\mothercore.exe` (Windows' own `whoami.exe`
    /// in its place), the Agility SDK and the game as asked, and a `launcher.ini` that asks nothing
    /// of the network or of the player. Returns the folder.
    fn folder(name: &str, agility: bool, game: bool) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mothercore-ui-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        // A real program that does nothing the launcher asks of it (`adapter`, `options`): a file
        // that is no program would bring up Windows' "Unsupported 16-Bit Application" box.
        let system = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into())).join("System32");
        std::fs::copy(system.join("whoami.exe"), bin.join("mothercore.exe")).unwrap();
        if agility {
            std::fs::create_dir_all(bin.join("D3D12")).unwrap();
            std::fs::write(bin.join("D3D12").join("D3D12Core.dll"), b"x").unwrap();
        }
        let game_dir = dir.join("game");
        std::fs::create_dir_all(&game_dir).unwrap();
        let mut ini = Settings::default();
        for (key, value) in [("update_check", "off"), ("saves_import", "declined"), ("nv_heap", "declined"), ("reco_version", system::RECO_VERSION), ("ui_language", "en")] {
            ini.set(key, value);
        }
        if game {
            std::fs::File::create(game_dir.join(paths::GAME_EXE_FALLBACK)).unwrap().set_len(2 << 20).unwrap();
            ini.set("game_dir", game_dir.display().to_string());
        }
        ini.save(&dir.join("launcher.ini")).unwrap();
        dir
    }

    fn app_in(dir: &std::path::Path) -> (App, egui::Context) {
        let ctx = egui::Context::default();
        fonts(&ctx, false);
        style(&ctx, "mothercore");
        (App::new(Root::at(dir), Some("en".to_owned()), None), ctx)
    }

    /// `n` frames of a 1080 x 760 window (the launcher's first size on a screen with less room).
    fn frames(app: &mut App, ctx: &egui::Context, n: usize) {
        let mut frame = eframe::Frame::_new_kittest();
        for _ in 0..n {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1080.0, 760.0))), ..Default::default() };
            let mut output = ctx.run_ui(input, |ui| eframe::App::ui(app, ui, &mut frame));
            // Nothing paints these frames: the textures they made are let go on purpose.
            output.textures_delta.clear();
        }
    }

    /// The overlay's and the menu's styles picked in F10 while the game ran come back to the
    /// Display & Overlay chips: each is a value the launcher offers for its key ([`App::choices`]),
    /// which [`App::take_f10_changes`] takes instead of passing over it as one it does not know;
    /// `steam`, Medium's value in the F10 of 0.3.6-beta, comes back as Medium. Saved, the game's
    /// files hold them as the launcher's own, and nothing is left to take.
    #[test]
    fn f10_overlay_and_menu_styles_come_back_to_the_launcher() {
        let dir = folder("f10-styles", false, true);
        std::fs::write(dir.join("game").join("MicrosoftGame.config"), "<TitleId>ABCDEF01</TitleId>").unwrap();
        let (mut app, _ctx) = app_in(&dir);
        assert!(app.save_settings());
        let ini = dir.join("data").join("ABCDEF01").join("settings.ini");
        let file = |key: &str| crate::options::value_in(&crate::options::read_text(&ini), key);
        assert_eq!((file("overlay_style").as_deref(), file("menu_style").as_deref()), (Some("classic"), Some("new")));
        assert!(!app.take_f10_changes());
        for (f10_style, f10_menu, style, menu) in [
            ("wide", "modern", "wide", "modern"),
            ("mini", "new", "mini", "new"),
            ("classic", "modern", "classic", "modern"),
            ("steam", "new", "wide", "new"),
        ] {
            play::set_ini_values(&ini, &vec![("overlay_style", f10_style.to_owned()), ("menu_style", f10_menu.to_owned())]).unwrap();
            assert!(app.take_f10_changes(), "F10's {f10_style} / {f10_menu} was not taken");
            assert_eq!((app.s.get("overlay_style"), app.s.get("menu_style")), (style, menu));
            assert!(app.save_settings());
            assert_eq!((file("overlay_style").as_deref(), file("menu_style").as_deref()), (Some(style), Some(menu)));
            assert!(!app.take_f10_changes(), "taken again after {f10_style} / {f10_menu}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn what_setup_lacks_is_named_and_turns_play_off() {
        let dir = folder("lacks", true, false);
        let (mut app, ctx) = app_in(&dir);
        frames(&mut app, &ctx, 4);
        let lacks = Missing::Game(GameExe::Missing);
        assert_eq!(app.setup, Some(lacks));
        assert_eq!(app.missing_text(lacks), "Game folder: not chosen");
        assert!(!app.play_ready());
        assert!(app.play_tip().ends_with("Game folder: not chosen"), "{}", app.play_tip());
        // Its pill leads to the game folder's field: the Game page takes the way once it is drawn.
        app.page = 3;
        app.fix_setup();
        assert_eq!((app.page, app.goto), (0, Some(Goto::GameFolder)));
        frames(&mut app, &ctx, 2);
        assert_eq!(app.goto, None);
        let _ = std::fs::remove_dir_all(&dir);

        // The Agility SDK missing, the game there: named, PLAY off, and the way is the Status list.
        let dir = folder("agility", false, true);
        let (mut app, ctx) = app_in(&dir);
        frames(&mut app, &ctx, 4);
        assert_eq!(app.setup, Some(Missing::Agility));
        assert_eq!(app.missing_text(Missing::Agility), "Direct3D 12 Agility SDK: missing (required)");
        assert!(!app.play_ready());
        app.fix_setup();
        assert_eq!(app.goto, Some(Goto::Status));
        frames(&mut app, &ctx, 2);
        assert_eq!(app.goto, None);
        let _ = std::fs::remove_dir_all(&dir);

        // Nothing lacking: PLAY is on, and it says what it does.
        let dir = folder("ready", true, true);
        let (mut app, ctx) = app_in(&dir);
        frames(&mut app, &ctx, 4);
        assert_eq!(app.setup, None);
        assert!(app.play_ready());
        assert_eq!(app.play_tip(), "Start the game (Enter)");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn every_page_draws_whether_setup_lacks_something_or_not() {
        for (name, agility, game) in [("pages-lacking", false, false), ("pages-done", true, true)] {
            let dir = folder(name, agility, game);
            let (mut app, ctx) = app_in(&dir);
            for page in 0..PAGES {
                app.page = page;
                frames(&mut app, &ctx, 3);
            }
            // Every tab, for each family of upscaler and either kind of rate.
            for (upscaler, rate) in [("default", "default"), ("dittosr quality", "45"), ("fsr quality", "60"), ("dlss native", "120"), ("game taa", "default")] {
                app.s.set("upscaler", upscaler);
                app.s.set("frame_rate", rate);
                app.rate_custom = false;
                for (tab, launcher) in (1..TABS.len()).map(|t| (t, false)).chain([(ADVANCED, true)]) {
                    (app.page, app.adv_launcher) = (tab, launcher);
                    frames(&mut app, &ctx, 3);
                }
                // Shown, a choice stays what it was.
                assert_eq!((app.s.get("upscaler"), app.s.get("frame_rate")), (upscaler, rate));
            }
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// The page drawn once in a window `width` wide, once settled: its cards.
    fn cards(app: &mut App, ctx: &egui::Context, width: f32) -> Vec<Drawn> {
        let mut frame = eframe::Frame::_new_kittest();
        for _ in 0..3 {
            DRAWN.with_borrow_mut(Vec::clear);
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(width, 760.0))), ..Default::default() };
            let mut output = ctx.run_ui(input, |ui| eframe::App::ui(app, ui, &mut frame));
            output.textures_delta.clear();
        }
        DRAWN.with_borrow_mut(std::mem::take)
    }

    /// In every language, at the window's first width and at its least: no setting on two pages, all cards
    /// with the same left and right edges, and no control over its texts or out of its card.
    #[test]
    fn every_setting_has_one_place_and_a_clean_row() {
        let dir = folder("one-place", true, true);
        std::fs::create_dir_all(dir.join("bin").join("dittosr")).unwrap();
        let (mut app, ctx) = app_in(&dir);
        app.has_nvidia = true;
        app.s.set("upscaler", "dittosr quality");
        app.s.set("frame_generation", "dlss 2x");
        std::fs::write(dir.join("game").join("MicrosoftGame.config"), "<TitleId>ABCDEF01</TitleId>").unwrap();
        // F10's: one the launcher has a card for, one for a launcher's heading, one with its own.
        let option = |key: &str, name: &str| format!("option\tsettings\t-\t{key}\tnow\t0\t{name}\thelp\nvalue\t0\toff\nvalue\t1\ton\n");
        let catalogue = format!(
            "catalog\t1\ntab\t{}\tInput\nsection\tlook.section.mouse\tMouse\n{}{}section\tlook.section.vehicle\tVehicle\n{}",
            options::GROUPS[3],
            option("invert_y", "F10 invert"),
            option("wheel_invert", "F10 wheel"),
            option("vehicle_auto_center", "F10 vehicle"),
        );
        let catalogue = Arc::new(options::parse(&catalogue).unwrap());
        let mut wrong = Vec::new();
        for lang in Lang::ALL {
            app.lang = lang;
            app.opts.cat = Some((lang, Some(catalogue.clone())));
            for width in [1100.0, 840.0] {
                let mut seen: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
                let mut edges: Option<(f32, f32)> = None;
                for (page, launcher) in (0..PAGES).map(|p| (p, false)).chain([(ADVANCED, true)]) {
                    (app.page, app.adv_launcher) = (page, launcher);
                    app.s.set("frame_rate", "75");
                    for d in cards(&mut app, &ctx, width) {
                        let at = format!("{} at {width}, {}: {}", lang.code(), page_id(page), d.title);
                        if let Some(other) = seen.insert(d.title.clone(), page) {
                            wrong.push(format!("{at}: on {} too", page_id(other)));
                        }
                        let (left, right) = *edges.get_or_insert((d.card.left(), d.card.right()));
                        if (d.card.left() - left).abs() > 1.0 || (d.card.right() - right).abs() > 1.0 {
                            wrong.push(format!("{at}: from {} to {}, not {left} to {right}", d.card.left(), d.card.right()));
                        }
                        let cross = d.text.intersect(d.control);
                        if cross.width() > 1.0 && cross.height() > 1.0 {
                            wrong.push(format!("{at}: the control {} is over the texts {}", d.control, d.text));
                        }
                        if !d.card.expand(1.0).contains_rect(d.control) {
                            wrong.push(format!("{at}: the control {} is out of the card {}", d.control, d.card));
                        }
                    }
                }
                assert!(seen.len() > 50, "{} cards", seen.len());
                let on = |name: &str| seen.get(name).copied();
                assert_eq!((on("F10 invert"), on("F10 wheel"), on("F10 vehicle")), (None, Some(4), Some(4)));
            }
        }
        assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The seven tabs are one row in every language, in the window at its least width too.
    #[test]
    fn the_tabs_fit_one_row_in_every_language() {
        let ctx = egui::Context::default();
        fonts(&ctx, true);
        style(&ctx, "mothercore");
        for lang in Lang::ALL {
            // The least window (840) and the first (1100) without the sidebar and the margins.
            for room in [840.0 - 232.0 - 48.0, 1100.0 - 232.0 - 48.0] {
                let mut row = Rect::NOTHING;
                for _ in 0..2 {
                    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                        ui.set_max_width(room);
                        row = ui.scope(|ui| tab_row(ui, &TABS.map(|(_, label, _)| text(lang, label)), 0)).response.rect;
                    });
                    output.textures_delta.clear();
                }
                assert!(row.width() <= room && row.height() < 40.0, "{}: {row} in {room}", lang.code());
            }
        }
    }

    /// Every value F10 can set of a choice both menus have is one the launcher offers, so that it shows
    /// it ([`App::take_f10_changes`] passes over any other).
    #[test]
    fn what_f10_offers_the_launcher_offers_too() {
        let dir = folder("f10-values", true, true);
        std::fs::create_dir_all(dir.join("bin").join("dittosr")).unwrap();
        let (mut app, _ctx) = app_in(&dir);
        app.has_nvidia = true;
        app.hw = Some(Hardware { gpu: "NVIDIA GeForce RTX 5070".into(), vram_gb: 12.0, screen_w: 2560, screen_h: 1440, hz: 240, ram_gb: 32.0, pagefile_total_gb: 48.0, pagefile_avail_gb: 40.0, driver: None, rebar: None, bar: None, bar_none: false });
        let offers = |key: &str, value: &str| assert!(app.choices(key).0.iter().any(|v| v == value), "{key} = {value}");
        for value in ["auto", "on", "off"] {
            offers("ds_triggers", value);
        }
        for value in ["default", "30", "40", "60", "120", "240"] {
            offers("frame_rate", value);
        }
        for value in ["windowed", "borderless"] {
            offers("window_mode", value);
        }
        offers("upscaler", "default");
        offers("upscaler", "game taa");
        for mode in play::TAA_MODES {
            offers("upscaler", &format!("game taa {mode}"));
        }
        for by in ["default", "dlss", "fsr", "dittosr"] {
            for mode in play::MODES {
                offers("upscaler", &format!("{by} {mode}"));
            }
        }
        for value in play::FRAME_GENERATIONS {
            offers("frame_generation", value);
        }
        offers("stream_budget", "default");
        for value in play::STREAM_BUDGETS {
            offers("stream_budget", value);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_first_start_on_rtx_with_dlss_keeps_upscaler_default_and_a_choice_made() {
        let dir = folder("nvidia", true, true);
        std::fs::create_dir_all(dir.join("bin").join("dlss")).unwrap();
        std::fs::write(dir.join("bin").join("dlss").join("nvngx_dlss.dll"), b"x").unwrap();
        let (mut app, ctx) = app_in(&dir);
        app.has_nvidia = true;
        app.hw = Some(Hardware { gpu: "NVIDIA GeForce RTX 5070".into(), vram_gb: 12.0, screen_w: 2560, screen_h: 1440, hz: 240, ram_gb: 32.0, pagefile_total_gb: 48.0, pagefile_avail_gb: 40.0, driver: None, rebar: None, bar: None, bar_none: false });
        assert!(play::has_dlss(app.root.layer.as_ref()));
        // The shipped default stays `default` on an RTX card with its DLSS DLL present, through
        // startup frames as well.
        assert_eq!(app.s.get("upscaler"), "default");
        frames(&mut app, &ctx, 4);
        assert_eq!(app.s.get("upscaler"), "default");
        // An explicit user choice, DLSS or another family, is kept as chosen.
        app.s.set("upscaler", "dlss quality");
        frames(&mut app, &ctx, 4);
        assert_eq!(app.s.get("upscaler"), "dlss quality");
        app.s.set("upscaler", "fsr balanced");
        frames(&mut app, &ctx, 4);
        assert_eq!(app.s.get("upscaler"), "fsr balanced");
        // Explicit DLSS modes are labelled in the picker as a user override; default is not.
        let (values, labels) = app.choices("upscaler");
        let label = |v: &str| labels[values.iter().position(|x| x == v).unwrap()].as_str();
        assert_eq!(label("default"), "Default");
        assert!(label("default quality").contains("Default") && !label("default quality").contains("user override"));
        assert!(label("dlss quality").contains("user override"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_legacy_gate_violation_flag_loads_and_has_no_effect() {
        let dir = folder("legacy-gate", true, true);
        let ini = dir.join("launcher.ini");
        let mut text = std::fs::read_to_string(&ini).unwrap();
        text.push_str("console = performance\r\nallow_gate_violations = on\r\nresolution = 2560x1440\r\nupscaler = dlss quality\r\nframe_rate = 120\r\n");
        std::fs::write(&ini, text).unwrap();
        let (mut app, ctx) = app_in(&dir);
        // The old file still loads, with its other explicit choices kept. Its custom choices
        // no longer match the Performance preset, so the profile is its base console.
        assert_eq!(app.s.get("console"), "series-x");
        assert_eq!(app.s.get("resolution"), "2560x1440");
        assert_eq!(app.s.get("upscaler"), "dlss quality");
        assert_eq!(app.s.get("frame_rate"), "120");
        // The checkbox is never shown, and selecting Performance applies only its regular preset.
        app.page = ADVANCED;
        app.adv_launcher = false;
        let drawn = cards(&mut app, &ctx, 1100.0);
        assert!(!drawn.iter().any(|d| d.title == "Allow Gate Violations"));
        app.set_profile("performance");
        assert_eq!(app.s.get("resolution"), "1920x1080");
        assert_eq!(app.s.get("upscaler"), "fsr performance");
        assert!(!app.s.on("priority"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn customizing_a_preset_profile_keeps_launcher_env_and_settings_ini_in_step() {
        let dir = folder("profile-sync", true, true);
        std::fs::create_dir_all(dir.join("bin").join("dlss")).unwrap();
        std::fs::write(dir.join("bin").join("dlss").join("nvngx_dlss.dll"), b"x").unwrap();
        std::fs::write(dir.join("game").join("MicrosoftGame.config"), "<TitleId>ABCDEF01</TitleId>").unwrap();
        let (mut app, _ctx) = app_in(&dir);
        app.set_profile("performance");
        assert_eq!((app.s.get("console"), app.s.get("resolution")), ("performance", "1920x1080"));
        // The player then picks DLSS Ultra Quality instead of the preset's FSR Performance.
        app.s.set("upscaler", "dlss ultra quality");
        assert!(app.save_settings());
        assert_eq!(app.s.get("console"), "series-x");
        let launcher = std::fs::read_to_string(dir.join("launcher.ini")).unwrap();
        assert!(launcher.lines().any(|l| l.trim() == "console = series-x"), "{launcher}");
        let settings = std::fs::read_to_string(dir.join("data").join("ABCDEF01").join("settings.ini")).unwrap();
        let value = |key: &str| crate::options::value_in(&settings, key);
        assert_eq!(value("profile").as_deref(), Some("series-x"));
        assert_eq!(value("upscaler").as_deref(), Some("dlss"));
        assert_eq!(value("upscaler_mode").as_deref(), Some("ultra quality"));
        let env = crate::play::environment(&app.s, app.root.layer.as_ref().unwrap(), true, "20260101-000000");
        assert!(env.iter().any(|(k, v)| k == "MOTHERCORE_PROFILE" && v == "series-x"), "{env:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// One frame of the 1080 x 760 window with `events` (keys, typed text) as its input.
    fn frame_with(app: &mut App, ctx: &egui::Context, events: Vec<egui::Event>) {
        let mut frame = eframe::Frame::_new_kittest();
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1080.0, 760.0))), events, ..Default::default() };
        let mut output = ctx.run_ui(input, |ui| eframe::App::ui(app, ui, &mut frame));
        output.textures_delta.clear();
    }

    fn enter() -> Vec<egui::Event> {
        [true, false]
            .into_iter()
            .map(|pressed| egui::Event::Key { key: egui::Key::Enter, physical_key: Some(egui::Key::Enter), pressed, repeat: false, modifiers: egui::Modifiers::NONE })
            .collect()
    }

    #[test]
    fn default_options_take_the_ultra_levels_out_of_the_games_file_too() {
        let dir = folder("reset-ultra", true, true);
        std::fs::write(dir.join("game").join("MicrosoftGame.config"), "<Game><TitleId>ABCDEF01</TitleId></Game>").unwrap();
        let data = dir.join("data").join("ABCDEF01");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("settings.ini"), "vsync = 0\r\n[untested]\r\nwater_quality = ultra\r\nmirror_quality = low\r\n").unwrap();
        let (mut app, ctx) = app_in(&dir);
        app.s.set("quality_ultra", "on");
        app.run(Then::Reset, &ctx);
        assert!(!app.s.on("quality_ultra"));
        // Off with the other options, its levels back to the title's own; what is not at ultra stays.
        let ini = std::fs::read_to_string(data.join("settings.ini")).unwrap();
        assert_eq!(options::value_in(&ini, "water_quality").as_deref(), Some("default"), "{ini}");
        assert_eq!((options::value_in(&ini, "mirror_quality").as_deref(), options::value_in(&ini, "vsync").as_deref()), (Some("low"), Some("0")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_game_language_can_be_any_language_of_the_launcher_and_of_the_game() {
        // The game's own list: en, de, fr, pl, tr, zh-CN, zh-TW, es, ru, it (`mothercore-game`'s language option).
        let dir = folder("languages", true, true);
        let (app, _ctx) = app_in(&dir);
        let (values, labels) = app.choices("language");
        assert_eq!((values.len(), labels.len()), (Lang::ALL.len() + 1, Lang::ALL.len() + 1));
        assert_eq!(values[0], "auto");
        for lang in Lang::ALL {
            assert!(values.iter().any(|v| v == lang.code()), "{} is not offered", lang.code());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn enter_in_a_text_field_ends_the_typing_and_does_not_start_the_game() {
        let dir = folder("enter", true, true);
        let (mut app, ctx) = app_in(&dir);
        frames(&mut app, &ctx, 4);
        assert!(app.play_ready() && !ctx.text_edit_focused());
        // Enter with no field in use is PLAY's key.
        let pressed = |app: &mut App, ctx: &egui::Context| {
            let mut yes = false;
            let input = egui::RawInput { events: enter(), ..Default::default() };
            let mut output = ctx.run_ui(input, |ui| yes = app.keys(ui.ctx()));
            output.textures_delta.clear();
            yes
        };
        assert!(pressed(&mut app, &ctx));
        // The game folder's field in use: Enter is the field's (the focus comes with the frame after
        // the one that asked for it, as the header's pill asks for it).
        app.goto = Some(Goto::GameFolder);
        frames(&mut app, &ctx, 3);
        assert!(ctx.text_edit_focused());
        assert!(!pressed(&mut app, &ctx));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_backslash_typed_at_the_end_of_the_game_folder_stays_and_one_picked_does_not() {
        let dir = folder("typing", true, true);
        let (mut app, ctx) = app_in(&dir);
        app.s.set("game_dir", "D:");
        frames(&mut app, &ctx, 3);
        app.goto = Some(Goto::GameFolder);
        frames(&mut app, &ctx, 3);
        assert!(ctx.text_edit_focused());
        // `D:` and a typed `\`: `D:\`, not `D:` with the next letter joined to it.
        frame_with(&mut app, &ctx, vec![egui::Event::Text("\\".to_owned())]);
        assert_eq!(app.s.get("game_dir"), "D:\\");
        frame_with(&mut app, &ctx, vec![egui::Event::Text("G".to_owned())]);
        assert_eq!(app.s.get("game_dir"), "D:\\G");
        // The field left: a trailing backslash (a folder pasted) comes off.
        frame_with(&mut app, &ctx, vec![egui::Event::Text("\\".to_owned())]);
        assert_eq!(app.s.get("game_dir"), "D:\\G\\");
        let id = ctx.memory(|m| m.focused()).expect("the field has the focus");
        ctx.memory_mut(|m| m.surrender_focus(id));
        frames(&mut app, &ctx, 2);
        assert_eq!(app.s.get("game_dir"), "D:\\G");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn log_tail_reads_short_files_and_keeps_the_last_lines() {
        let dir = std::env::temp_dir().join(format!("mothercore-tail-short-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("play.log");
        std::fs::write(&path, "one\ntwo\nthree\n").unwrap();
        assert_eq!(read_log_tail(&path, 1024, 200), vec!["one", "two", "three"]);
        assert_eq!(read_log_tail(&path, 1024, 2), vec!["two", "three"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn log_tail_drops_the_partial_first_line_when_cut_mid_line() {
        let dir = std::env::temp_dir().join(format!("mothercore-tail-mid-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("play.log");
        let content = "first line\nsecond line\nthird line\n";
        std::fs::write(&path, content).unwrap();
        let window = 20;
        assert!(content.len() as u64 > window);
        assert_eq!(read_log_tail(&path, window, 200), vec!["third line"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn log_tail_drops_a_cut_multi_byte_char_with_the_partial_line() {
        let dir = std::env::temp_dir().join(format!("mothercore-tail-utf8-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("play.log");
        let content = "ααα\nβββ\n";
        std::fs::write(&path, content).unwrap();
        let window = 9;
        assert!(content.len() as u64 > window);
        assert_eq!(read_log_tail(&path, window, 200), vec!["βββ"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn log_tail_of_a_missing_file_is_empty() {
        let dir = std::env::temp_dir().join(format!("mothercore-tail-missing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(read_log_tail(&dir.join("play.log"), 1024, 200).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn settings_save_debounce_waits_for_half_a_second_of_quiet() {
        use std::time::{Duration, Instant};
        let mut debounce = SaveDebounce::default();
        let saved = Settings::default();
        let mut current = saved.clone();
        let t0 = Instant::now();
        assert_eq!(debounce.tick(t0, &current, &saved), SaveTick::Idle);
        current.set("vsync", "on");
        assert_eq!(debounce.tick(t0, &current, &saved), SaveTick::Wait(Duration::from_millis(500)));
        assert_eq!(debounce.tick(t0 + Duration::from_millis(300), &current, &saved), SaveTick::Wait(Duration::from_millis(200)));
        // Another change restarts the wait.
        current.set("resolution", "1920x1080");
        assert_eq!(debounce.tick(t0 + Duration::from_millis(300), &current, &saved), SaveTick::Wait(Duration::from_millis(500)));
        assert_eq!(debounce.tick(t0 + Duration::from_millis(799), &current, &saved), SaveTick::Wait(Duration::from_millis(1)));
        assert_eq!(debounce.tick(t0 + Duration::from_millis(800), &current, &saved), SaveTick::Save);
        assert_eq!(debounce.tick(t0 + Duration::from_millis(800), &current, &current), SaveTick::Idle);
    }
}
