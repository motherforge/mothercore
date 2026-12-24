//! The settings menu's centered card look: a 6-section navigation, scrolling
//! rows on the left, and help for the selected row on the right. The rows,
//! their values and what changing them does belong to `super::menu`; this
//! file defines their layout and painting.
//!
//! Two renderers paint the same scene into a native-output-pixel card blended
//! over the game by alpha: `new` (shown as Classic) uses GDI and draws a
//! rounded dark card, `modern` (shown as MC Style) uses a pure-Rust rasterizer
//! and draws square stone panels with bevelled edges. If painting is
//! unavailable the caller falls back to the legacy text panel in
//! `super::menu`.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::Arc;

use mothercore_game::settings::{Page, When};

use crate::modules::gameinput::mouse;

use super::State;
use super::menu::{self, BACK, CONFIRM, DOWN, LEFT, NEXT_PAGE, PREV_PAGE, RESET, RESET_ALL, RIGHT, UP};

/// Where the cursor is in the new look.
#[derive(Default)]
pub(super) struct Place {
    tab: usize,
    /// Per tab: the row picked (an index into the tab's rows).
    row: Vec<usize>,
    /// Per tab, the list's vertical offset in the 1920 × 1080 reference layout.
    scroll: Vec<f32>,
    /// Asking whether to reset the tab's options to their defaults.
    ask_reset: bool,
    /// Choosing a value of the row from its list (Enter opened it): the
    /// value the cursor is on.
    pub(super) choosing: Option<usize>,
    /// The last input came from a pad: its buttons are shown at the foot.
    pub(super) pad: bool,
}

/// A row of a tab: an option (an index into the state's) or the menu's style.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Item {
    Opt(usize),
    Style,
    See,
    /// The size of the new look's text.
    Text,
    /// NVIDIA's shader heap.
    Heap,
    /// One of `super::extra::STARTS`.
    Start(usize),
    /// Writes every F10 setting to a shareable `.ini` (`super::share`).
    Export,
    /// Reads such a file, chosen in a dialog, and applies it.
    Import,
    /// Starts the game again (two presses).
    Restart,
    /// Suspends the game and ends it (two presses).
    Exit,
    /// Keyboard driving (takes effect after a restart).
    KeyboardDriving,
}

struct Section {
    title: &'static str,
    items: Vec<Item>,
}

struct Tab {
    name: &'static str,
    sections: Vec<Section>,
}

/// The options' places in the 6-section navigation of the centered card (`new` and `modern` share this
/// exact model): tab, then its sections and their keys. The launcher's Settings page has the same six
/// groups, by the same ids. A key that is not an option is passed over; `+key` is a start option, `*style`
/// is the menu's style and the other `*` its own actions.
pub(super) const NAV_LAYOUT: &[(&str, &[(&str, &[&str])])] = &[
    (
        "look.nav.display",
        &[
            ("look.section.output", &["+display_mode", "resolution", "+stretch"]),
            ("look.section.hdr", &["hdr", "hdr_paper_white", "hdr_peak_nits"]),
            ("look.section.upscaler", &["upscaler", "upscaler_mode", "scaling_mode", "upscaler_sharpening", "dlss_rr", "taa"]),
        ],
    ),
    (
        "look.nav.performance",
        &[
            ("look.section.frames", &["frame_rate", "vsync", "sync_interval"]),
            ("look.section.generation", &["frame_generation", "frame_generator"]),
            ("look.section.latency", &["reflex", "reflex_warp", "antilag2"]),
            ("look.section.detail", &["texture_detail", "+graphics_preset"]),
            ("look.section.memory", &["+stream_budget", "+card_budget", "*heap"]),
        ],
    ),
    (
        "look.nav.picture",
        &[
            ("look.section.image", &["gamma", "exposure"]),
            ("look.section.fov", &["fov_third_on_foot", "fov_third_vehicle", "fov_first_on_foot", "fov_first_vehicle"]),
            ("look.section.camera", &["first_person"]),
            ("look.section.blur", &["motion_blur", "motion_blur_limit", "motion_blur_scale"]),
            ("look.section.effects", &["vignette", "film_grain", "lens_flares"]),
        ],
    ),
    (
        "look.nav.controls",
        &[
            ("look.section.mouse", &["+sensitivity", "+invert_y", "+wheel_invert"]),
            ("look.section.pad", &["+controls", "+ds_triggers", "+ds_trigger_strength", "+ds_lightbar", "+ds_haptics", "+haptics_gain"]),
            ("look.section.vehicle", &["+vehicle_auto_center", "*keyboard_driving"]),
        ],
    ),
    (
        "look.nav.overlay",
        &[
            (
                "look.section.panels",
                &["+perf_overlay", "+overlay_style", "+panel_corner", "+panel_scale", "+panel_opacity", "+panel_color"],
            ),
            ("look.section.panel_small", &["+panel_small_detail"]),
            ("look.section.hud", &["hud_placement", "hud_scale", "+prompts"]),
            ("look.section.indicators", &["+advisor"]),
            ("look.section.language", &["language"]),
            ("look.section.menu", &["*style", "*see", "*text"]),
        ],
    ),
    (
        "look.nav.advanced",
        &[
            ("look.section.profile", &["+profile"]),
            ("look.section.rendering", &["title_denoisers", "nvapi_cvv"]),
            ("look.section.compat", &["+mfg_unlocker", "+fg_backend"]),
            ("look.section.weather", &["weather_fix"]),
            ("look.section.menu", &["*export", "*import", "*restart", "*exit"]),
        ],
    ),
];

/// The untested options' tabs, by their keys.
pub(super) const UNTESTED_TABS: [&str; 4] = ["look.tab.quality", "look.tab.shadows", "look.tab.textures", "look.tab.water"];

pub(super) fn untested_tab(key: &str) -> usize {
    if key.contains("shadow") || key.starts_with("rt_") {
        1
    } else if key.starts_with("water") || key.starts_with("volumetrics") {
        3
    } else if key.starts_with("tex_")
        || key.contains("lod")
        || key.contains("texture")
        || key.contains("mip")
        || key.contains("cull")
        || key.contains("decoration")
        || key == "object_detail_distance"
    {
        2
    } else {
        0
    }
}

/// The tabs with the options there are, every option in one of them.
fn tabs(s: &State) -> Vec<Tab> {
    let find = |key: &str| s.opts.iter().position(|o| o.def.key == key);
    let mut placed = vec![false; s.opts.len()];
    let mut tabs: Vec<Tab> = NAV_LAYOUT
        .iter()
        .map(|(name, sections)| Tab {
            name,
            sections: sections
                .iter()
                .map(|(title, keys)| Section {
                    title,
                    items: keys
                        .iter()
                        .filter_map(|&k| {
                            if k == "*style" {
                                return Some(Item::Style);
                            }
                            if k == "*see" {
                                return Some(Item::See);
                            }
                            if k == "*text" {
                                return Some(Item::Text);
                            }
                            if k == "*heap" {
                                return Some(Item::Heap);
                            }
                            if k == "*restart" {
                                return Some(Item::Restart);
                            }
                            if k == "*exit" {
                                return Some(Item::Exit);
                            }
                            if k == "*export" {
                                return Some(Item::Export);
                            }
                            if k == "*import" {
                                return Some(Item::Import);
                            }
                            if k == "*keyboard_driving" {
                                return Some(Item::KeyboardDriving);
                            }
                            if let Some(key) = k.strip_prefix('+') {
                                return super::extra::start(key).map(Item::Start);
                            }
                            if k == "*console" {
                                return super::extra::start("profile").map(Item::Start);
                            }
                            let o = find(k).filter(|&o| s.opts[o].def.page == Page::Picture)?;
                            placed[o] = true;
                            Some(Item::Opt(o))
                        })
                        .collect(),
                })
                .collect(),
        })
        .collect();
    // Tested options this layout does not name: under "Other" in the first tab.
    let other: Vec<Item> = (0..s.opts.len())
        .filter(|&o| !placed[o] && s.opts[o].def.page == Page::Picture)
        .map(Item::Opt)
        .collect();
    tabs[0].sections.push(Section { title: "look.section.other", items: other });
    let mut untested: Vec<Vec<Item>> = vec![Vec::new(); UNTESTED_TABS.len()];
    for (o, opt) in s.opts.iter().enumerate() {
        if opt.def.page == Page::Untested && !mothercore_game::settings::UNUSED.contains(&opt.def.key) {
            untested[untested_tab(opt.def.key)].push(Item::Opt(o));
        }
    }
    // Untested title options live under Advanced, the last tab, as their own named sections (6 nav
    // sections total instead of a slanted 10-tab strip).
    let advanced = tabs.len() - 1;
    for (name, items) in UNTESTED_TABS.iter().zip(untested) {
        if !items.is_empty() {
            tabs[advanced].sections.push(Section { title: name, items });
        }
    }
    for t in &mut tabs {
        t.sections.retain(|s| !s.items.is_empty());
    }
    tabs.retain(|t| !t.sections.is_empty());
    tabs
}

fn rows(tab: &Tab) -> Vec<Item> {
    tab.sections.iter().flat_map(|s| s.items.iter().copied()).collect()
}

/// The active card tab's logical name, for synchronizing the legacy fallback.
pub(super) fn current_tab_name(s: &State) -> &'static str {
    let tabs = tabs(s);
    let tab = s.menu.look.tab.min(tabs.len().saturating_sub(1));
    tabs.get(tab).map_or("", |t| t.name)
}

/// The card row under the cursor, for synchronizing the legacy fallback.
pub(super) fn selected_item(s: &State) -> Option<Item> {
    let tabs = tabs(s);
    if tabs.is_empty() {
        return None;
    }
    let tab = s.menu.look.tab.min(tabs.len() - 1);
    let list = rows(&tabs[tab]);
    let at = s.menu.look.row.get(tab).copied().unwrap_or(0).min(list.len().saturating_sub(1));
    list.get(at).copied()
}

fn t(key: &str) -> &str {
    mothercore_core::i18n::text(key)
}

/// The new look's share of a press: `act`, the actions pressed or repeating.
/// How many values a row has and the index of the one it has, in the order
/// the help lists them; none for a row whose value is not chosen here.
fn values_of(s: &State, item: &Item) -> Option<(usize, usize)> {
    match *item {
        Item::Opt(o) if s.opts[o].env.is_none() => Some((s.opts[o].def.choices.len() + 1, menu::index(s.opts[o].wanted))),
        Item::Style => Some((STYLE_NAMES.len(), style_index(s))),
        Item::Text => Some((TEXTS.len(), TEXTS.iter().position(|t| t.0 == text_size(s).0).unwrap_or(0))),
        Item::Heap => {
            let now = super::extra::asked().or(super::extra::heap().flatten());
            Some((super::extra::HEAPS.len(), super::extra::HEAPS.iter().position(|&mb| Some(mb) == now).unwrap_or(0)))
        }
        Item::Start(i) if !super::extra::fixed(i) => Some((super::extra::STARTS[i].values.len(), super::extra::current(s, i))),
        Item::See => Some((menu::SEES.len(), menu::SEES.iter().position(|&v| v == menu::see(s)).unwrap_or(0))),
        Item::KeyboardDriving => Some((2, usize::from(mouse::keyboard_driving_wanted()))),
        _ => None,
    }
}

/// The row given its value `to`, an index as [`values_of`] counts.
fn set_to(s: &mut State, item: Item, to: usize) {
    match item {
        Item::Opt(o) => {
            if menu::index(s.opts[o].wanted) != to {
                menu::change(s, o, menu::pick(to));
            }
        }
        Item::Style => {
            if to != style_index(s) {
                menu::set_style(s, STYLE_NAMES[to.min(STYLE_NAMES.len() - 1)]);
            }
        }
        Item::Text => menu::set_value(s, "text", (to != 0).then_some(TEXTS[to].0)),
        Item::Heap => {
            let mb = super::extra::HEAPS[to];
            let now = super::extra::asked().or(super::extra::heap().flatten());
            if Some(mb) != now && !super::extra::set_heap(mb) {
                s.menu.note = Some(t("look.heap.refused").to_owned());
            }
        }
        Item::Start(i) => {
            if !super::extra::selection(s, i).selected(to) {
                super::extra::set(s, i, to);
            }
        }
        Item::See => menu::set_see(s, menu::SEES[to]),
        Item::KeyboardDriving => menu::set_keyboard_driving(s, to != 0),
        Item::Restart | Item::Exit | Item::Export | Item::Import => {}
    }
}

/// The new look's share of a press: `act`, the actions pressed or repeating.
pub(super) fn act_on(s: &mut State, act: u32) {
    let tabs = tabs(s);
    let n = tabs.len();
    s.menu.look.row.resize(n, 0);
    s.menu.look.tab = s.menu.look.tab.min(n - 1);
    let tab = s.menu.look.tab;
    let list = rows(&tabs[tab]);
    let at = s.menu.look.row[tab].min(list.len().saturating_sub(1));
    let armed = s.menu.note.as_deref() == Some(t("look.restart.again"));
    let exit_armed = s.menu.note.as_deref() == Some(t("look.exit.again"));
    s.menu.note = None;
    // Reset the tab? Yes or no, nothing else.
    if s.menu.look.ask_reset {
        if act & CONFIRM != 0 {
            for item in &list {
                if let Item::Opt(o) = *item
                    && s.opts[o].env.is_none()
                {
                    menu::change(s, o, None);
                }
            }
            s.menu.look.ask_reset = false;
        } else if act & BACK != 0 {
            s.menu.look.ask_reset = false;
        }
        return;
    }
    // Choosing from the row's list: up and down move, Enter takes, back leaves.
    if let Some(k) = s.menu.look.choosing {
        let Some((n, _)) = list.get(at).and_then(|i| values_of(s, i)) else {
            s.menu.look.choosing = None;
            return;
        };
        if act & UP != 0 {
            s.menu.look.choosing = Some((k + n - 1) % n);
        } else if act & DOWN != 0 {
            s.menu.look.choosing = Some((k + 1) % n);
        } else if act & CONFIRM != 0 {
            s.menu.look.choosing = None;
            set_to(s, list[at], k);
        } else if act & BACK != 0 {
            s.menu.look.choosing = None;
        }
        return;
    }
    if act & UP != 0 {
        s.menu.look.row[tab] = (at + list.len() - 1) % list.len();
    } else if act & DOWN != 0 {
        s.menu.look.row[tab] = (at + 1) % list.len();
    } else if act & PREV_PAGE != 0 {
        s.menu.look.tab = (tab + n - 1) % n;
    } else if act & NEXT_PAGE != 0 {
        s.menu.look.tab = (tab + 1) % n;
    } else if act & RESET_ALL != 0 {
        s.menu.look.ask_reset = true;
    } else if act & CONFIRM != 0
        && let Some((n, now)) = list.get(at).and_then(|i| values_of(s, i))
        && n > 2
    {
        s.menu.look.choosing = Some(now);
    } else if act & (LEFT | RIGHT | CONFIRM | RESET) != 0 {
        let back = act & LEFT != 0;
        match list.get(at) {
            Some(Item::Export) => {
                if act & CONFIRM != 0 {
                    s.menu.note = Some(super::share::export(s));
                }
            }
            Some(Item::Import) => {
                if act & CONFIRM != 0 {
                    s.menu.note = Some(super::share::start_import(s));
                }
            }
            Some(Item::Restart) => {
                if act & CONFIRM != 0 {
                    if !armed {
                        s.menu.note = Some(t("look.restart.again").to_owned());
                    } else if !super::extra::restart() {
                        s.menu.note = Some(t("look.restart.failed").to_owned());
                    }
                }
            }
            Some(Item::Exit) => {
                if act & CONFIRM != 0 {
                    if !exit_armed {
                        s.menu.note = Some(t("look.exit.again").to_owned());
                    } else {
                        super::extra::exit();
                    }
                }
            }
            Some(Item::Style) => {
                let now = style_index(s);
                let n = STYLE_NAMES.len();
                let to = if act & RESET != 0 {
                    style_index_for("new")
                } else if back {
                    (now + n - 1) % n
                } else {
                    (now + 1) % n
                };
                if to != now {
                    menu::set_style(s, STYLE_NAMES[to]);
                }
            }
            Some(Item::Text) => {
                let now = TEXTS.iter().position(|t| t.0 == text_size(s).0).unwrap_or(0);
                let n = TEXTS.len();
                let to = if act & RESET != 0 { 0 } else if back { (now + n - 1) % n } else { (now + 1) % n };
                menu::set_value(s, "text", (to != 0).then_some(TEXTS[to].0));
            }
            Some(Item::Heap) => {
                if act & RESET == 0 {
                    let now = super::extra::asked().or(super::extra::heap().flatten());
                    let to = match now {
                        Some(1024) if !back => 2048,
                        Some(2048) if back => 1024,
                        Some(mb @ (1024 | 2048)) => mb,
                        _ => if back { 2048 } else { 1024 },
                    };
                    if Some(to) != now && !super::extra::set_heap(to) {
                        s.menu.note = Some(t("look.heap.refused").to_owned());
                    }
                }
            }
            Some(&Item::Start(i)) if super::extra::STARTS[i].key == "graphics_preset" => {
                if act & CONFIRM != 0 {
                    super::extra::toggle_performance_preset(s);
                } else if act & RIGHT != 0 {
                    super::extra::apply_performance_preset(s);
                } else if act & (RESET | LEFT) != 0 {
                    super::extra::restore_performance_preset(s);
                }
            }
            Some(&Item::Start(i)) if super::extra::fixed(i) => {
                s.menu.note = Some(t("look.start.fixed").to_owned());
            }
            Some(&Item::Start(i)) => {
                let n = super::extra::STARTS[i].values.len();
                let now = super::extra::current(s, i);
                let to = if act & RESET != 0 { 0 } else if back { (now + n - 1) % n } else { (now + 1) % n };
                super::extra::set(s, i, to);
            }
            Some(Item::See) => {
                let now = menu::SEES.iter().position(|&v| v == menu::see(s)).unwrap_or(2);
                let count = menu::SEES.len();
                let to = if act & RESET != 0 {
                    menu::SEE_DEFAULT
                } else {
                    menu::SEES[if back { (now + count - 1) % count } else { (now + 1) % count }]
                };
                menu::set_see(s, to);
            }
            Some(Item::KeyboardDriving) => {
                let now = usize::from(mouse::keyboard_driving_wanted());
                let to = if act & RESET != 0 { 0 } else { 1 - now };
                if to != now {
                    menu::set_keyboard_driving(s, to != 0);
                }
            }
            Some(&Item::Opt(o)) => match s.opts[o].def.env.filter(|_| s.opts[o].env.is_some()) {
                Some(var) => s.menu.note = Some(mothercore_core::i18n::format("menu.note.fixed_by_env", &[&var])),
                None if act & RESET != 0 => menu::change(s, o, None),
                None => {
                    let count = s.opts[o].def.choices.len() + 1;
                    let now = menu::index(s.opts[o].wanted);
                    let next = if back { (now + count - 1) % count } else { (now + 1) % count };
                    menu::change(s, o, menu::pick(next));
                }
            },
            None => {}
        }
    } else if act & BACK != 0 {
        menu::close(s);
    }
}

/// A row's control at the right of the list.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Control {
    /// Off or on, as a switch.
    Switch(bool),
    /// One of a list: the value, its place ("2 / 5") and both arrows.
    Choice,
}

/// A line of the list as it is laid out.
#[derive(Clone)]
enum Line {
    Heading(String),
    Row { label: String, value: String, values: Vec<String>, control: Control, dim: bool, pending: bool },
}

const LIST_TOP: f32 = 72.0;
const LIST_BOTTOM: f32 = 824.0;
const ROW_H: f32 = 36.0;
const HEAD_H: f32 = 22.0;

#[derive(Clone)]
struct ListLayout {
    bounds: Vec<(f32, f32)>,
    scroll: f32,
}

impl ListLayout {
    fn new(lines: &[Line], picked: usize, previous: f32) -> Self {
        let mut y = LIST_TOP;
        let mut bounds = Vec::with_capacity(lines.len());
        for (i, line) in lines.iter().enumerate() {
            if i > 0 && matches!(line, Line::Heading(_)) {
                y += HEAD_H;
            }
            bounds.push((y, y + ROW_H));
            y += ROW_H;
        }
        let mut scroll = previous.clamp(0.0, (y - LIST_BOTTOM).max(0.0));
        if let Some(&(start, end)) = bounds.get(picked) {
            // Keep a section heading with its first row when scrolling back up.
            let start = if picked > 0 && matches!(lines[picked - 1], Line::Heading(_)) {
                bounds[picked - 1].0
            } else {
                start
            };
            scroll = scroll.clamp(end - LIST_BOTTOM, start - LIST_TOP);
        }
        Self { bounds, scroll }
    }
}

/// What the picture shows, read from the state under its lock, so that the
/// painting (at the present) needs nothing of it.
fn style_index(s: &State) -> usize {
    style_index_for(menu::style(s))
}

fn style_index_for(name: &str) -> usize {
    STYLE_NAMES.iter().position(|&n| n == name).unwrap_or(0)
}

const STYLE_NAMES: [&str; 2] = ["new", "modern"];

#[derive(Clone)]
struct View {
    chinese: bool,
    playtime: Option<String>,
    badge_profile: String,
    badge_gate: String,
    badge_gate_ok: bool,
    badge_overlay: String,
    badge_style: String,
    /// Queued next-start profile/gate change, shown as a separate header badge.
    badge_next: Option<String>,
    tabs: Vec<String>,
    tab: usize,
    lines: Vec<Line>,
    layout: ListLayout,
    picked: usize,
    help_title: String,
    help_text: String,
    options: Vec<(String, bool)>,
    /// The option the cursor is on while a value is chosen from the list.
    pub(super) choosing: Option<usize>,
    notes: Vec<String>,
    foot_note: Option<String>,
    ask_reset: bool,
    see: u8,
    /// The text's own scale (letters and button prompts, not the layout).
    text: f32,
    words: Words,
}

/// The look's own words in the language shown.
#[derive(Clone)]
struct Words {
    options: String,
    buttons: [(String, char); 5],
    reset_title: String,
    reset_text: String,
}

fn upper(text: &str, chinese: bool) -> String {
    if chinese { text.to_owned() } else { text.to_uppercase() }
}

/// The sizes of the new look's text: kept value, message key, scale (as Darner's).
const TEXTS: [(&str, &str, f32); 4] =
    [("small", "look.text.small", 1.0), ("medium", "look.text.medium", 1.12), ("large", "look.text.large", 1.25), ("xlarge", "look.text.xlarge", 1.4)];

fn text_size(s: &State) -> (&'static str, &'static str, f32) {
    let kept = menu::value(s, "text");
    TEXTS.iter().copied().find(|t| Some(t.0) == kept.as_deref()).unwrap_or(TEXTS[0])
}

/// The text size kept in the menu's file, by its name (`small` when none).
pub(super) fn text_name(s: &State) -> &'static str {
    text_size(s).0
}

/// The names of the text sizes, the default first.
pub(super) fn text_names() -> Vec<&'static str> {
    TEXTS.iter().map(|t| t.0).collect()
}

fn heap_name(mb: Option<u32>) -> String {
    match mb {
        Some(mb) => format!("{mb} MiB"),
        None => format!("512 MiB ({})", t("look.heap.driver_default")),
    }
}

fn profile_badge_name(id: &str) -> &'static str {
    match id {
        "series-s" => "SERIES S",
        "ps5-pro" => "PS5 PRO",
        "performance" => "PERFORMANCE",
        _ => "SERIES X",
    }
}

/// Header profile/gate badges describe the active session; a queued next-start
/// profile or gate override gets its own clearly labelled `NEXT START:` badge.
fn profile_badges(
    active: mothercore_gpu::profile::Profile,
    active_allow_gate: bool,
    selected: &str,
    selected_allow_gate: bool,
) -> (String, String, bool, Option<String>) {
    use mothercore_gpu::profile::Profile;
    let active_id = active.id();
    let active_gate = active == Profile::Performance && active_allow_gate;
    let selected_gate = selected == "performance" && selected_allow_gate;
    let badge_profile = profile_badge_name(active_id).to_owned();
    let badge_gate = if active_gate { "NON-PARITY" } else { "PARITY" }.to_owned();
    let badge_next = if selected != active_id {
        let mut next = format!("NEXT START: {}", profile_badge_name(selected));
        if selected_gate {
            next.push_str(" · NON-PARITY");
        }
        Some(next)
    } else if selected_gate != active_gate {
        Some(format!("NEXT START: {}", if selected_gate { "NON-PARITY" } else { "PARITY" }))
    } else {
        None
    };
    (badge_profile, badge_gate, !active_gate, badge_next)
}

fn view(s: &mut State) -> View {
    let chinese = mothercore_core::i18n::language().starts_with("zh");
    let tabs = tabs(s);
    let tab = s.menu.look.tab.min(tabs.len() - 1);
    let list = rows(&tabs[tab]);
    let at = s.menu.look.row.get(tab).copied().unwrap_or(0).min(list.len().saturating_sub(1));
    let style_words = [
        t("look.menu_style.new").to_owned(),
        t("look.menu_style.modern").to_owned(),
    ];
    let selected_profile = super::extra::selected_profile(s);
    let active_profile = mothercore_gpu::profile::current();
    let (badge_profile, badge_gate, badge_gate_ok, badge_next) = profile_badges(
        active_profile,
        mothercore_gpu::profile::allow_gate_violations(),
        selected_profile,
        false,
    );
    let overlay_value = super::extra::start("overlay_style").map(|i| {
        super::extra::STARTS[i].values[super::extra::current(s, i)].0
    });
    let badge_overlay = match overlay_value {
        Some("wide") => "MEDIUM OVERLAY",
        Some("mini") => "SMALL OVERLAY",
        _ => "FULL OVERLAY",
    }
    .to_owned();
    let badge_style = match menu::style(s) {
        "modern" => "MC STYLE",
        _ => "CLASSIC",
    }
    .to_owned();
    let mut lines = Vec::new();
    let mut picked = 0;
    let mut n = 0;
    let mut pending_any = false;
    for section in &tabs[tab].sections {
        lines.push(Line::Heading(upper(t(section.title), chinese)));
        for item in &section.items {
            if n == at {
                picked = lines.len();
            }
            n += 1;
            lines.push(match *item {
                Item::Style => Line::Row {
                    label: t("look.menu_style.label").to_owned(),
                    value: style_words[style_index(s)].clone(),
                    values: style_words.to_vec(),
                    control: Control::Choice,
                    dim: false,
                    pending: false,
                },
                Item::Export => Line::Row {
                    label: t("look.share.export.label").to_owned(),
                    value: t("look.share.export.value").to_owned(),
                    values: vec![t("look.share.export.value").to_owned()],
                    control: Control::Choice,
                    dim: false,
                    pending: false,
                },
                Item::Import => Line::Row {
                    label: t("look.share.import.label").to_owned(),
                    value: t("look.share.import.value").to_owned(),
                    values: vec![t("look.share.import.value").to_owned()],
                    control: Control::Choice,
                    dim: false,
                    pending: false,
                },
                Item::Restart => Line::Row {
                    label: t("look.restart.label").to_owned(),
                    value: t("look.restart.value").to_owned(),
                    values: vec![t("look.restart.value").to_owned()],
                    control: Control::Choice,
                    dim: false,
                    pending: false,
                },
                Item::Exit => Line::Row {
                    label: t("look.exit.label").to_owned(),
                    value: t("look.exit.value").to_owned(),
                    values: vec![t("look.exit.value").to_owned()],
                    control: Control::Choice,
                    dim: false,
                    pending: false,
                },
                Item::KeyboardDriving => {
                    let on = mouse::keyboard_driving_wanted();
                    let pending = on != crate::vehicle::keyboard_driving();
                    pending_any |= pending;
                    Line::Row {
                        label: t("controls.keyboard_driving.label").to_owned(),
                        value: t(if on { "menu.choice.on" } else { "menu.choice.off" }).to_owned(),
                        values: vec![t("menu.choice.off").to_owned(), t("menu.choice.on").to_owned()],
                        control: Control::Switch(on),
                        dim: false,
                        pending,
                    }
                }
                Item::Text => Line::Row {
                    label: t("look.text.label").to_owned(),
                    value: t(text_size(s).1).to_owned(),
                    values: TEXTS.iter().map(|x| t(x.1).to_owned()).collect(),
                    control: Control::Choice,
                    dim: false,
                    pending: false,
                },
                Item::Heap => {
                    let read = super::extra::heap();
                    let pending = super::extra::asked().is_some_and(|a| Some(Some(a)) != read);
                    pending_any |= pending;
                    let shown = super::extra::asked().map(Some).or(read);
                    Line::Row {
                        label: t("look.heap.label").to_owned(),
                        value: shown.map_or_else(|| t("look.heap.unknown").to_owned(), heap_name),
                        values: super::extra::HEAPS.iter().map(|&mb| heap_name(Some(mb))).collect(),
                        control: Control::Choice,
                        dim: read.is_none(),
                        pending,
                    }
                }
                Item::Start(i) => {
                    let o = &super::extra::STARTS[i];
                    let at = super::extra::selection(s, i);
                    let fixed = super::extra::fixed(i);
                    let pending = if o.key == "profile" {
                        o.values[at.index].0 != active_profile.id()
                    } else {
                        false
                    };
                    pending_any |= pending;
                    let values: Vec<String> = o.values.iter().map(|v| super::extra::name(v.1).to_owned()).collect();
                    let off_on = o.values.len() == 2 && o.values.iter().all(|v| v.1.starts_with("menu.choice.o"));
                    Line::Row {
                        label: t(&format!("look.start.{}.label", o.key)).to_owned(),
                        value: at.custom.map_or_else(|| values[at.index].clone(), |sens| sens.to_string()),
                        control: if off_on { Control::Switch(o.values[at.index].0 == "1") } else { Control::Choice },
                        values,
                        dim: fixed,
                        pending,
                    }
                }
                Item::See => Line::Row {
                    label: t("look.see.label").to_owned(),
                    value: format!("{} %", menu::see(s)),
                    values: menu::SEES.iter().map(|v| format!("{v} %")).collect(),
                    control: Control::Choice,
                    dim: false,
                    pending: false,
                },
                Item::Opt(o) => {
                    let opt = &s.opts[o];
                    let label = menu::setting_label(opt.def).to_owned();
                    match &opt.env {
                        Some((text, _)) => Line::Row {
                            label,
                            value: text.clone(),
                            values: vec![text.clone()],
                            control: Control::Choice,
                            dim: true,
                            pending: false,
                        },
                        None => {
                            let values: Vec<String> = std::iter::once(opt.display_text(None))
                                .chain((0..opt.def.choices.len()).map(|i| opt.display_text(Some(i))))
                                .collect();
                            let texts: Vec<&str> = opt.def.choices.iter().map(|c| c.text).collect();
                            let control = match opt.wanted {
                                Some(i) if texts == ["off", "on"] => Control::Switch(i == 1),
                                _ => Control::Choice,
                            };
                            let pending = opt.wanted != opt.running && matches!(opt.when(s.live), When::Start(_));
                            pending_any |= pending;
                            let values: Vec<String> = values.into_iter().enumerate().map(|(j, v)| with_size(s, opt, j.checked_sub(1), v, true)).collect();
                            let value = with_size(s, opt, opt.wanted, opt.display_text(opt.wanted), true);
                            Line::Row { label, value, values, control, dim: unused(s, opt), pending }
                        }
                    }
                }
            });
        }
    }
    let (help_title, help_text, options, mut notes) = match list.get(at) {
        Some(Item::Style) => (
            t("look.menu_style.label").to_owned(),
            t("look.menu_style.about").to_owned(),
            style_words
                .iter()
                .enumerate()
                .map(|(i, w)| (w.clone(), i == style_index(s)))
                .collect(),
            Vec::new(),
        ),
        Some(Item::Export) => (
            t("look.share.export.label").to_owned(),
            mothercore_core::i18n::format("look.share.export.about", &[&super::share::FILE_NAME]),
            Vec::new(),
            vec![t("look.share.effect").to_owned()],
        ),
        Some(Item::Import) => (
            t("look.share.import.label").to_owned(),
            t("look.share.import.about").to_owned(),
            Vec::new(),
            vec![t("look.share.effect").to_owned()],
        ),
        Some(Item::Restart) => (
            t("look.restart.label").to_owned(),
            t("look.restart.about").to_owned(),
            Vec::new(),
            Vec::new(),
        ),
        Some(Item::Exit) => (
            t("look.exit.label").to_owned(),
            t("look.exit.about").to_owned(),
            Vec::new(),
            Vec::new(),
        ),
        Some(Item::KeyboardDriving) => (
            t("controls.keyboard_driving.label").to_owned(),
            t("controls.about.keyboard_driving").to_owned(),
            vec![
                (t("menu.choice.off").to_owned(), !mouse::keyboard_driving_wanted()),
                (t("menu.choice.on").to_owned(), mouse::keyboard_driving_wanted()),
            ],
            Vec::new(),
        ),
        Some(Item::Text) => (
            t("look.text.label").to_owned(),
            t("look.text.about").to_owned(),
            TEXTS.iter().map(|x| (t(x.1).to_owned(), x.0 == text_size(s).0)).collect(),
            Vec::new(),
        ),
        Some(Item::Heap) => {
            let read = super::extra::heap();
            let mut notes = vec![t("look.heap.admin").to_owned()];
            if read.is_none() {
                notes.push(t("look.heap.unknown").to_owned());
            }
            if let Some(a) = super::extra::asked() {
                notes.push(format!("\t{}", mothercore_core::i18n::format("look.heap.asked", &[&heap_name(Some(a))])));
            }
            (
                t("look.heap.label").to_owned(),
                t("look.heap.about").to_owned(),
                super::extra::HEAPS.iter().map(|&mb| (heap_name(Some(mb)), read == Some(Some(mb)))).collect(),
                notes,
            )
        }
        Some(&Item::Start(i)) => {
            let o = &super::extra::STARTS[i];
            let at = super::extra::selection(s, i);
            let mut notes = if super::extra::live_now(o) {
                Vec::new()
            } else {
                vec![t("look.console.next").to_owned()]
            };
            if super::extra::fixed(i) {
                notes.push(mothercore_core::i18n::format("look.start.fixed_by", &[&o.first.unwrap_or("")]));
            }
            (
                t(&format!("look.start.{}.label", o.key)).to_owned(),
                t(&format!("look.start.{}.about", o.key)).to_owned(),
                o.values.iter().enumerate().map(|(j, v)| (super::extra::name(v.1).to_owned(), at.selected(j))).collect(),
                notes,
            )
        }
        Some(Item::See) => (
            t("look.see.label").to_owned(),
            t("look.see.about").to_owned(),
            menu::SEES.iter().map(|&v| (format!("{v} %"), v == menu::see(s))).collect(),
            Vec::new(),
        ),
        Some(&Item::Opt(o)) => {
            let opt = &s.opts[o];
            // The default named for whose it is: the game's or the layer's.
            let layer = opt.def.target.layer_default().is_some();
            let short = mothercore_core::i18n::text(if layer { "menu.value.default" } else { "menu.value.title" });
            let shown = opt.display_text(None);
            let whose = t(if layer { "look.default.layer_name" } else { "look.default.title_name" });
            // "Default (Mothercore): DLSS ...", the value known after a colon.
            let detail = shown.strip_prefix(short).map(str::trim).and_then(|d| d.strip_prefix('(')).and_then(|d| d.strip_suffix(')'));
            let default_text = match detail {
                Some(d) if !d.is_empty() => format!("{whose}: {d}"),
                _ => whose.to_owned(),
            };
            let mut options = vec![(with_size(s, opt, None, default_text, false), opt.wanted.is_none())];
            options.extend((0..opt.def.choices.len()).map(|i| (with_size(s, opt, Some(i), opt.display_text(Some(i)), false), opt.wanted == Some(i))));
            let mut notes = Vec::new();
            if matches!(opt.def.key, "scaling_mode" | "upscaler_mode") {
                let (w, h) = output_size(s);
                notes.push(mothercore_core::i18n::format("look.res.output", &[&format!("{w} × {h}")]));
                if unused(s, opt) {
                    notes.push(t(if opt.def.key == "scaling_mode" { "look.res.unused_upscaler" } else { "look.res.needs_upscaler" }).to_owned());
                }
            }
            match (&opt.env, opt.def.env) {
                (Some((text, _)), Some(var)) => notes.push(mothercore_core::i18n::format("menu.effect.env", &[&var, text])),
                _ => {
                    let when = opt.when(s.live);
                    let soon = matches!(when, When::Now | When::Reset);
                    let running = if opt.wanted != opt.running && !soon {
                        mothercore_core::i18n::format("menu.status.this_run", &[&opt.display_text(opt.running)])
                    } else {
                        super::ours_status(opt.def.target)
                    };
                    // A line after a tab: plain help under the pink note, in white.
                    notes.push(format!("{}\t{running}", super::file::when_localized(when)));
                }
            }
            if opt.env.is_none() {
                // What the first value, the default, is.
                let key = if opt.def.target.layer_default().is_some() { "look.default.layer" } else { "look.default.title" };
                notes.push(format!("	{}", t(key)));
            }
            if s.manager.is_none() && opt.def.target.in_block() {
                notes.push(t("menu.status.no_hooks").to_owned());
            }
            (menu::setting_label(opt.def).to_owned(), menu::setting_about(opt.def).to_owned(), options, notes)
        }
        None => (String::new(), String::new(), Vec::new(), Vec::new()),
    };
    if tabs[tab].sections.iter().any(|s| s.title == "look.section.untested") {
        notes.push(format!("\t{}", t("menu.page_about.untested")));
    }
    let foot_note = match &s.menu.note {
        Some(note) => Some(note.clone()),
        None if pending_any => Some(t("look.pending_restart").to_owned()),
        None => None,
    };
    s.menu.look.scroll.resize(tabs.len(), 0.0);
    let layout = ListLayout::new(&lines, picked, s.menu.look.scroll[tab]);
    s.menu.look.scroll[tab] = layout.scroll;
    View {
        chinese,
        playtime: menu::playtime_line(s),
        badge_profile,
        badge_gate,
        badge_gate_ok,
        badge_overlay,
        badge_style,
        badge_next,
        tabs: tabs.iter().map(|t_| upper(t(t_.name), chinese)).collect(),
        tab,
        lines,
        layout,
        picked,
        help_title: upper(&help_title, chinese),
        help_text,
        options,
        choosing: s.menu.look.choosing,
        notes,
        foot_note,
        ask_reset: s.menu.look.ask_reset,
        see: menu::see(s),
        text: text_size(s).2,
        words: Words {
            options: t("look.options").to_owned(),
            buttons: [
                (upper(t("look.foot.reset_all"), chinese), 'Y'),
                (upper(t("look.foot.reset_default"), chinese), 'X'),
                (upper(t("look.foot.switch_tab"), chinese), 'T'),
                (upper(t("look.foot.select"), chinese), 'A'),
                (upper(t("look.foot.back"), chinese), 'B'),
            ],
            reset_title: upper(t("look.reset.title"), chinese),
            reset_text: t("look.reset.text").to_owned(),
        },
    }
}

fn opt_of<'a>(s: &'a State, key: &str) -> Option<&'a super::Opt> {
    s.opts.iter().find(|o| o.def.key == key)
}

/// The value an option has in the file (the environment's first), if any.
fn value_of(opt: &super::Opt) -> Option<f64> {
    match &opt.env {
        Some((_, v)) => Some(*v),
        None => opt.wanted.map(|i| opt.def.choices[i].value),
    }
}

/// The output size chosen (at the next start), else the console's default.
fn output_size(s: &State) -> (u32, u32) {
    match opt_of(s, "resolution").and_then(value_of) {
        Some(v) => mothercore_game::settings::size_of(v),
        None if crate::console::current() == crate::console::Console::SeriesS => (1920, 1080),
        None => (3840, 2160),
    }
}

/// Whether DLSS or FSR upscales (the default is the layer's DLSS or FSR).
fn upscaler_on(s: &State) -> bool {
    opt_of(s, "upscaler").and_then(value_of).is_none_or(|v| v != 0.0)
}

/// Whether the option does nothing as the others stand.
fn unused(s: &State, opt: &super::Opt) -> bool {
    match opt.def.key {
        "scaling_mode" => upscaler_on(s),
        "upscaler_mode" => !upscaler_on(s),
        _ => false,
    }
}

/// Suffix naming the internal render resolution and its share of the output.
fn render_size_suffix(w: u32, h: u32, a: u32, b: u32, ratio: f64) -> String {
    let pct = ratio * 100.0;
    let shown = if (pct - pct.round()).abs() < 0.05 { format!("{pct:.0}%") } else { format!("{pct:.1}%") };
    format!(" · Internal render: {a} × {b} ({shown} of {w} × {h})")
}

/// The same in short, for the option's row.
fn render_size_short(a: u32, b: u32, ratio: f64) -> String {
    let pct = format!("{:.1}", ratio * 100.0);
    format!(" · {a}×{b} ({}%)", pct.strip_suffix(".0").unwrap_or(&pct))
}

/// The render size of a value of the render scale or of the upscaler's mode,
/// after its name. The help's default and choices say explicitly that this is
/// the internal render size, not the game's output size; a row (`short`) has
/// room for the size and its share only.
fn with_size(s: &State, opt: &super::Opt, pick: Option<usize>, text: String, short: bool) -> String {
    let (w, h) = output_size(s);
    let size = match opt.def.key {
        "scaling_mode" => {
            let i = match pick {
                Some(i) => Some(i),
                None => opt.title.map(|v| v as usize),
            };
            i.and_then(|i| opt.def.choices.get(i)).and_then(|c| {
                let (a, b) = c.text.split_once('/')?;
                let (a, b): (f64, f64) = (a.parse().ok()?, b.parse().ok()?);
                Some(((w as f64 * a / b).round() as u32, (h as f64 * a / b).round() as u32, a / b))
            })
        }
        "upscaler_mode" => {
            let r = match &opt.env {
                Some((_, v)) => *v,
                None => pick.map_or(0.5, |i| opt.def.choices[i].value),
            };
            let side = |x: u32| (((x as f64 * r) / 16.0).round() as u32 * 16).max(16);
            Some((side(w), side(h), r))
        }
        _ => None,
    };
    match size {
        Some((a, b, ratio)) if short => format!("{text}{}", render_size_short(a, b, ratio)),
        Some((a, b, ratio)) => format!("{text}{}", render_size_suffix(w, h, a, b, ratio)),
        None => text,
    }
}

/// Shows the menu as it stands in the selected renderer (`new` or `modern`)
/// from the next present on. Both paint the same `view(s)` row set built from
/// [`NAV_LAYOUT`]; False only if painting is unavailable (the caller then shows
/// the legacy text panel fallback).
pub(super) fn show(s: &mut State, modern: bool) -> bool {
    if s.opts.is_empty() {
        return false;
    }
    let v = view(s);
    if modern {
        mothercore_gpu::overlay::show_painted(Arc::new(move |w, h| paint_rust(&v, w, h)));
        return true;
    }
    // A first painting here, small, tells whether GDI paints at all.
    if paint_gdi(&v, 320, 180).is_none() {
        return false;
    }
    mothercore_gpu::overlay::show_painted(Arc::new(move |w, h| paint_gdi(&v, w, h)));
    true
}

// ---------------------------------------------------------------- painting

type Rgb = (u8, u8, u8);

const LOGO_64: &[u8] = include_bytes!("logo_64.rgba");

// Mothercore Cyber-Glass palette: midnight navy-slate, electric cyan, and coral accents.
const WHITE: Rgb = (0xF1, 0xF5, 0xF9);
const IVORY: Rgb = (0xE6, 0xF4, 0xF8);
const LILAC: Rgb = (0x38, 0xE8, 0xFF);
const PINK: Rgb = (0xF2, 0x6C, 0x5B);
const DIM: Rgb = (0x8A, 0x9B, 0xB0);

const CHINESE_FACE: &str = "Microsoft YaHei UI";

#[repr(C)]
struct BitmapInfoHeader {
    size: u32,
    width: i32,
    height: i32,
    planes: u16,
    bit_count: u16,
    compression: u32,
    size_image: u32,
    x_pels_per_meter: i32,
    y_pels_per_meter: i32,
    clr_used: u32,
    clr_important: u32,
}

#[repr(C)]
struct BitmapInfo {
    header: BitmapInfoHeader,
    colors: [u32; 1],
}

#[repr(C)]
struct GdiSize {
    cx: i32,
    cy: i32,
}

#[link(name = "gdi32")]
unsafe extern "system" {
    fn CreateCompatibleDC(hdc: *mut c_void) -> *mut c_void;
    fn DeleteDC(hdc: *mut c_void) -> i32;
    fn CreateDIBSection(
        hdc: *mut c_void,
        info: *const BitmapInfo,
        usage: u32,
        bits: *mut *mut c_void,
        section: *mut c_void,
        offset: u32,
    ) -> *mut c_void;
    fn SelectObject(hdc: *mut c_void, object: *mut c_void) -> *mut c_void;
    fn DeleteObject(object: *mut c_void) -> i32;
    #[allow(clippy::too_many_arguments)]
    fn CreateFontW(
        height: i32,
        width: i32,
        escapement: i32,
        orientation: i32,
        weight: i32,
        italic: u32,
        underline: u32,
        strikeout: u32,
        charset: u32,
        out_precision: u32,
        clip_precision: u32,
        quality: u32,
        pitch_and_family: u32,
        face: *const u16,
    ) -> *mut c_void;
    fn SetBkMode(hdc: *mut c_void, mode: i32) -> i32;
    fn SetTextColor(hdc: *mut c_void, color: u32) -> u32;
    fn TextOutW(hdc: *mut c_void, x: i32, y: i32, text: *const u16, count: i32) -> i32;
    fn GetTextExtentPoint32W(hdc: *mut c_void, text: *const u16, count: i32, size: *mut GdiSize) -> i32;
    fn GdiFlush() -> i32;
}

const TRANSPARENT: i32 = 1;
const ANTIALIASED_QUALITY: u32 = 4;
const DEFAULT_CHARSET: u32 = 1;

type Font = (&'static str, u32, i32);

/// A DIB section to paint on: shapes into its pixels, text with GDI as it
/// comes (GDI leaves the alpha byte of the pixels it touched at 0, which
/// [`Canvas::finish`] makes solid).
struct Canvas {
    dc: *mut c_void,
    bitmap: *mut c_void,
    old: *mut c_void,
    bits: *mut u8,
    w: i32,
    h: i32,
    fonts: HashMap<Font, *mut c_void>,
    chinese: bool,
}

impl Canvas {
    fn new(w: u32, h: u32, chinese: bool) -> Option<Canvas> {
        let info = BitmapInfo {
            header: BitmapInfoHeader {
                size: size_of::<BitmapInfoHeader>() as u32,
                width: w as i32,
                height: -(h as i32),
                planes: 1,
                bit_count: 32,
                compression: 0,
                size_image: 0,
                x_pels_per_meter: 0,
                y_pels_per_meter: 0,
                clr_used: 0,
                clr_important: 0,
            },
            colors: [0],
        };
        // SAFETY: a DC and a DIB section of our own, released in `drop`.
        unsafe {
            let dc = CreateCompatibleDC(std::ptr::null_mut());
            if dc.is_null() {
                return None;
            }
            let mut bits: *mut c_void = std::ptr::null_mut();
            let bitmap = CreateDIBSection(dc, &info, 0, &mut bits, std::ptr::null_mut(), 0);
            if bitmap.is_null() || bits.is_null() {
                DeleteDC(dc);
                return None;
            }
            let old = SelectObject(dc, bitmap);
            SetBkMode(dc, TRANSPARENT);
            Some(Canvas { dc, bitmap, old, bits: bits.cast(), w: w as i32, h: h as i32, fonts: HashMap::new(), chinese })
        }
    }

    fn px(&mut self) -> &mut [u8] {
        // SAFETY: the DIB section's pixels, 4 bytes each, ours while the canvas lives; GDI's
        // drawing so far is finished first.
        unsafe {
            GdiFlush();
            std::slice::from_raw_parts_mut(self.bits, (self.w * self.h * 4) as usize)
        }
    }

    fn font(&mut self, (face, px, weight): Font) -> *mut c_void {
        let face = if self.chinese { CHINESE_FACE } else { face };
        *self.fonts.entry((face, px, weight)).or_insert_with(|| {
            let name: Vec<u16> = face.encode_utf16().chain([0]).collect();
            // SAFETY: a font of our own, deleted in `drop`.
            unsafe { CreateFontW(-(px as i32), 0, 0, 0, weight, 0, 0, 0, DEFAULT_CHARSET, 0, 0, ANTIALIASED_QUALITY, 0, name.as_ptr()) }
        })
    }

    fn width(&mut self, text: &str, font: Font) -> f32 {
        let f = self.font(font);
        let wide: Vec<u16> = text.encode_utf16().collect();
        let mut size = GdiSize { cx: 0, cy: 0 };
        // SAFETY: our DC and font; the text and size are ours.
        unsafe {
            SelectObject(self.dc, f);
            GetTextExtentPoint32W(self.dc, wide.as_ptr(), wide.len() as i32, &mut size);
        }
        size.cx as f32
    }

    /// Text at `x` with its middle at `mid`.
    fn text(&mut self, x: f32, mid: f32, text: &str, font: Font, (r, g, b): Rgb) {
        let f = self.font(font);
        let wide: Vec<u16> = text.encode_utf16().collect();
        let top = mid - font.1 as f32 * 0.62;
        // SAFETY: our DC and font; the text is ours.
        unsafe {
            SelectObject(self.dc, f);
            SetTextColor(self.dc, u32::from(r) | u32::from(g) << 8 | u32::from(b) << 16);
            TextOutW(self.dc, x.round() as i32, top.round() as i32, wide.as_ptr(), wide.len() as i32);
        }
    }

    /// `rgb` over pixel `(x, y)` by `a`; `solid`: the pixel becomes as solid as that much of it.
    // One argument per input of this per-frame drawing path.
    #[allow(clippy::too_many_arguments)]
    fn put(px: &mut [u8], w: i32, h: i32, x: i32, y: i32, (r, g, b): Rgb, a: f32, _solid: bool) {
        if x < 0 || y < 0 || x >= w || y >= h || a <= 0.0 {
            return;
        }
        let a = a.min(1.0);
        let i = (y * w + x) as usize * 4;
        let p = &mut px[i..i + 4];
        let da = f32::from(p[3]) / 255.0;
        let oa = a + da * (1.0 - a);
        if oa <= 0.0 {
            return;
        }
        let keep = da * (1.0 - a);
        let blend = |dst: u8, src: u8| {
            ((f32::from(src) * a + f32::from(dst) * keep) / oa).round().clamp(0.0, 255.0) as u8
        };
        p[0] = blend(p[0], b);
        p[1] = blend(p[1], g);
        p[2] = blend(p[2], r);
        p[3] = (oa * 255.0).round().clamp(0.0, 255.0) as u8;
    }

    // One argument per input of this per-frame drawing path.
    #[allow(clippy::too_many_arguments)]
    fn rect(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, rgb: Rgb, a: f32, solid: bool) {
        let (w, h) = (self.w, self.h);
        let px = self.px();
        for y in (y0.floor() as i32).max(0)..(y1.ceil() as i32).min(h) {
            let cy = (y1.min(y as f32 + 1.0) - y0.max(y as f32)).clamp(0.0, 1.0);
            for x in (x0.floor() as i32).max(0)..(x1.ceil() as i32).min(w) {
                let cx = (x1.min(x as f32 + 1.0) - x0.max(x as f32)).clamp(0.0, 1.0);
                Self::put(px, w, h, x, y, rgb, a * cx * cy, solid);
            }
        }
    }

    /// A shape by its signed distance (negative inside) over its box, smoothed at the edge.
    fn shape(&mut self, (x0, y0, x1, y1): (f32, f32, f32, f32), rgb: Rgb, a: f32, solid: bool, d: impl Fn(f32, f32) -> f32) {
        let (w, h) = (self.w, self.h);
        let px = self.px();
        for y in (y0.floor() as i32 - 1).max(0)..(y1.ceil() as i32 + 1).min(h) {
            for x in (x0.floor() as i32 - 1).max(0)..(x1.ceil() as i32 + 1).min(w) {
                let cover = (0.5 - d(x as f32 + 0.5, y as f32 + 0.5)).clamp(0.0, 1.0);
                if cover > 0.0 {
                    Self::put(px, w, h, x, y, rgb, a * cover, solid);
                }
            }
        }
    }

    fn disc(&mut self, cx: f32, cy: f32, r: f32, rgb: Rgb) {
        self.shape((cx - r, cy - r, cx + r, cy + r), rgb, 1.0, true, |px, py| ((px - cx).powi(2) + (py - cy).powi(2)).sqrt() - r);
    }

    #[allow(clippy::too_many_arguments)]
    fn round_rect(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, r: f32, rgb: Rgb, a: f32, solid: bool) {
        let r = r.min((x1 - x0) * 0.5).min((y1 - y0) * 0.5).max(0.0);
        let (cx, cy) = ((x0 + x1) * 0.5, (y0 + y1) * 0.5);
        let (hx, hy) = ((x1 - x0) * 0.5 - r, (y1 - y0) * 0.5 - r);
        self.shape((x0, y0, x1, y1), rgb, a, solid, |px, py| {
            let dx = (px - cx).abs() - hx;
            let dy = (py - cy).abs() - hy;
            (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt() + dx.max(dy).min(0.0) - r
        });
    }

    fn finish_rgba(mut self) -> Vec<[u8; 4]> {
        self.px()
            .chunks_exact(4)
            .map(|p| {
                let a = if p[3] == 0 && (p[0] != 0 || p[1] != 0 || p[2] != 0) { 255 } else { p[3] };
                [p[2], p[1], p[0], a]
            })
            .collect()
    }

    fn line(&mut self, (ax, ay): (f32, f32), (bx, by): (f32, f32), t: f32, rgb: Rgb, a: f32) {
        let (dx, dy) = (bx - ax, by - ay);
        let len2 = (dx * dx + dy * dy).max(1e-6);
        let r = t / 2.0;
        let b = (ax.min(bx) - r, ay.min(by) - r, ax.max(bx) + r, ay.max(by) + r);
        self.shape(b, rgb, a, a >= 0.99, |px, py| {
            let s = (((px - ax) * dx + (py - ay) * dy) / len2).clamp(0.0, 1.0);
            ((px - ax - s * dx).powi(2) + (py - ay - s * dy).powi(2)).sqrt() - r
        });
    }

}

impl Drop for Canvas {
    fn drop(&mut self) {
        // SAFETY: objects created by `new` and `font`, deselected before deletion.
        unsafe {
            SelectObject(self.dc, self.old);
            for &f in self.fonts.values() {
                DeleteObject(f);
            }
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

// ------------------------------------------------- centered card (new + modern)

const REF_W: f32 = 1152.0;
const REF_H: f32 = 886.0;
const CARD_BG: Rgb = (9, 15, 26);
const CARD_BG2: Rgb = (14, 24, 39);
const CARD_LINE: Rgb = (42, 66, 94);
const GREEN: Rgb = (52, 211, 153);
const AMBER: Rgb = (251, 191, 36);

#[derive(Clone, Copy)]
struct CardLayout {
    x0: f32,
    y0: f32,
    k: f32,
    text: f32,
}

impl CardLayout {
    /// `w` x `h` are the swap chain's native output pixels (e.g. 1920x1080 or
    /// 2560x1440): the card is laid out at 60% of that width directly in those
    /// pixels, never in a fixed 1920x1080 intermediate that is later rescaled.
    fn of(w: u32, h: u32, text: f32) -> CardLayout {
        let ww = w as f32;
        let hh = h as f32;
        let mut k = (ww * 0.60 / REF_W).max(0.15);
        let mut cw = ww * 0.60;
        let mut ch = REF_H * k;
        if ch > hh * 0.88 {
            ch = hh * 0.88;
            k = ch / REF_H;
            cw = REF_W * k;
        }
        CardLayout { x0: (ww - cw) * 0.5, y0: (hh - ch) * 0.5, k, text }
    }
    fn x(&self, v: f32) -> f32 {
        self.x0 + v * self.k
    }
    fn y(&self, v: f32) -> f32 {
        self.y0 + v * self.k
    }
    fn s(&self, v: f32) -> f32 {
        v * self.k
    }
    fn px(&self, size: f32) -> f32 {
        (size * self.k * self.text).max(7.0)
    }
}

/// The colours of a renderer's texts and marks.
struct Skin {
    /// Titles and the picked row.
    text: Rgb,
    /// Other rows and the help.
    soft: Rgb,
    /// What is off, or only a hint.
    dim: Rgb,
    /// The names of the other tabs.
    tab: Rgb,
    /// Headings, and the value in use.
    accent: Rgb,
    /// The picked row's value.
    chosen: Rgb,
    /// When a change takes effect.
    note: Rgb,
    good: Rgb,
    warn: Rgb,
}

const CLASSIC_SKIN: Skin = Skin { text: WHITE, soft: IVORY, dim: DIM, tab: DIM, accent: LILAC, chosen: WHITE, note: PINK, good: GREEN, warn: AMBER };

const BLOCK_SKIN: Skin = Skin {
    text: (0xFF, 0xFF, 0xFF),
    soft: (0xD0, 0xD0, 0xD0),
    dim: (0x9C, 0x9C, 0x9C),
    tab: (0xE4, 0xE4, 0xE4),
    accent: BLOCK_LIME,
    chosen: BLOCK_LIME,
    note: (0xFF, 0xAA, 0x00),
    good: BLOCK_LIME,
    warn: (0xFF, 0x55, 0x55),
};

// The stone panels of MC Style: the card, its raised buttons, its sunken slots, and their edges.
const BLOCK_CARD: Rgb = (0x2B, 0x2B, 0x2B);
const BLOCK_BUTTON: Rgb = (0x3C, 0x3C, 0x3C);
const BLOCK_SLOT: Rgb = (0x1F, 0x1F, 0x1F);
const BLOCK_LIGHT: Rgb = (0x6E, 0x6E, 0x6E);
const BLOCK_DARK: Rgb = (0x10, 0x10, 0x10);
const BLOCK_GREEN: Rgb = (0x3C, 0x85, 0x27);
const BLOCK_LIME: Rgb = (0x55, 0xFF, 0x55);

/// What the shared scene is painted with: texts and shapes, and the parts of the menu made of them. The
/// parts are Classic's unless a renderer has its own. `u` is the size of one unit of the card in pixels.
trait Backend {
    const SKIN: Skin;
    /// A title, heading or value, which a renderer may set off from the ground.
    fn draw_head(&mut self, x: f32, mid: f32, text: &str, px: f32, color: Rgb, alpha: f32) {
        self.draw_text(x, mid, text, px, true, color, alpha);
    }
    fn head_right(&mut self, right: f32, mid: f32, text: &str, px: f32, color: Rgb, alpha: f32) {
        let w = self.text_width(text, px, true);
        self.draw_head(right - w, mid, text, px, color, alpha);
    }
    /// The whole card, `alpha` as solid as the chosen transparency leaves it.
    fn card(&mut self, l: &CardLayout, alpha: f32) {
        self.round_rect(l.x(-1.0), l.y(-1.0), l.x(REF_W + 1.0), l.y(REF_H + 1.0), l.s(15.0), CARD_LINE, 0.55);
        self.round_rect(l.x(0.0), l.y(0.0), l.x(REF_W), l.y(REF_H), l.s(13.5), CARD_BG, alpha);
        self.round_rect(l.x(2.0), l.y(2.0), l.x(REF_W - 2.0), l.y(REF_H - 2.0), l.s(12.0), CARD_BG2, 0.30);
    }
    /// The ground of the help column.
    fn help_ground(&mut self, _l: &CardLayout) {}
    /// A line between two parts of the card.
    fn rule(&mut self, x0: f32, x1: f32, y: f32, u: f32, alpha: f32) {
        self.line(x0, y, x1, y, u, CARD_LINE, alpha);
    }
    /// The line under a title.
    fn title_rule(&mut self, x0: f32, x1: f32, y: f32, u: f32) {
        self.line(x0, y, x1, y, u * 1.6, PINK, 0.85);
    }
    #[allow(clippy::too_many_arguments)]
    fn badge(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, u: f32, color: Rgb) {
        self.round_rect(x0, y0, x1, y1, u * 5.0, color, 0.15);
        self.line(x0 + u * 5.0, y1, x1 - u * 5.0, y1, u, color, 0.55);
    }
    /// A name's place in the navigation, with its mark at `dot`.
    #[allow(clippy::too_many_arguments)]
    fn tab(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, dot: f32, u: f32, active: bool) {
        if active {
            self.round_rect(x0, y0, x1, y1, u * 8.0, (17, 38, 58), 0.96);
            self.rect(x0, y0 + u * 6.0, x0 + u * 3.0, y1 - u * 6.0, LILAC, 1.0);
        }
        self.circle(dot, (y0 + y1) * 0.5, u * 3.4, if active { LILAC } else { DIM }, if active { 1.0 } else { 0.7 });
    }
    /// The ground of an option's row.
    fn row(&mut self, l: &CardLayout, y0: f32, y1: f32, picked: bool) {
        if picked {
            self.round_rect(l.x(208.0), y0, l.x(820.0), y1, l.s(6.0), (20, 48, 68), 0.82);
            self.rect(l.x(208.0), y0 + l.s(5.0), l.x(211.0), y1 - l.s(5.0), LILAC, 1.0);
        } else {
            self.line(l.x(212.0), y1, l.x(816.0), y1, l.s(1.0), WHITE, 0.06);
        }
    }
    /// The mark of a change that waits for the next start.
    fn mark(&mut self, x: f32, mid: f32, u: f32) {
        self.circle(x, mid, u * 2.6, PINK, 1.0);
    }
    fn switch(&mut self, x0: f32, mid: f32, u: f32, on: bool) {
        let (w, h) = (u * 42.0, u * 20.0);
        self.round_rect(x0, mid - h * 0.5, x0 + w, mid + h * 0.5, h * 0.5, if on { PINK } else { (43, 58, 78) }, 0.95);
        let knob = if on { x0 + w - h * 0.5 } else { x0 + h * 0.5 };
        self.circle(knob, mid, h * 0.5 - u * 2.5, IVORY, 1.0);
    }
    /// The arrow to the value before or after.
    fn arrow(&mut self, x: f32, mid: f32, h: f32, right: bool, color: Rgb) {
        let w = h * 0.45 * if right { 1.0 } else { -1.0 };
        let t = (h * 0.14).max(1.2);
        self.line(x - w / 2.0, mid - h / 2.0, x + w / 2.0, mid, t, color, 0.9);
        self.line(x + w / 2.0, mid, x - w / 2.0, mid + h / 2.0, t, color, 0.9);
    }
    /// The part of a long list that is shown.
    fn thumb(&mut self, x0: f32, y0: f32, x1: f32, y1: f32) {
        self.rect(x0, y0, x1, y1, LILAC, 0.42);
    }
    /// The value the cursor is on while one is chosen from the list.
    fn cursor(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, u: f32) {
        self.round_rect(x0, y0, x1, y1, u * 4.0, (28, 60, 82), 0.86);
        self.rect(x0, y0, x0 + u * 4.0, y1, PINK, 0.9);
    }
    /// The ground of a question over the card.
    fn dialog(&mut self, l: &CardLayout, x0: f32, y0: f32, x1: f32, y1: f32) {
        self.round_rect(l.x(0.0), l.y(0.0), l.x(REF_W), l.y(REF_H), l.s(13.0), (4, 8, 14), 0.78);
        self.round_rect(x0 - l.s(1.0), y0 - l.s(1.0), x1 + l.s(1.0), y1 + l.s(1.0), l.s(15.0), CARD_LINE, 0.85);
        self.round_rect(x0, y0, x1, y1, l.s(13.0), (11, 19, 31), 0.98);
    }
    fn text_width(&mut self, text: &str, px: f32, bold: bool) -> f32;
    fn draw_text(&mut self, x: f32, mid: f32, text: &str, px: f32, bold: bool, color: Rgb, alpha: f32);
    fn text_right(&mut self, right: f32, mid: f32, text: &str, px: f32, bold: bool, color: Rgb, alpha: f32) {
        let w = self.text_width(text, px, bold);
        self.draw_text(right - w, mid, text, px, bold, color, alpha);
    }
    fn fitted(&mut self, text: &str, px: f32, bold: bool, room: f32) -> String {
        if self.text_width(text, px, bold) <= room {
            return text.to_owned();
        }
        let chars: Vec<char> = text.chars().collect();
        for n in (0..chars.len()).rev() {
            let cut = chars[..n].iter().collect::<String>().trim_end().to_owned() + "...";
            if self.text_width(&cut, px, bold) <= room {
                return cut;
            }
        }
        String::new()
    }
    fn wrap(&mut self, text: &str, px: f32, bold: bool, room: f32) -> Vec<String> {
        let mut lines = Vec::new();
        let mut line = String::new();
        let cjk = text.chars().any(|c| mothercore_core::i18n::char_width(c) > 1);
        let pieces: Vec<String> =
            if cjk { text.chars().map(String::from).collect() } else { text.split_whitespace().map(|w| format!("{w} ")).collect() };
        for p in pieces {
            let next = format!("{line}{p}");
            if !line.is_empty() && self.text_width(next.trim_end(), px, bold) > room {
                lines.push(line.trim_end().to_owned());
                line = p;
            } else {
                line = next;
            }
        }
        if !line.trim().is_empty() {
            lines.push(line.trim_end().to_owned());
        }
        lines
    }
    fn rect(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, color: Rgb, alpha: f32);
    fn round_rect(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, r: f32, color: Rgb, alpha: f32);
    fn line(&mut self, ax: f32, ay: f32, bx: f32, by: f32, thick: f32, color: Rgb, alpha: f32);
    fn circle(&mut self, cx: f32, cy: f32, r: f32, color: Rgb, alpha: f32);
    fn logo(&mut self, x: f32, y: f32, size: f32, alpha: f32);
    fn finish(self) -> Vec<[u8; 4]>;
}

fn blend_straight(dst: &mut [u8; 4], color: Rgb, alpha: f32) {
    let a = alpha.clamp(0.0, 1.0);
    if a <= 0.0 {
        return;
    }
    let da = f32::from(dst[3]) / 255.0;
    let oa = a + da * (1.0 - a);
    if oa <= 0.0 {
        return;
    }
    let ch = |d: u8, s: u8| {
        ((f32::from(s) * a + f32::from(d) * da * (1.0 - a)) / oa).round().clamp(0.0, 255.0) as u8
    };
    dst[0] = ch(dst[0], color.0);
    dst[1] = ch(dst[1], color.1);
    dst[2] = ch(dst[2], color.2);
    dst[3] = (oa * 255.0).round().clamp(0.0, 255.0) as u8;
}

/// Pure-Rust CPU renderer: square bevelled shapes and the overlay's hand-drawn bitmap font. No OS
/// drawing calls, except for the letters of scripts that font does not have.
struct RustCanvas {
    w: i32,
    h: i32,
    /// How solid the grounds are ([`Backend::card`]).
    glass: f32,
    px: Vec<[u8; 4]>,
}

impl RustCanvas {
    fn new(w: u32, h: u32) -> RustCanvas {
        RustCanvas { w: w as i32, h: h as i32, glass: 1.0, px: vec![[0; 4]; (w * h) as usize] }
    }
    fn put(&mut self, x: i32, y: i32, color: Rgb, alpha: f32) {
        if x < 0 || y < 0 || x >= self.w || y >= self.h || alpha <= 0.0 {
            return;
        }
        blend_straight(&mut self.px[(y * self.w + x) as usize], color, alpha);
    }
    #[allow(clippy::too_many_arguments)]
    fn sdf(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, color: Rgb, alpha: f32, d: impl Fn(f32, f32) -> f32) {
        for y in (y0.floor() as i32 - 1).max(0)..(y1.ceil() as i32 + 1).min(self.h) {
            for x in (x0.floor() as i32 - 1).max(0)..(x1.ceil() as i32 + 1).min(self.w) {
                let cov = (0.5 - d(x as f32 + 0.5, y as f32 + 0.5)).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.put(x, y, color, alpha * cov);
                }
            }
        }
    }
    fn mono_metrics(px: f32) -> (f32, f32) {
        let gh = (px * 1.12).max(7.0);
        let gw = (gh * 10.0 / 18.0).max(4.0);
        // Whole pixels, as the letters are placed: a text measures as wide as it is drawn.
        let adv = (gw + (px * 0.09).max(0.8)).round().max(1.0);
        (gw, adv)
    }
    /// `text` with the letters the hand-drawn font has: ASCII punctuation for the typographic marks, and
    /// Latin letters without their accents. Other scripts stay, and are drawn with a system font.
    fn plain(text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        for c in text.chars() {
            let ascii = match c {
                ' '..='~' => {
                    out.push(c);
                    continue;
                }
                '\u{2018}' | '\u{2019}' => "'",
                '\u{201C}' | '\u{201D}' | '\u{201E}' | '\u{AB}' | '\u{BB}' => "\"",
                '\u{BF}' | '\u{A1}' => "",
                '\u{B7}' | '\u{2022}' => "|",
                '\u{D7}' => "x",
                '\u{2010}'..='\u{2015}' => "-",
                '\u{2026}' => "...",
                '\u{2192}' => ">",
                '\u{A0}' | '\u{202F}' => " ",
                '\u{C0}'..='\u{C5}' | '\u{100}' | '\u{102}' | '\u{104}' => "A",
                '\u{E0}'..='\u{E5}' | '\u{101}' | '\u{103}' | '\u{105}' => "a",
                '\u{C7}' | '\u{106}' | '\u{10C}' => "C",
                '\u{E7}' | '\u{107}' | '\u{10D}' => "c",
                '\u{C8}'..='\u{CB}' | '\u{118}' | '\u{11A}' => "E",
                '\u{E8}'..='\u{EB}' | '\u{119}' | '\u{11B}' => "e",
                '\u{11E}' => "G",
                '\u{11F}' => "g",
                '\u{CC}'..='\u{CF}' | '\u{130}' => "I",
                '\u{EC}'..='\u{EF}' | '\u{131}' => "i",
                '\u{141}' => "L",
                '\u{142}' => "l",
                '\u{D1}' | '\u{143}' => "N",
                '\u{F1}' | '\u{144}' => "n",
                '\u{D2}'..='\u{D6}' | '\u{D8}' => "O",
                '\u{F2}'..='\u{F6}' | '\u{F8}' => "o",
                '\u{152}' => "OE",
                '\u{153}' => "oe",
                '\u{C6}' => "AE",
                '\u{E6}' => "ae",
                '\u{DF}' => "ss",
                '\u{15A}' | '\u{15E}' | '\u{160}' | '\u{218}' => "S",
                '\u{15B}' | '\u{15F}' | '\u{161}' | '\u{219}' => "s",
                '\u{D9}'..='\u{DC}' => "U",
                '\u{F9}'..='\u{FC}' => "u",
                '\u{179}' | '\u{17B}' | '\u{17D}' => "Z",
                '\u{17A}' | '\u{17C}' | '\u{17E}' => "z",
                _ => {
                    out.push(c);
                    continue;
                }
            };
            out.push_str(ascii);
        }
        out
    }
    /// A letter of the hand-drawn font, `w` by `h` pixels with its corner at `x`, `y`.
    #[allow(clippy::too_many_arguments)]
    fn bitmap_letter(&mut self, x: i32, y: i32, (w, h): (i32, i32), ch: char, color: Rgb, alpha: f32) {
        if ch == ' ' {
            return;
        }
        let mask = mothercore_gpu::overlay::bitmap_glyph(ch);
        for gy in 0..h {
            let sy = (((gy as f32 + 0.5) * 18.0 / h as f32) as usize).min(17);
            for gx in 0..w {
                let sx = (((gx as f32 + 0.5) * 10.0 / w as f32) as usize).min(9);
                if mask[sy][sx] {
                    self.put(x + gx, y + gy, color, alpha);
                }
            }
        }
    }
    /// The width of a chunky edge, in whole pixels.
    fn edge(u: f32, units: f32) -> f32 {
        (u * units).round().max(2.0)
    }
    /// The four sides of a square: the top and left in one colour, the bottom and right in the other.
    #[allow(clippy::too_many_arguments)]
    fn sides(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, t: f32, first: Rgb, second: Rgb) {
        let (x0, y0, x1, y1) = (x0.round(), y0.round(), x1.round(), y1.round());
        self.rect(x0, y1 - t, x1, y1, second, 1.0);
        self.rect(x1 - t, y0, x1, y1 - t, second, 1.0);
        self.rect(x0, y0, x1 - t, y0 + t, first, 1.0);
        self.rect(x0, y0 + t, x0 + t, y1 - t, first, 1.0);
    }
    /// A square panel with a bevelled edge, raised from the ground or sunk into it.
    #[allow(clippy::too_many_arguments)]
    fn block(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, t: f32, fill: Rgb, alpha: f32, raised: bool) {
        let (x0, y0, x1, y1) = (x0.round(), y0.round(), x1.round(), y1.round());
        self.rect(x0, y0, x1, y1, fill, alpha);
        let (first, second) = if raised { (BLOCK_LIGHT, BLOCK_DARK) } else { (BLOCK_DARK, BLOCK_BUTTON) };
        self.sides(x0, y0, x1, y1, t, first, second);
    }
}

impl Backend for RustCanvas {
    const SKIN: Skin = BLOCK_SKIN;
    /// With a hard shadow, one pixel off at the usual sizes.
    fn draw_head(&mut self, x: f32, mid: f32, text: &str, px: f32, color: Rgb, alpha: f32) {
        let off = (px / 13.0).floor().max(1.0);
        self.draw_text(x.round() + off, mid + off, text, px, true, (0, 0, 0), 0.85 * alpha);
        self.draw_text(x.round(), mid, text, px, true, color, alpha);
    }
    fn card(&mut self, l: &CardLayout, alpha: f32) {
        self.glass = alpha;
        let (x0, y0, x1, y1) = (l.x(0.0).round(), l.y(0.0).round(), l.x(REF_W).round(), l.y(REF_H).round());
        let t = Self::edge(l.k, 2.0);
        self.sides(x0 - t, y0 - t, x1 + t, y1 + t, t, (0, 0, 0), (0, 0, 0));
        self.block(x0, y0, x1, y1, Self::edge(l.k, 3.0), BLOCK_CARD, alpha, true);
    }
    fn help_ground(&mut self, l: &CardLayout) {
        self.block(l.x(834.0), l.y(70.0), l.x(1144.0), l.y(841.0), Self::edge(l.k, 2.0), BLOCK_SLOT, self.glass, false);
    }
    fn rule(&mut self, x0: f32, x1: f32, y: f32, u: f32, _alpha: f32) {
        let (y, t) = (y.round(), u.round().max(1.0));
        self.rect(x0.round(), y - t, x1.round(), y, BLOCK_DARK, 1.0);
        self.rect(x0.round(), y, x1.round(), y + t, BLOCK_LIGHT, 0.75);
    }
    fn title_rule(&mut self, x0: f32, x1: f32, y: f32, u: f32) {
        let y = y.round();
        self.rect(x0.round(), y, x1.round(), y + Self::edge(u, 2.0), BLOCK_GREEN, 1.0);
    }
    fn badge(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, u: f32, _color: Rgb) {
        self.block(x0, y0, x1, y1, Self::edge(u, 2.0), BLOCK_SLOT, self.glass, false);
    }
    fn tab(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, dot: f32, u: f32, active: bool) {
        self.block(x0, y0, x1, y1, Self::edge(u, 2.0), if active { BLOCK_GREEN } else { BLOCK_BUTTON }, self.glass.max(0.85), true);
        let (half, mid) = ((u * 3.0).round(), ((y0 + y1) * 0.5).round());
        let dot = dot.round();
        self.rect(dot - half, mid - half, dot + half, mid + half, if active { BLOCK_LIME } else { BLOCK_DARK }, 1.0);
    }
    fn row(&mut self, l: &CardLayout, y0: f32, y1: f32, picked: bool) {
        let t = Self::edge(l.k, 2.0);
        self.block(l.x(208.0), y0, l.x(820.0), y1, t, BLOCK_SLOT, self.glass, false);
        if picked {
            self.rect(l.x(208.0).round(), y0.round(), l.x(820.0).round(), y1.round(), BLOCK_GREEN, 0.35);
            self.sides(l.x(208.0), y0, l.x(820.0), y1, t, BLOCK_LIME, BLOCK_LIME);
        }
    }
    fn mark(&mut self, x: f32, mid: f32, u: f32) {
        let (half, x, mid) = ((u * 2.5).round().max(2.0), x.round(), mid.round());
        self.rect(x - half, mid - half, x + half, mid + half, Self::SKIN.note, 1.0);
    }
    fn switch(&mut self, x0: f32, mid: f32, u: f32, on: bool) {
        let (w, h, t) = (u * 42.0, u * 20.0, Self::edge(u, 2.0));
        let (y0, y1) = (mid - h * 0.5, mid + h * 0.5);
        self.block(x0, y0, x0 + w, y1, t, if on { BLOCK_GREEN } else { (0x4C, 0x4C, 0x4C) }, 1.0, false);
        let knob = if on { x0 + w - h } else { x0 };
        self.block(knob, y0, knob + h, y1, t, (0xC6, 0xC6, 0xC6), 1.0, true);
        self.sides(knob, y0, knob + h, y1, t, (0xFF, 0xFF, 0xFF), (0x55, 0x55, 0x55));
    }
    fn arrow(&mut self, x: f32, mid: f32, h: f32, right: bool, color: Rgb) {
        let p = (h / 7.0).round().max(1.0);
        let (x, mid) = (x.round() - p * 2.0, mid.round());
        for n in 0..4 {
            let half = p * (if right { 3 - n } else { n }) as f32 + p * 0.5;
            let x = x + p * n as f32;
            self.rect(x, (mid - half).round(), x + p, (mid + half).round(), color, 1.0);
        }
    }
    fn thumb(&mut self, x0: f32, y0: f32, x1: f32, y1: f32) {
        self.rect(x0.round(), y0.round(), x1.round(), y1.round(), BLOCK_GREEN, 1.0);
    }
    fn cursor(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, u: f32) {
        self.rect(x0.round(), y0.round(), x1.round(), y1.round(), BLOCK_GREEN, 0.45);
        self.sides(x0, y0, x1, y1, Self::edge(u, 2.0), BLOCK_LIME, BLOCK_LIME);
    }
    fn dialog(&mut self, l: &CardLayout, x0: f32, y0: f32, x1: f32, y1: f32) {
        self.rect(l.x(0.0).round(), l.y(0.0).round(), l.x(REF_W).round(), l.y(REF_H).round(), (0, 0, 0), 0.7);
        let t = Self::edge(l.k, 2.0);
        self.sides(x0.round() - t, y0.round() - t, x1.round() + t, y1.round() + t, t, (0, 0, 0), (0, 0, 0));
        self.block(x0, y0, x1, y1, Self::edge(l.k, 3.0), BLOCK_CARD, 1.0, true);
    }
    fn text_width(&mut self, text: &str, px: f32, _bold: bool) -> f32 {
        let (_, adv) = Self::mono_metrics(px);
        mothercore_core::i18n::display_width(&Self::plain(text)) as f32 * adv
    }
    /// (Always in the font's one weight: a letter smeared bold is hard to read at these sizes.)
    fn draw_text(&mut self, x: f32, mid: f32, text: &str, px: f32, _bold: bool, color: Rgb, alpha: f32) {
        let (gw, adv) = Self::mono_metrics(px);
        let gh = (px * 1.12).max(7.0);
        let gh_i = gh.ceil() as i32;
        // At least a pixel between two letters.
        let gw_i = (gw.ceil() as i32).min(adv as i32 - 1);
        let y0 = (mid - gh * 0.5).round() as i32;
        let mut cx = x.round() as i32;
        for ch in Self::plain(text).chars() {
            let cell = adv as i32 * mothercore_core::i18n::char_width(ch) as i32;
            if ch.is_ascii() {
                self.bitmap_letter(cx, y0, (gw_i, gh_i), ch, color, alpha);
            } else {
                // A cell with room for every font's line, set so that both kinds stand on one line.
                let (h, up) = ((gh * 1.6).round() as i32, (gh * 0.44).round() as i32);
                let traditional = mothercore_core::i18n::language() == "zh-TW";
                match mothercore_gpu::overlay::system_glyph(ch, cell as u32, h as u32, (gh * 1.08).round() as u32, traditional) {
                    Some(mask) => {
                        for (i, &a) in mask.iter().enumerate().filter(|(_, a)| **a > 0) {
                            let (gx, gy) = (i as i32 % cell, i as i32 / cell);
                            self.put(cx + gx, y0 - up + gy, color, alpha * f32::from(a) / 255.0);
                        }
                    }
                    None => self.bitmap_letter(cx, y0, (gw_i, gh_i), '?', color, alpha),
                }
            }
            cx += cell;
        }
    }
    fn rect(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, color: Rgb, alpha: f32) {
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        for y in (y0.floor() as i32).max(0)..(y1.ceil() as i32).min(self.h) {
            let cy = (y1.min(y as f32 + 1.0) - y0.max(y as f32)).clamp(0.0, 1.0);
            for x in (x0.floor() as i32).max(0)..(x1.ceil() as i32).min(self.w) {
                let cx = (x1.min(x as f32 + 1.0) - x0.max(x as f32)).clamp(0.0, 1.0);
                self.put(x, y, color, alpha * cx * cy);
            }
        }
    }
    fn round_rect(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, r: f32, color: Rgb, alpha: f32) {
        let r = r.min((x1 - x0) * 0.5).min((y1 - y0) * 0.5).max(0.0);
        let (cx, cy) = ((x0 + x1) * 0.5, (y0 + y1) * 0.5);
        let (hx, hy) = ((x1 - x0) * 0.5 - r, (y1 - y0) * 0.5 - r);
        self.sdf(x0, y0, x1, y1, color, alpha, |px, py| {
            let dx = (px - cx).abs() - hx;
            let dy = (py - cy).abs() - hy;
            (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt() + dx.max(dy).min(0.0) - r
        });
    }
    fn line(&mut self, ax: f32, ay: f32, bx: f32, by: f32, thick: f32, color: Rgb, alpha: f32) {
        let (dx, dy) = (bx - ax, by - ay);
        let len2 = (dx * dx + dy * dy).max(1e-6);
        let r = thick * 0.5;
        self.sdf(
            ax.min(bx) - r,
            ay.min(by) - r,
            ax.max(bx) + r,
            ay.max(by) + r,
            color,
            alpha,
            |px, py| {
                let s = (((px - ax) * dx + (py - ay) * dy) / len2).clamp(0.0, 1.0);
                ((px - ax - s * dx).powi(2) + (py - ay - s * dy).powi(2)).sqrt() - r
            },
        );
    }
    fn circle(&mut self, cx: f32, cy: f32, r: f32, color: Rgb, alpha: f32) {
        self.sdf(cx - r, cy - r, cx + r, cy + r, color, alpha, |px, py| {
            ((px - cx).powi(2) + (py - cy).powi(2)).sqrt() - r
        });
    }
    fn logo(&mut self, x: f32, y: f32, size: f32, alpha: f32) {
        let sz = size.round().max(1.0) as i32;
        let (x0, y0) = (x.round() as i32, y.round() as i32);
        for dy in 0..sz {
            let py = y0 + dy;
            if py < 0 || py >= self.h {
                continue;
            }
            let sy = (((dy as f32 + 0.5) * 64.0 / sz as f32) as usize).min(63);
            for dx in 0..sz {
                let px = x0 + dx;
                if px < 0 || px >= self.w {
                    continue;
                }
                let sx = (((dx as f32 + 0.5) * 64.0 / sz as f32) as usize).min(63);
                let si = (sy * 64 + sx) * 4;
                let a = f32::from(LOGO_64[si + 3]) / 255.0 * alpha;
                if a > 0.0 {
                    let col = (LOGO_64[si], LOGO_64[si + 1], LOGO_64[si + 2]);
                    self.put(px, py, col, a);
                }
            }
        }
    }
    fn finish(self) -> Vec<[u8; 4]> {
        self.px
    }
}

struct GdiBackend {
    c: Canvas,
}

impl GdiBackend {
    fn new(w: u32, h: u32, chinese: bool) -> Option<GdiBackend> {
        let mut c = Canvas::new(w, h, chinese)?;
        c.px().fill(0);
        Some(GdiBackend { c })
    }
    fn font(px: f32, bold: bool) -> Font {
        ("Consolas", px.round().max(7.0) as u32, if bold { 700 } else { 400 })
    }
}

impl Backend for GdiBackend {
    const SKIN: Skin = CLASSIC_SKIN;
    fn text_width(&mut self, text: &str, px: f32, bold: bool) -> f32 {
        self.c.width(text, Self::font(px, bold))
    }
    fn draw_text(&mut self, x: f32, mid: f32, text: &str, px: f32, bold: bool, color: Rgb, alpha: f32) {
        if alpha <= 0.04 {
            return;
        }
        let f = Self::font(px, bold);
        self.c.text(x, mid, text, f, color);
    }
    fn rect(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, color: Rgb, alpha: f32) {
        self.c.rect(x0, y0, x1, y1, color, alpha, alpha >= 0.99);
    }
    fn round_rect(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, r: f32, color: Rgb, alpha: f32) {
        self.c.round_rect(x0, y0, x1, y1, r, color, alpha, alpha >= 0.99);
    }
    fn line(&mut self, ax: f32, ay: f32, bx: f32, by: f32, thick: f32, color: Rgb, alpha: f32) {
        if alpha <= 0.04 {
            return;
        }
        self.c.line((ax, ay), (bx, by), thick, color, alpha);
    }
    fn circle(&mut self, cx: f32, cy: f32, r: f32, color: Rgb, alpha: f32) {
        if alpha <= 0.04 {
            return;
        }
        self.c.disc(cx, cy, r, color);
    }
    fn logo(&mut self, x: f32, y: f32, size: f32, alpha: f32) {
        let sz = size.round().max(1.0) as i32;
        let (x0, y0) = (x.round() as i32, y.round() as i32);
        let (w, h) = (self.c.w, self.c.h);
        let out = self.c.px();
        for dy in 0..sz {
            let py = y0 + dy;
            if py < 0 || py >= h {
                continue;
            }
            let sy = (((dy as f32 + 0.5) * 64.0 / sz as f32) as usize).min(63);
            for dx in 0..sz {
                let px = x0 + dx;
                if px < 0 || px >= w {
                    continue;
                }
                let sx = (((dx as f32 + 0.5) * 64.0 / sz as f32) as usize).min(63);
                let si = (sy * 64 + sx) * 4;
                let sa = f32::from(LOGO_64[si + 3]) / 255.0 * alpha;
                if sa <= 0.0 {
                    continue;
                }
                let di = ((py * w + px) * 4) as usize;
                let inv = 1.0 - sa;
                out[di] = (f32::from(LOGO_64[si + 2]) * sa + f32::from(out[di]) * inv).round().min(255.0) as u8;
                out[di + 1] = (f32::from(LOGO_64[si + 1]) * sa + f32::from(out[di + 1]) * inv).round().min(255.0) as u8;
                out[di + 2] = (f32::from(LOGO_64[si]) * sa + f32::from(out[di + 2]) * inv).round().min(255.0) as u8;
                let old = f32::from(out[di + 3]);
                out[di + 3] = (255.0 * sa + old * inv).round().min(255.0) as u8;
            }
        }
    }
    fn finish(self) -> Vec<[u8; 4]> {
        self.c.finish_rgba()
    }
}

/// The room for a tab's name in the navigation.
const NAV_ROOM: f32 = 160.0;

/// The size the navigation's names are painted at, the same for all: 13, or the largest down to 11 every
/// one of them fits at.
fn nav_size<B: Backend>(b: &mut B, l: &CardLayout, names: &[String]) -> f32 {
    let fits = |b: &mut B, size: f32| names.iter().all(|n| b.text_width(n, l.px(size), true) <= l.s(NAV_ROOM));
    [13.0, 12.5, 12.0, 11.5].into_iter().find(|&size| fits(b, size)).unwrap_or(11.0)
}

/// The least space between a row's name and its value.
const ROW_GAP: f32 = 16.0;

/// A row's name and value as painted between `x0` and `x1`: their size and both texts. They are whole
/// at 13, or at the largest size below it that has room for both; only where none has is the value cut
/// short, then the name.
fn row_texts<B: Backend>(b: &mut B, l: &CardLayout, label: &str, value: &str, x0: f32, x1: f32) -> (f32, String, String) {
    let room = x1 - x0 - l.s(ROW_GAP);
    let mut size = 13.0;
    loop {
        let px = l.px(size);
        let name = b.text_width(label, px, false);
        if name + b.text_width(value, px, true) <= room {
            return (px, label.to_owned(), value.to_owned());
        }
        if (size - 0.5) * l.text < 10.5 {
            let value = b.fitted(value, px, true, (room - name).max(room * 0.45));
            let left = room - b.text_width(&value, px, true);
            return (px, b.fitted(label, px, false, left), value);
        }
        size -= 0.5;
    }
}

/// The help column's title: its size and its lines, one at 18 or at most two at the largest size they fit at.
fn title_lines<B: Backend>(b: &mut B, l: &CardLayout, title: &str, room: f32) -> (f32, Vec<String>) {
    let mut size = 18.0;
    loop {
        let mut lines = b.wrap(title, l.px(size), true, room);
        let fits = lines.len() <= 2 && lines.iter().all(|line| b.text_width(line, l.px(size), true) <= room);
        if fits || size <= 13.0 {
            if !fits {
                let rest = lines.split_off(lines.len().min(1)).join(" ");
                lines.push(rest);
                lines = lines.iter().map(|line| b.fitted(line, l.px(size), true, room)).collect();
            }
            return (size, lines);
        }
        size -= 1.0;
    }
}

/// The options shown of a list with these heights in `room`: from the first, or from as far down as
/// `focus` (the option in use, or the one the cursor is on) and the one after it need.
fn options_shown(heights: &[f32], focus: usize, room: f32) -> std::ops::Range<usize> {
    let last = (focus + 1).min(heights.len().saturating_sub(1));
    let mut from = 0;
    while from < focus && heights[from..=last].iter().sum::<f32>() > room {
        from += 1;
    }
    let mut to = from;
    let mut used = 0.0;
    while to < heights.len() && (to == from || used + heights[to] <= room) {
        used += heights[to];
        to += 1;
    }
    from..to
}

/// The shared scene of both `new` (GDI) and `modern` (pure-Rust): 60% screen-centered
/// card, 6-section left nav, monospace rows, badges, help column and reset dialog.
fn draw_card<B: Backend>(v: &View, w: u32, h: u32, b: &mut B) {
    let l = CardLayout::of(w, h, v.text);
    let skin = B::SKIN;
    b.card(&l, (0.94 - f32::from(v.see) / 100.0 * 0.55).clamp(0.35, 0.95));
    b.help_ground(&l);

    // Header: logo, title, subtitle, playtime and status badges.
    b.logo(l.x(18.0), l.y(12.0), l.s(34.0), 1.0);
    let mut entries: Vec<(&str, Rgb)> = vec![
        (&v.badge_profile, skin.accent),
        (&v.badge_gate, if v.badge_gate_ok { skin.good } else { skin.warn }),
        (&v.badge_overlay, skin.accent),
        (&v.badge_style, skin.accent),
    ];
    if let Some(next) = &v.badge_next {
        entries.push((next.as_str(), skin.warn));
    }
    let gap = l.s(5.0);
    let badge_h = l.s(22.0);
    let widths: Vec<f32> = entries.iter().map(|(t, _)| b.text_width(t, l.px(11.0), true) + l.s(16.0)).collect();
    let total = widths.iter().sum::<f32>() + gap * (entries.len() as f32 - 1.0);
    let title_room = (l.x(REF_W - 18.0) - total - l.s(18.0) - l.x(60.0)).max(l.s(180.0));
    let title_shown = b.fitted("MOTHERCORE // CONTROL CENTER", l.px(20.0), true, title_room);
    b.draw_head(l.x(60.0), l.y(27.0), &title_shown, l.px(20.0), skin.text, 1.0);
    b.draw_text(l.x(60.0), l.y(48.0), "F10 / IN-GAME SETTINGS / SHARED SETTINGS.INI", l.px(11.5), false, skin.dim, 0.95);
    if let Some(pt) = &v.playtime {
        b.text_right(l.x(REF_W - 18.0), l.y(49.0), pt, l.px(11.5), false, skin.accent, 0.95);
    }
    let mut bx = l.x(REF_W - 18.0) - total;
    let by = l.y(13.0);
    for ((text, col), wd) in entries.iter().zip(widths) {
        b.badge(bx, by, bx + wd, by + badge_h, l.k, *col);
        let shown = b.fitted(text, l.px(11.0), true, wd - l.s(10.0));
        b.draw_head(bx + l.s(8.0), by + badge_h * 0.5, &shown, l.px(11.0), *col, 1.0);
        bx += wd + gap;
    }
    b.rule(l.x(18.0), l.x(REF_W - 18.0), l.y(62.0), l.k, 0.9);

    // Left 6-section navigation.
    let nav_x0 = l.x(12.0);
    let nav_x1 = l.x(202.0);
    let nav_h = l.s(34.0);
    let mut ny = l.y(72.0);
    let names: Vec<String> = v.tabs.iter().map(|name| upper(name, v.chinese)).collect();
    let nav_px = l.px(nav_size(b, &l, &names));
    for (i, label) in names.iter().enumerate() {
        let active = i == v.tab;
        let y0 = ny;
        let y1 = y0 + nav_h;
        b.tab(nav_x0, y0, nav_x1, y1, l.x(26.0), l.k, active);
        let shown = b.fitted(label, nav_px, true, l.s(NAV_ROOM));
        b.draw_head(l.x(36.0), y0 + nav_h * 0.5, &shown, nav_px, if active { skin.text } else { skin.tab }, if active { 1.0 } else { 0.88 });
        ny = y1 + l.s(4.0);
    }

    // Main scrolling row list.
    let (lx0, lx1) = (l.x(208.0), l.x(820.0));
    let top = LIST_TOP;
    let bottom = LIST_BOTTOM;
    let scroll = v.layout.scroll;
    let ys = &v.layout.bounds;
    let content_end = ys.last().map_or(top, |&(_, end)| end);
    let yes_no = (t("menu.choice.on"), t("menu.choice.off"));
    let mut counter = (0usize, 0usize);
    for (i, (line, &(y0, y1))) in v.lines.iter().zip(ys).enumerate() {
        if matches!(line, Line::Row { .. }) {
            counter.1 += 1;
            if i == v.picked {
                counter.0 = counter.1;
            }
        }
        let (y0, y1) = (y0 - scroll, y1 - scroll);
        if y0 < top - 0.5 || y1 > bottom + 0.5 {
            continue;
        }
        if matches!(line, Line::Heading(_)) && ys.get(i + 1).is_some_and(|&(_, next)| next - scroll > bottom + 0.5) {
            continue;
        }
        match line {
            Line::Heading(title) => {
                let shown = b.fitted(title, l.px(12.0), true, lx1 - lx0);
                b.draw_head(l.x(214.0), l.y(y0 + HEAD_H * 0.5), &shown, l.px(12.0), skin.accent, 0.95);
                b.rule(lx0, lx1, l.y(y0 + HEAD_H - 2.0), l.k, 0.65);
            }
            Line::Row { label, value, values, control, dim, pending } => {
                let picked = i == v.picked;
                let row_top = l.y(y0 + 1.0);
                let row_bot = l.y(y1 - 3.0);
                let mid = (row_top + row_bot) * 0.5;
                let ink = if picked { skin.text } else if *dim { skin.dim } else { skin.soft };
                let value_ink = if picked { skin.chosen } else { ink };
                b.row(&l, row_top, row_bot, picked);
                if *pending {
                    b.mark(l.x(219.0), mid, l.k);
                }
                let label_x = l.x(if *pending { 226.0 } else { 216.0 });
                match control {
                    Control::Switch(on) => {
                        b.switch(l.x(756.0), mid, l.k, *on);
                        let word = if *on { yes_no.0 } else { yes_no.1 };
                        b.head_right(l.x(746.0), mid, word, l.px(11.0), value_ink, 0.95);
                        let room = (l.x(746.0) - label_x - l.s(48.0)).max(l.s(80.0));
                        let shown = b.fitted(label, l.px(13.0), false, room);
                        b.draw_text(label_x, mid, &shown, l.px(13.0), false, ink, 1.0);
                    }
                    Control::Choice => {
                        let many = values.len() > 1;
                        let count = values.iter().position(|x| x == value).filter(|_| many).map(|idx| format!("{} / {}", idx + 1, values.len()));
                        // The value ends before the count, or before the arrows when it is none of the list.
                        let mut value_end = l.x(if many { 756.0 } else { 798.0 });
                        if let Some(count) = &count {
                            let cw = b.text_width(count, l.px(11.0), true);
                            b.text_right(l.x(762.0), mid, count, l.px(11.0), true, ink, 0.78);
                            value_end = l.x(762.0) - cw - l.s(12.0);
                        }
                        let (px, name, shown) = row_texts(b, &l, label, value, label_x, value_end);
                        b.draw_text(label_x, mid, &name, px, false, ink, 1.0);
                        b.head_right(value_end, mid, &shown, px, value_ink, 1.0);
                        if many {
                            let ch = l.s(10.5);
                            b.arrow(l.x(772.0), mid, ch, false, ink);
                            b.arrow(l.x(796.0), mid, ch, true, ink);
                        }
                    }
                }
            }
        }
    }
    if counter.0 > 0 {
        let here = counter.0.to_string();
        let rest = format!("  /  {}", counter.1);
        let f = l.px(11.5);
        b.draw_head(l.x(212.0), l.y(836.0), &here, f, skin.text, 0.95);
        let hw = b.text_width(&here, f, true);
        b.draw_text(l.x(212.0) + hw, l.y(836.0), &rest, f, false, skin.dim, 0.95);
    }
    let total = content_end - top;
    if total > bottom - top + 0.5 {
        let sx = l.x(824.0);
        let sw = l.s(4.0);
        let shown = (bottom - top) / total;
        let t0 = top + (bottom - top) * (scroll / total);
        let t1 = (t0 + (bottom - top) * shown).min(bottom);
        b.thumb(sx, l.y(t0), sx + sw, l.y(t1));
    }

    // Right help / inspector column.
    let (hx0, hx1) = (l.x(846.0), l.x(1134.0));
    let mut hy = 80.0f32;
    let (title_size, title) = title_lines(b, &l, &v.help_title, hx1 - hx0);
    for (n, line) in title.iter().enumerate() {
        if n > 0 {
            hy += title_size * v.text * 1.25;
        }
        b.draw_head(hx0, l.y(hy + 8.0), line, l.px(title_size), skin.text, 1.0);
    }
    hy += 30.0;
    b.title_rule(hx0, hx1, l.y(hy), l.k);
    hy += 14.0;
    // (The steps between lines are in the card's own units, as `hy` is.)
    let help_px = l.px(12.5);
    let help_step = 12.5 * v.text * 1.45;
    for line in b.wrap(&v.help_text, help_px, false, hx1 - hx0) {
        if hy > 648.0 {
            break;
        }
        b.draw_text(hx0, l.y(hy), &line, help_px, false, skin.soft, 0.96);
        hy += help_step;
    }
    let note_px = l.px(12.0);
    let note_step = 12.0 * v.text * 1.45;
    let mut notes: Vec<(String, Rgb, bool)> = Vec::new();
    for note in &v.notes {
        let (warn, plain) = note.split_once('\t').unwrap_or((note.as_str(), ""));
        let warn_col = if warn.to_ascii_lowercase().contains("non-parity") { skin.warn } else { skin.note };
        for (part, ink, bold) in [(warn, warn_col, true), (plain, skin.soft, false)] {
            notes.extend(b.wrap(part, note_px, bold, hx1 - hx0).into_iter().map(|line| (line, ink, bold)));
        }
    }
    if v.options.len() > 1 {
        hy += 10.0;
        b.draw_head(hx0, l.y(hy), &v.words.options, l.px(12.0), skin.accent, 0.95);
        let head = hy;
        hy += 24.0;
        let option_px = l.px(12.5);
        let more = 12.5 * v.text * 1.3;
        let room = hx1 - hx0 - l.s(8.0);
        let texts: Vec<Vec<String>> = v
            .options
            .iter()
            .map(|(option, current)| b.wrap(option, option_px, *current, room).iter().map(|line| b.fitted(line, option_px, *current, room)).collect())
            .collect();
        let heights: Vec<f32> = texts.iter().map(|lines| 26.0 + more * lines.len().saturating_sub(1) as f32).collect();
        // The notes under the list keep their place; a list too long for the rest says which part is shown.
        let end = if notes.is_empty() { 836.0 } else { 816.0 - note_step * (notes.len() - 1) as f32 };
        let focus = v.choosing.or_else(|| v.options.iter().position(|o| o.1)).unwrap_or(0).min(texts.len() - 1);
        let shown = options_shown(&heights, focus, end - hy);
        if shown.len() < texts.len() {
            let range = format!("{}-{} / {}", shown.start + 1, shown.end, texts.len());
            b.text_right(hx1, l.y(head), &range, l.px(11.5), false, skin.dim, 0.95);
            let (top, all) = (hy - 12.0, heights.iter().sum::<f32>());
            let span = heights[shown.clone()].iter().sum::<f32>();
            let from = top + span * heights[..shown.start].iter().sum::<f32>() / all;
            b.thumb(l.x(1138.0), l.y(from), l.x(1141.0), l.y(from + span * span / all));
        }
        for n in shown {
            let current = v.options[n].1;
            if v.choosing == Some(n) {
                let low = hy + heights[n] - 14.0;
                b.cursor(hx0 - l.s(4.0), l.y(hy - 12.0), hx1, l.y(low), l.k);
            }
            for (i, line) in texts[n].iter().enumerate() {
                let y = l.y(hy + more * i as f32);
                b.draw_text(hx0 + l.s(4.0), y, line, option_px, current, if current { skin.accent } else { skin.soft }, if current { 1.0 } else { 0.86 });
            }
            hy += heights[n];
        }
    }
    if !notes.is_empty() {
        hy += 8.0;
        for (line, ink, bold) in &notes {
            if hy > 824.5 {
                break;
            }
            b.draw_text(hx0, l.y(hy), line, note_px, *bold, *ink, 0.96);
            hy += note_step;
        }
    }

    // Footer: note and compact key hints.
    b.rule(l.x(18.0), l.x(REF_W - 18.0), l.y(848.0), l.k, 0.75);
    if let Some(note) = &v.foot_note {
        let shown = b.fitted(note, l.px(11.5), true, l.s(520.0));
        b.draw_head(l.x(20.0), l.y(867.0), &shown, l.px(11.5), skin.note, 0.96);
    }
    let mut hints = Vec::new();
    for key in ['T', 'A', 'B', 'Y'] {
        if let Some((word, _)) = v.words.buttons.iter().find(|(_, k)| *k == key) {
            hints.push(format!("{key} {}", word.to_uppercase()));
        }
    }
    let hint_text = hints.join("   ");
    b.text_right(l.x(REF_W - 18.0), l.y(867.0), &hint_text, l.px(11.0), false, skin.dim, 0.92);

    // Reset confirmation dialog over the card.
    if v.ask_reset {
        let (dx0, dy0, dx1, dy1) = (l.x(292.0), l.y(262.0), l.x(860.0), l.y(618.0));
        b.dialog(&l, dx0, dy0, dx1, dy1);
        let cx = l.x(334.0);
        let mut ty = 302.0;
        for line in b.wrap(&v.words.reset_title, l.px(28.0), true, dx1 - dx0 - l.s(84.0)) {
            b.draw_head(cx, l.y(ty), &line, l.px(28.0), skin.text, 1.0);
            ty += 36.0;
        }
        b.title_rule(cx, l.x(818.0), l.y(ty), l.k * 1.25);
        ty += 24.0;
        for line in b.wrap(&v.words.reset_text, l.px(13.0), false, dx1 - dx0 - l.s(84.0)) {
            if ty > 540.0 {
                break;
            }
            b.draw_text(cx, l.y(ty), &line, l.px(13.0), false, skin.soft, 0.96);
            ty += 21.0;
        }
        b.text_right(l.x(818.0), l.y(574.0), "A / ENTER  YES     B / ESC  NO", l.px(12.0), true, skin.accent, 1.0);
    }
}

/// Upgraded `new` renderer (GDI): the shared scene painted into the GDI DIB canvas.
fn paint_gdi(v: &View, w: u32, h: u32) -> Option<(u32, u32, Vec<[u8; 4]>)> {
    if w < 64 || h < 36 {
        return None;
    }
    let mut b = GdiBackend::new(w, h, v.chinese)?;
    draw_card(v, w, h, &mut b);
    Some((w, h, b.finish()))
}

/// Pure-Rust `modern` renderer: the same shared scene, no GDI.
fn paint_rust(v: &View, w: u32, h: u32) -> Option<(u32, u32, Vec<[u8; 4]>)> {
    if w < 64 || h < 36 {
        return None;
    }
    let mut b = RustCanvas::new(w, h);
    draw_card(v, w, h, &mut b);
    Some((w, h, b.finish()))
}

/// Compatibility wrapper for the picture tests (`new` rendering).
#[allow(dead_code)]
fn paint(v: &View, w: u32, h: u32) -> Option<(u32, u32, Vec<[u8; 4]>)> {
    paint_gdi(v, w, h)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    #[test]
    fn untested_tabs() {
        assert_eq!(untested_tab("shadow_soft_shadows"), 1);
        assert_eq!(untested_tab("rt_local_shadows"), 1);
        assert_eq!(untested_tab("water_quality"), 3);
        assert_eq!(untested_tab("texture_distance_hd_models"), 2);
        assert_eq!(untested_tab("object_detail_distance"), 2);
        assert_eq!(untested_tab("lighting_quality"), 0);
    }

    // The input store initializes once per process. Run the named test again
    // with its own controls file and known environment defaults.
    pub(in crate::settings) fn with_controls(ini: &[u8], check: impl FnOnce(&mut State, &std::path::Path)) {
        const CHILD: &str = "MOTHERCORE_TEST_F10_CONTROLS_CHILD";
        let thread = std::thread::current();
        let test = thread.name().expect("named test");
        let name = test.rsplit("::").next().unwrap();
        let scratch = |pid| std::env::temp_dir().join(format!("mothercore-{name}-{pid}"));
        if std::env::var_os(CHILD).is_none() {
            let dir = scratch(std::process::id());
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join("controls.ini");
            std::fs::write(&path, ini).unwrap();
            let result = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", test, "--nocapture"])
                .env(CHILD, std::process::id().to_string())
                .env("MOTHERCORE_CONTROLS_INI", &path)
                .env("MOTHERCORE_MOUSE_SENS", "0.75")
                .env("MOTHERCORE_MOUSE_INVERT_Y", "1")
                .env("MOTHERCORE_WHEEL_SCROLL_INVERT", "1")
                .env("MOTHERCORE_VEHICLE_AUTO_CENTER", "0")
                .output().unwrap();
            let _ = std::fs::remove_dir_all(dir);
            assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
            assert!(String::from_utf8_lossy(&result.stdout).contains("1 passed"));
            return;
        }
        let parent: u32 = std::env::var(CHILD).unwrap().parse().unwrap();
        let path = scratch(parent).join("controls.ini");
        assert_eq!(mouse::controls_path(), path);
        let mut s = State {
            path: path.with_extension("settings.ini"),
            file: super::super::file::File::parse(""),
            opts: Vec::new(), menu: menu::Menu::default(), manager: None, live: false, applied: false,
        };
        check(&mut s, &path);
    }

    #[test]
    fn f10_controls_survive_a_key_rebind() {
        use super::super::extra::{STARTS, selection, start};
        let untouched = "; Caméra\r\nfocus = F\r\n";
        let ini = format!("{untouched}profile = custom\r\njump = E\r\nsensitivity = 1.48\r\ninvert_y = off\r\nwheel_invert = off\r\nvehicle_auto_center = on\r\n");
        let mut bytes = vec![0xff, 0xfe];
        bytes.extend(ini.encode_utf16().flat_map(u16::to_le_bytes));
        with_controls(&bytes, |s, path| {
            let sens = start("sensitivity").unwrap();
            let before = selection(s, sens);
            assert_eq!(before.custom, Some(1.48));
            assert_eq!(STARTS[sens].values[before.index].0, "1.5");
            assert!(!before.selected(before.index));
            set_to(s, Item::Start(sens), before.index);
            assert_eq!(mouse::look_sensitivity(), 1.5);
            assert!(selection(s, sens).selected(before.index));
            let one = STARTS[sens].values.iter().position(|&(v, _)| v == "1").unwrap();
            set_to(s, Item::Start(sens), one);
            assert_eq!(mouse::look_sensitivity(), 1.0);
            assert!(selection(s, sens).selected(one));
            // The first F10 save converts the UTF-16 fixture to UTF-8.
            assert!(std::fs::read_to_string(path).unwrap().starts_with(untouched));
            for key in ["invert_y", "wheel_invert", "vehicle_auto_center"] {
                assert!(selection(s, start(key).unwrap()).selected(0), "{key} from controls.ini");
            }
            for (key, value) in [("sensitivity", "2"), ("invert_y", "1"), ("wheel_invert", "1"), ("vehicle_auto_center", "auto")] {
                let i = start(key).unwrap();
                let choice = STARTS[i].values.iter().position(|&(v, _)| v == value).unwrap();
                set_to(s, Item::Start(i), choice);
                assert!(selection(s, i).selected(choice), "{key}");
            }
            let after = std::fs::read_to_string(path).unwrap();
            assert!(after.starts_with(untouched));
            for line in ["sensitivity = 2.00", "invert_y = 1", "wheel_invert = 1", "vehicle_auto_center = auto"] {
                assert!(after.lines().any(|l| l == line), "{line} missing from {after}");
            }
        });
    }

    #[test]
    fn f10_reads_effective_values_and_updates_the_first_key_after_a_bom() {
        use super::super::extra::{STARTS, selection, start};
        let ini = "\u{FEFF}sensitivity = 2\r\nprofile = custom\r\ninvert_y = 1\r\nINVERT_Y = 0\r\nwheel_invert = 0\r\nwheel_invert =\r\n";
        with_controls(ini.as_bytes(), |s, path| {
            for (key, value) in [("sensitivity", "2"), ("invert_y", "0"), ("wheel_invert", "0"), ("vehicle_auto_center", "0")] {
                let i = start(key).unwrap();
                let choice = STARTS[i].values.iter().position(|&(v, _)| v == value).unwrap();
                assert!(selection(s, i).selected(choice), "{key}");
            }
            let i = start("sensitivity").unwrap();
            let choice = STARTS[i].values.iter().position(|&(v, _)| v == "3").unwrap();
            set_to(s, Item::Start(i), choice);
            let saved = std::fs::read_to_string(path).unwrap();
            assert_eq!(saved.lines().next(), Some("\u{FEFF}sensitivity = 3.00"));
            assert_eq!(saved.matches("sensitivity =").count(), 1);
        });
    }

    #[test]
    fn f10_can_override_all_four_environment_defaults() {
        use super::super::extra::{STARTS, selection, start};
        with_controls(b"profile = custom\r\njump = E\r\n", |s, path| {
            for (key, initial, edit, saved) in [
                ("sensitivity", "0.75", "2", "2.00"),
                ("invert_y", "1", "0", "0"),
                ("wheel_invert", "1", "0", "0"),
                ("vehicle_auto_center", "0", "auto", "auto"),
            ] {
                let i = start(key).unwrap();
                let values = STARTS[i].values;
                let index = |value: &str| values.iter().position(|&(v, _)| v == value).unwrap();
                assert_eq!(values_of(s, &Item::Start(i)), Some((values.len(), index(initial))), "{key}");
                set_to(s, Item::Start(i), index(edit));
                assert!(selection(s, i).selected(index(edit)), "{key}");
                let text = std::fs::read_to_string(path).unwrap();
                let line = format!("{key} = {saved}");
                assert!(text.lines().any(|l| l == line), "{line} missing from {text}");
            }
        });
    }

    /// The sections of the tab `name`.
    fn nav_tab(name: &str) -> &'static [(&'static str, &'static [&'static str])] {
        NAV_LAYOUT.iter().find(|(tab, _)| *tab == name).map(|(_, sections)| *sections).unwrap_or_else(|| panic!("no tab {name}"))
    }

    #[test]
    fn the_six_groups_name_every_tested_option_once() {
        assert_eq!(
            NAV_LAYOUT.iter().map(|(tab, _)| *tab).collect::<Vec<_>>(),
            ["look.nav.display", "look.nav.performance", "look.nav.picture", "look.nav.controls", "look.nav.overlay", "look.nav.advanced"]
        );
        let keys: Vec<&str> = NAV_LAYOUT.iter().flat_map(|(_, s)| s.iter()).flat_map(|(_, k)| k.iter().copied()).collect();
        // Nothing falls into "Other", and nothing is shown twice.
        for def in mothercore_game::settings::SETTINGS.iter().filter(|s| s.page == Page::Picture) {
            assert_eq!(keys.iter().filter(|&&k| k == def.key).count(), 1, "{}", def.key);
        }
        for o in super::super::extra::STARTS.iter().filter(|o| o.key != "panel_shown") {
            assert_eq!(keys.iter().filter(|k| k.strip_prefix('+') == Some(o.key)).count(), 1, "{}", o.key);
        }
        // Every key is an option, and every name has its text.
        for key in keys {
            let known = match key.strip_prefix('+') {
                Some(start) => super::super::extra::start(start).is_some(),
                None => key.starts_with('*') || mothercore_game::settings::SETTINGS.iter().any(|s| s.key == key),
            };
            assert!(known, "{key} is no option");
        }
        for (tab, sections) in NAV_LAYOUT {
            for name in std::iter::once(tab).chain(sections.iter().map(|(title, _)| title)) {
                assert_ne!(mothercore_core::i18n::text(name), *name, "{name} has no text");
            }
        }
    }

    /// Each tab's name fits its place in the navigation, in every language and both renderers (a name
    /// too long would be painted cut short).
    #[test]
    fn the_tab_names_fit_the_navigation_in_every_language() {
        let locales = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../locales");
        let (w, h) = (1920, 1080);
        let l = CardLayout::of(w, h, 1.0);
        let mut cut = Vec::new();
        for (tag, _) in mothercore_core::i18n::languages() {
            let text = std::fs::read_to_string(locales.join(format!("{tag}.json"))).expect("the language's file");
            let chinese = tag.starts_with("zh");
            let mut gdi = GdiBackend::new(w, h, chinese).expect("a canvas");
            let mut rust = RustCanvas::new(w, h);
            let names: Vec<String> = NAV_LAYOUT
                .iter()
                .map(|(tab, _)| {
                    let name = text.lines().find_map(|line| line.trim().strip_prefix(&format!("\"{tab}\": \""))?.strip_suffix("\","));
                    upper(name.unwrap_or_else(|| panic!("{tag} has no {tab}")), chinese)
                })
                .collect();
            let (new_px, modern_px) = (l.px(nav_size(&mut gdi, &l, &names)), l.px(nav_size(&mut rust, &l, &names)));
            for name in &names {
                for (by, width) in [("new", gdi.text_width(name, new_px, true)), ("modern", rust.text_width(name, modern_px, true))] {
                    if width > l.s(NAV_ROOM) {
                        cut.push(format!("{tag} {by}: {name} ({width:.0} of {:.0})", l.s(NAV_ROOM)));
                    }
                }
            }
        }
        assert!(cut.is_empty(), "{cut:#?}");
    }

    /// The settings with nothing chosen, as F10 shows them at a first start.
    fn untouched() -> State {
        use crate::settings::{Opt, SETTINGS, file};
        State {
            path: Default::default(),
            file: file::File::parse(""),
            opts: SETTINGS.iter().map(|def| Opt { def, wanted: None, running: None, queued: None, title: None, env: None }).collect(),
            menu: Default::default(),
            manager: None,
            live: true,
            applied: false,
        }
    }

    /// Every row has room for its name and any of its values, apart from each other and whole, at the
    /// usual outputs and in both renderers.
    #[test]
    fn every_row_shows_its_name_and_each_value_whole() {
        let mut s = untouched();
        let mut cut = Vec::new();
        for (w, h) in [(1280, 720), (1920, 1080), (2560, 1440), (3840, 2160)] {
            let l = CardLayout::of(w, h, 1.0);
            let mut gdi = GdiBackend::new(64, 36, false).expect("a canvas");
            let mut rust = RustCanvas::new(64, 36);
            for tab in 0..tabs(&s).len() {
                s.menu.look.tab = tab;
                for line in view(&mut s).lines {
                    let Line::Row { label, value, mut values, control: Control::Choice, .. } = line else { continue };
                    let many = values.len() > 1;
                    let listed = values.contains(&value);
                    if !listed {
                        values.push(value);
                    }
                    for value in &values {
                        let mut check = |by: &str, (px, name, shown): (f32, String, String), width: f32, room: f32| {
                            if name != label || shown != *value || width + l.s(ROW_GAP) > room + 0.01 || px < l.px(10.5) {
                                cut.push(format!("{w} {by}: {name} | {shown} ({width:.0} of {room:.0})"));
                            }
                        };
                        let end = |count: f32| if many && listed { 762.0 - count / l.k - 12.0 } else if many { 756.0 } else { 798.0 };
                        let count = format!("{0} / {0}", values.len());
                        let end_x = l.x(end(gdi.text_width(&count, l.px(11.0), true)));
                        let got = row_texts(&mut gdi, &l, &label, value, l.x(216.0), end_x);
                        let width = gdi.text_width(&got.1, got.0, false) + gdi.text_width(&got.2, got.0, true);
                        check("new", got, width, end_x - l.x(216.0));
                        let end_x = l.x(end(rust.text_width(&count, l.px(11.0), true)));
                        let got = row_texts(&mut rust, &l, &label, value, l.x(216.0), end_x);
                        let width = rust.text_width(&got.1, got.0, false) + rust.text_width(&got.2, got.0, true);
                        check("modern", got, width, end_x - l.x(216.0));
                    }
                }
            }
        }
        assert!(cut.is_empty(), "{cut:#?}");
    }

    /// Exit takes two presses in a row on its own row: Restart's first press, a move or a change of
    /// tab in between asks again.
    #[test]
    fn exit_takes_two_presses_and_restart_does_not_arm_it() {
        let exits = || super::super::extra::EXITS.get();
        let mut s = untouched();
        let tabs = tabs(&s);
        s.menu.look.tab = tabs.len() - 1;
        let list = rows(tabs.last().unwrap());
        let restart = list.iter().position(|i| *i == Item::Restart).unwrap();
        assert_eq!(list[restart + 1], Item::Exit);
        s.menu.look.row = vec![0; tabs.len()];
        s.menu.look.row[tabs.len() - 1] = restart;
        let note = |s: &State| s.menu.note.clone();
        let (ask_restart, ask_exit) = (Some(t("look.restart.again").to_owned()), Some(t("look.exit.again").to_owned()));

        act_on(&mut s, CONFIRM);
        assert_eq!(note(&s), ask_restart);
        // The cursor put on the other row with the note kept: still no confirmation, either way.
        s.menu.look.row[tabs.len() - 1] = restart + 1;
        act_on(&mut s, CONFIRM);
        assert_eq!((note(&s), exits()), (ask_exit.clone(), 0));
        s.menu.look.row[tabs.len() - 1] = restart;
        act_on(&mut s, CONFIRM);
        assert_eq!((note(&s), exits()), (ask_restart, 0));

        act_on(&mut s, DOWN);
        assert_eq!((note(&s), selected_item(&s)), (None, Some(Item::Exit)));
        for away in [[UP, DOWN], [NEXT_PAGE, PREV_PAGE]] {
            act_on(&mut s, CONFIRM);
            assert_eq!((note(&s), exits()), (ask_exit.clone(), 0));
            for act in away {
                act_on(&mut s, act);
            }
            assert_eq!((note(&s), selected_item(&s)), (None, Some(Item::Exit)));
        }
        for other in [LEFT, RIGHT, RESET] {
            act_on(&mut s, CONFIRM);
            act_on(&mut s, other);
            assert_eq!((note(&s), exits()), (None, 0));
        }
        act_on(&mut s, CONFIRM);
        assert_eq!((note(&s), exits()), (ask_exit, 0));
        act_on(&mut s, CONFIRM);
        assert_eq!((note(&s), exits()), (None, 1));
    }

    /// Restart's and Exit's rows fit whole in every language, output, text size and both renderers,
    /// Exit's question at the usual text size; no language has one question for both.
    #[test]
    fn exit_fits_beside_restart_in_every_language() {
        let locales = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../locales");
        let mut cut = Vec::new();
        for (tag, _) in mothercore_core::i18n::languages() {
            let text = std::fs::read_to_string(locales.join(format!("{tag}.json"))).expect("the language's file");
            let word = |key: &str| {
                let found = text.lines().find_map(|line| line.trim().strip_prefix(&format!("\"{key}\": \""))?.strip_suffix("\","));
                found.unwrap_or_else(|| panic!("{tag} has no {key}")).to_owned()
            };
            assert_ne!(word("look.restart.again"), word("look.exit.again"), "{tag}");
            for (w, h) in [(1280, 720), (1920, 1080), (3840, 2160)] {
                let mut gdi = GdiBackend::new(64, 36, tag.starts_with("zh")).expect("a canvas");
                let mut rust = RustCanvas::new(64, 36);
                for (_, _, size) in TEXTS {
                    let l = CardLayout::of(w, h, size);
                    for item in ["restart", "exit"] {
                        let (label, value) = (word(&format!("look.{item}.label")), word(&format!("look.{item}.value")));
                        let again = word("look.exit.again");
                        let (x0, x1) = (l.x(216.0), l.x(798.0));
                        for (by, row, note) in [
                            ("new", row_texts(&mut gdi, &l, &label, &value, x0, x1), gdi.fitted(&again, l.px(11.5), true, l.s(520.0))),
                            ("modern", row_texts(&mut rust, &l, &label, &value, x0, x1), rust.fitted(&again, l.px(11.5), true, l.s(520.0))),
                        ] {
                            if (&row.1, &row.2) != (&label, &value) || (size == 1.0 && note != again) {
                                cut.push(format!("{tag} {w} x{size} {by}: {} | {} | {note}", row.1, row.2));
                            }
                        }
                    }
                }
            }
        }
        assert!(cut.is_empty(), "{cut:#?}");
    }

    #[test]
    fn the_help_title_wraps_instead_of_being_cut() {
        for (w, h) in [(1280, 720), (1920, 1080), (3840, 2160)] {
            let l = CardLayout::of(w, h, 1.0);
            let title = "PERFORMANCE PANEL AT START (F9)";
            for (_, lines) in [
                title_lines(&mut GdiBackend::new(64, 36, false).expect("a canvas"), &l, title, l.s(288.0)),
                title_lines(&mut RustCanvas::new(64, 36), &l, title, l.s(288.0)),
            ] {
                assert_eq!(lines.join(" "), title);
                assert_eq!(lines.len(), 2);
            }
        }
    }

    #[test]
    fn a_long_option_list_keeps_the_one_in_use_in_sight() {
        let heights = [26.0; 32];
        assert_eq!(options_shown(&heights, 0, 520.0), 0..20);
        assert_eq!(options_shown(&heights, 18, 520.0), 0..20);
        assert_eq!(options_shown(&heights, 19, 520.0), 1..21);
        assert_eq!(options_shown(&heights, 31, 520.0), 12..32);
        assert_eq!(options_shown(&heights[..4], 3, 520.0), 0..4);
        assert_eq!(options_shown(&[], 0, 520.0), 0..0);
    }

    /// MC Style writes every language without a box for a missing letter, and draws a text as wide as it
    /// measures it.
    #[test]
    fn mc_style_has_every_letter_and_measures_as_drawn() {
        assert_eq!(RustCanvas::plain("driver\u{2019}s \u{B7} 1920\u{D7}1080 \u{2013} 50%"), "driver's | 1920x1080 - 50%");
        assert_eq!(RustCanvas::plain("Schlie\u{DF}en, d\u{E9}faut, w\u{142}\u{105}cz"), "Schliessen, defaut, wlacz");
        let locales = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../locales");
        for (tag, _) in mothercore_core::i18n::languages().filter(|(tag, _)| !tag.starts_with("zh") && *tag != "ru") {
            let text = std::fs::read_to_string(locales.join(format!("{tag}.json"))).expect("the language's file");
            let text = text.trim_start_matches('\u{FEFF}').replace(['\r', '\n', '\t'], " ");
            let left: std::collections::BTreeSet<char> = RustCanvas::plain(&text).chars().filter(|c| !matches!(c, ' '..='~')).collect();
            assert!(left.is_empty(), "{tag}: {left:?}");
        }
        for px in [8.0, 11.0, 12.5, 13.0, 18.0, 26.0] {
            let mut b = RustCanvas::new(1200, 60);
            let text = "HHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHH";
            let width = b.text_width(text, px, false);
            b.draw_text(0.0, 30.0, text, px, false, WHITE, 1.0);
            let right = (0..60 * 1200).filter(|i| b.px[*i][3] > 0).map(|i| i % 1200).max().unwrap() as f32;
            assert!(right < width && right > width - px, "{px}: {right} of {width}");
        }
    }

    /// The thin lines of Classic are as faint as they are asked to be.
    #[test]
    fn both_renderers_paint_faint_lines_faint() {
        let mut gdi = GdiBackend::new(64, 36, false).expect("a canvas");
        let mut rust = RustCanvas::new(64, 36);
        gdi.line(4.0, 18.5, 60.0, 18.5, 1.0, WHITE, 0.06);
        rust.line(4.0, 18.5, 60.0, 18.5, 1.0, WHITE, 0.06);
        let at = 18 * 64 + 32;
        assert_eq!(gdi.finish()[at][3], rust.finish()[at][3]);
    }

    /// The corners of the card are rounded in Classic and square in MC Style, where the edge is light at
    /// the top left and dark at the bottom right.
    #[test]
    fn mc_style_is_square_and_bevelled() {
        let at = |px: &[[u8; 4]], x: usize, y: usize| px[y * 1920 + x];
        let (_, _, classic) = paint_gdi(&sample(false), 1920, 1080).unwrap();
        let (_, _, blocks) = paint_rust(&sample(false), 1920, 1080).unwrap();
        let l = CardLayout::of(1920, 1080, 1.0);
        let (x0, y0, x1, y1) = (l.x(0.0).round() as usize, l.y(0.0).round() as usize, l.x(REF_W).round() as usize, l.y(REF_H).round() as usize);
        assert_eq!(at(&classic, x0, y0)[3], 0);
        for (x, y, edge) in [(x0, y0, BLOCK_LIGHT), (x0 + 1, y1 - 9, BLOCK_LIGHT), (x1 - 1, y1 - 1, BLOCK_DARK), (x0 + 9, y1 - 2, BLOCK_DARK)] {
            assert_eq!(at(&blocks, x, y), [edge.0, edge.1, edge.2, 255], "{x} {y}");
        }
    }

    #[test]
    fn the_advanced_tab_has_the_weather_fix_row_and_it_is_an_option() {
        let section = nav_tab("look.nav.advanced").iter().find(|(title, _)| *title == "look.section.weather").map(|(_, keys)| *keys);
        assert_eq!(section, Some(&["weather_fix"][..]));
        assert!(mothercore_game::settings::SETTINGS.iter().any(|s| s.key == "weather_fix"), "weather_fix is no option");
        // Its strings are in the catalog (every locale has every English key: `mothercore_core::i18n`).
        for key in ["look.section.weather", "setting.weather_fix.label", "setting.weather_fix.about"] {
            assert_ne!(mothercore_core::i18n::text(key), key, "{key} has no text");
        }
    }

    #[test]
    fn the_hdr_and_screen_effect_rows_are_in_their_tabs_and_each_is_an_option() {
        let section = |tab: &str, title: &str| nav_tab(tab).iter().find(|(t, _)| *t == title).map(|(_, keys)| *keys);
        assert_eq!(section("look.nav.display", "look.section.hdr"), Some(&["hdr", "hdr_paper_white", "hdr_peak_nits"][..]));
        assert_eq!(section("look.nav.picture", "look.section.effects"), Some(&["vignette", "film_grain", "lens_flares"][..]));
        for key in ["hdr", "hdr_paper_white", "hdr_peak_nits", "vignette", "film_grain", "lens_flares", "motion_blur"] {
            assert!(mothercore_game::settings::SETTINGS.iter().any(|s| s.key == key), "{key} is no option");
            assert!(
                NAV_LAYOUT.iter().flat_map(|(_, sections)| sections.iter()).any(|(_, keys)| keys.contains(&key)),
                "{key} has no row"
            );
        }
    }

    #[test]
    fn controls_tab_includes_keyboard_driving_toggle() {
        assert!(
            nav_tab("look.nav.controls")
                .iter()
                .any(|(_, items)| items.contains(&"*keyboard_driving"))
        );
    }

    fn row(label: &str, control: Control) -> Line {
        Line::Row {
            label: label.into(),
            value: "b".into(),
            values: vec!["a".into(), "b".into()],
            control,
            dim: false,
            pending: true,
        }
    }

    fn sample(ask_reset: bool) -> View {
        let lines = vec![Line::Heading("H".into()), row("one", Control::Choice), row("two", Control::Switch(true))];
        View {
            layout: ListLayout::new(&lines, 1, 0.0),
            chinese: false,
            playtime: Some("Session 0:15   Total 2:30".into()),
            badge_profile: "SERIES X".into(),
            badge_gate: "PARITY".into(),
            badge_gate_ok: true,
            badge_overlay: "MEDIUM OVERLAY".into(),
            badge_style: "NEW".into(),
            badge_next: Some("NEXT START: PERFORMANCE".into()),
            tabs: NAV_LAYOUT.iter().map(|(name, _)| t(name).to_owned()).collect(),
            tab: 5,
            lines,
            picked: 1,
            help_title: "T".into(),
            help_text: "some help text that wraps".into(),
            options: vec![("a".into(), true), ("b".into(), false)],
            choosing: None,
            notes: vec!["note\tplain".into()],
            foot_note: Some("pending".into()),
            ask_reset,
            see: 20,
            text: 1.0,
            words: Words {
                options: "Options".into(),
                buttons: [('Y', "RESET ALL"), ('X', "RESET"), ('T', "TAB"), ('A', "SELECT"), ('B', "BACK")].map(|(k, w)| (w.to_owned(), k)),
                reset_title: "RESET?".into(),
                reset_text: "text".into(),
            },
        }
    }

    #[test]
    fn moving_up_from_the_bottom_moves_the_highlight_inside_the_list() {
        use crate::settings::{Opt, SETTINGS, file};
        let mut state = State {
            path: Default::default(),
            file: file::File::parse(""),
            opts: SETTINGS.iter().map(|def| Opt {
                def, wanted: None, running: None, queued: None, title: None, env: None,
            }).collect(),
            menu: Default::default(),
            manager: None,
            live: false,
            applied: false,
        };
        // Up on the first option of the long Advanced tab wraps to the last one.
        state.menu.look.tab = 4;
        act_on(&mut state, UP);
        let last = view(&mut state);
        assert_eq!(last.layout.bounds[last.picked].1 - last.layout.scroll, LIST_BOTTOM);
        act_on(&mut state, UP);
        let up = view(&mut state);
        assert!(up.picked < last.picked);
        assert_eq!(up.layout.scroll, last.layout.scroll);
        assert!(up.layout.bounds[up.picked].1 - up.layout.scroll < LIST_BOTTOM);

        act_on(&mut state, NEXT_PAGE);
        assert_eq!(view(&mut state).layout.scroll, 0.0);
        act_on(&mut state, PREV_PAGE);
        let back = view(&mut state);
        assert_eq!((back.picked, back.layout.scroll), (up.picked, up.layout.scroll));
    }

    #[test]
    fn scrolling_up_keeps_the_heading_with_its_first_row() {
        let mut lines = vec![row("option", Control::Choice); 60];
        lines[9] = Line::Heading("section".into());
        let bottom = ListLayout::new(&lines, 59, 0.0);
        let up = ListLayout::new(&lines, 10, bottom.scroll);
        assert_eq!(up.bounds[9].0 - up.scroll, LIST_TOP);
        let short = ListLayout::new(&lines[..3], 2, up.scroll);
        assert_eq!(short.scroll, 0.0);
    }

    #[test]
    fn paints() {
        for ask in [false, true] {
            for draw in [paint_gdi as fn(&View, u32, u32) -> Option<(u32, u32, Vec<[u8; 4]>)>, paint_rust] {
                let (w, h, px) = draw(&sample(ask), 1280, 720).expect("painted");
                assert_eq!(px.len(), (w * h) as usize);
                assert!(px.iter().any(|p| p[3] == 255));
                assert!(px.iter().any(|p| p[3] > 100 && p[3] < 255));
                assert_eq!(px[0], [0, 0, 0, 0], "outside the centered card is transparent");
            }
        }
    }

    #[test]
    fn centered_card_is_sixty_percent_wide_and_modern_matches_the_new_scene() {
        for draw in [paint_gdi as fn(&View, u32, u32) -> Option<(u32, u32, Vec<[u8; 4]>)>, paint_rust] {
            let (w, _, px) = draw(&sample(false), 1920, 1080).expect("painted");
            // 60% card: x = 384..1536, centered in the middle of the screen.
            assert_eq!(px[0], [0, 0, 0, 0]);
            assert_eq!(px[(540 * w) as usize], [0, 0, 0, 0]);
            assert!(px[(120 * w + 400) as usize][3] > 100);
            assert!(px[(900 * w + 1500) as usize][3] > 0);
        }
        let (w, _, gdi) = paint_gdi(&sample(false), 1920, 1080).unwrap();
        let (_, _, rust) = paint_rust(&sample(false), 1920, 1080).unwrap();
        assert_eq!(gdi.len(), rust.len());
        for (x, y) in [(400usize, 120usize), (960, 540), (1500, 900)] {
            assert!(gdi[(y * w as usize + x)][3] > 0 && rust[(y * w as usize + x)][3] > 0);
        }
    }

    #[test]
    fn centered_card_scales_directly_in_native_output_pixels() {
        let hd = CardLayout::of(1920, 1080, 1.0);
        let qhd = CardLayout::of(2560, 1440, 1.0);
        assert!((hd.s(REF_W) - 1152.0).abs() < 0.01, "60% of 1920 is 1152 px");
        assert!((qhd.s(REF_W) - 1536.0).abs() < 0.01, "60% of 2560 is 1536 px");
        assert!((qhd.k / hd.k - 4.0 / 3.0).abs() < 0.01, "layout scales with output pixels");
        for draw in [paint_gdi as fn(&View, u32, u32) -> Option<(u32, u32, Vec<[u8; 4]>)>, paint_rust] {
            let (w, h, px) = draw(&sample(false), 2560, 1440).expect("painted");
            assert_eq!((w, h), (2560, 1440));
            // The 1536 px card is centered at x = 512..2048; pixels outside stay transparent.
            assert_eq!(px[0], [0, 0, 0, 0]);
            assert_eq!(px[(720 * w + 480) as usize][3], 0);
            assert_eq!(px[(720 * w + 2080) as usize][3], 0);
            assert!(px[(180 * w + 540) as usize][3] > 100);
            assert!(px[(1260 * w + 2020) as usize][3] > 0);
        }
    }

    #[test]
    fn both_card_renderers_paint_the_shared_view() {
        for draw in [paint_gdi as fn(&View, u32, u32) -> Option<(u32, u32, Vec<[u8; 4]>)>, paint_rust] {
            let (w, h, px) = draw(&sample(false), 1280, 720).expect("painted");
            assert_eq!((w, h), (1280, 720));
            assert_eq!(px.len(), (w * h) as usize);
            assert!(px.iter().any(|p| p[3] > 0));
        }
    }

    #[test]
    fn header_badges_show_active_profile_and_label_next_start() {
        use mothercore_gpu::profile::Profile;
        let (profile, gate, gate_ok, next) = profile_badges(Profile::Ps5Pro, false, "performance", true);
        assert_eq!(profile, "PS5 PRO");
        assert_eq!(gate, "PARITY");
        assert!(gate_ok);
        assert_eq!(next.as_deref(), Some("NEXT START: PERFORMANCE · NON-PARITY"));

        let (profile, gate, gate_ok, next) = profile_badges(Profile::Performance, true, "performance", true);
        assert_eq!(profile, "PERFORMANCE");
        assert_eq!(gate, "NON-PARITY");
        assert!(!gate_ok);
        assert_eq!(next, None);

        let (profile, gate, gate_ok, next) = profile_badges(Profile::SeriesX, false, "series-x", false);
        assert_eq!((profile.as_str(), gate.as_str(), gate_ok), ("SERIES X", "PARITY", true));
        assert_eq!(next, None);
    }

    #[test]
    fn render_size_label_names_internal_resolution() {
        assert_eq!(
            render_size_suffix(2560, 1440, 1280, 720, 0.5),
            " · Internal render: 1280 × 720 (50% of 2560 × 1440)"
        );
    }

    #[test]
    fn performance_panels_have_one_overlay_style_row() {
        let keys: Vec<&str> = NAV_LAYOUT.iter().flat_map(|(_, sections)| sections.iter()).flat_map(|(_, keys)| keys.iter().copied()).collect();
        assert!(!keys.contains(&"+panel_shown"), "duplicate Panel shown row remains");
        assert_eq!(keys.iter().filter(|&&k| k == "+overlay_style").count(), 1);
        assert_eq!(keys.iter().filter(|&&k| k == "+perf_overlay").count(), 1);
    }

    /// A picture of the look in `MOTHERCORE_MENU_SHOT` (a .ppm file), to compare with Darner's.
    #[test]
    #[ignore = "writes a picture; run with MOTHERCORE_MENU_SHOT"]
    fn look_picture() {
        let Some(path) = std::env::var_os("MOTHERCORE_MENU_SHOT") else { return };
        let (w, h, px) = paint(&sample(false), 1920, 1080).unwrap();
        let mut ppm = format!("P6\n{w} {h}\n255\n").into_bytes();
        for p in px {
            ppm.extend_from_slice(&p[..3]);
        }
        std::fs::write(path, ppm).unwrap();
    }
}
