//! The options of the menu over the game (F10) as a list, for the launcher
//! (`mothercore settings-catalog`): its tabs, sections and rows in the menu's
//! order, each row with the file that keeps it, its key, when a change takes
//! effect, its name and line of help in the chosen language, and its values
//! as kept and as shown. The launcher builds its pages of the title's
//! options from it, so that both show the same options and write the same
//! files.
//!
//! One line a record, its fields apart by tabs (shown as `→`; a tab or a line
//! break in a text is made a space):
//!
//! ```text
//! catalog → 1
//! tab → <id> → <name>
//! section → <id> → <title>
//! option → <file> → <section of the file> → <key> → <when> → <default> → <name> → <help>
//! value → <as kept> → <as shown>
//! ```
//!
//! `<file>` is `settings` (`settings.ini`, under `[<section of the file>]`),
//! `menu` (`settings.ini`) or `controls` (`controls.ini`); `<section of the
//! file>` is `-` for the last two. `<when>` is `now`, `reset` (at once, by the
//! title's frame reset) or `start`. `<default>` is the value as kept that a
//! key missing from its file means. The menu's own actions (its style, the
//! export, a restart...) and what the launcher cannot write (NVIDIA's shader
//! heap, the panel shown now) are not listed.

use mothercore_game::settings::{Page, SETTINGS, Setting, UNUSED, When};

use super::extra::{self, STARTS, Store};
use super::look::{NAV_LAYOUT as LAYOUT, UNTESTED_TABS, untested_tab};

/// The version of the format, the first line's.
pub const VERSION: u32 = 1;

/// Start options the list leaves out: an action, and what is not kept.
const NOT_LISTED: &[&str] = &["graphics_preset", "panel_shown"];

fn clean(text: &str) -> String {
    text.replace(['\t', '\r', '\n'], " ")
}

fn t(key: &str) -> &str {
    mothercore_core::i18n::text(key)
}

fn when(w: When) -> &'static str {
    match w {
        When::Now => "now",
        When::Reset => "reset",
        When::Start(_) => "start",
    }
}

/// A title's (or the layer's) option: its row and values, `default` first.
fn setting(out: &mut Vec<String>, def: &Setting) {
    out.push(format!(
        "option\tsettings\t{}\t{}\t{}\tdefault\t{}\t{}",
        super::file::section(def.page),
        def.key,
        when(def.when),
        clean(super::menu::setting_label(def)),
        clean(super::menu::setting_about(def)),
    ));
    let default = match def.target.layer_default() {
        Some(ours) => {
            let ours = match def.target {
                mothercore_game::settings::Target::Upscaler | mothercore_game::settings::Target::FrameGenerator => {
                    t("menu.default.dlss_or_fsr").to_owned()
                }
                target => super::display_choice(target, ours),
            };
            format!("{} ({ours})", t("menu.value.default"))
        }
        None => t("menu.value.title").to_owned(),
    };
    out.push(format!("value\tdefault\t{}", clean(&default)));
    for c in def.choices {
        out.push(format!("value\t{}\t{}", c.text, clean(&super::display_choice(def.target, c.text))));
    }
}

/// One of the layer's start options ([`STARTS`]): its row and values.
fn start(out: &mut Vec<String>, i: usize) {
    let o = &STARTS[i];
    let file = match o.store {
        Store::Settings => "settings",
        Store::Menu => "menu",
        Store::Sensitivity | Store::InvertY | Store::WheelInvert | Store::VehicleAutoCenter => "controls",
    };
    out.push(format!(
        "option\t{file}\t-\t{}\t{}\t{}\t{}\t{}",
        o.key,
        if extra::live_now(o) { "now" } else { "start" },
        o.values[extra::default_of(o)].0,
        clean(t(&format!("look.start.{}.label", o.key))),
        clean(t(&format!("look.start.{}.about", o.key))),
    ));
    for &(kept, shown) in o.values {
        out.push(format!("value\t{kept}\t{}", clean(extra::name(shown))));
    }
}

/// The list, in the language chosen (`mothercore_core::i18n`).
pub fn text() -> String {
    let mut out = vec![format!("catalog\t{VERSION}")];
    let find = |key: &str| SETTINGS.iter().position(|s| s.key == key && s.page == Page::Picture);
    // Every option some tab names (the menu's "Other" has the rest, as `look::tabs` places them).
    let mut placed = vec![false; SETTINGS.len()];
    for key in LAYOUT.iter().flat_map(|(_, sections)| sections.iter()).flat_map(|(_, keys)| keys.iter()) {
        if let Some(o) = find(key) {
            placed[o] = true;
        }
    }
    let mut tabs: Vec<(&str, Vec<String>)> = Vec::new();
    for (tab_index, (tab, sections)) in LAYOUT.iter().enumerate() {
        let mut rows = Vec::new();
        for (title, keys) in *sections {
            let mut section = Vec::new();
            for key in *keys {
                if let Some(start_key) = key.strip_prefix('+') {
                    if let Some(i) = extra::start(start_key).filter(|_| !NOT_LISTED.contains(&start_key)) {
                        start(&mut section, i);
                    }
                } else if !key.starts_with('*')
                    && let Some(o) = find(key)
                {
                    setting(&mut section, &SETTINGS[o]);
                }
            }
            if !section.is_empty() {
                rows.push(format!("section\t{title}\t{}", clean(t(title))));
                rows.extend(section);
            }
        }
        // The first tab ends with the tested options the layout does not name.
        if tab_index == 0 {
            let mut other = Vec::new();
            for (o, def) in SETTINGS.iter().enumerate() {
                if def.page == Page::Picture && !placed[o] && find(def.key) == Some(o) {
                    placed[o] = true;
                    setting(&mut other, def);
                }
            }
            if !other.is_empty() {
                rows.push(format!("section\tlook.section.other\t{}", clean(t("look.section.other"))));
                rows.extend(other);
            }
        }
        tabs.push((tab, rows));
    }
    // The untested groups are sections of Advanced (the last nav tab), not tabs of
    // their own, matching F10's NAV_LAYOUT (as `look::tabs` places them).
    if let Some((_, rows)) = tabs.last_mut() {
        for (n, tab) in UNTESTED_TABS.iter().enumerate() {
            let mut group = Vec::new();
            for def in SETTINGS.iter().filter(|s| s.page == Page::Untested && !UNUSED.contains(&s.key) && untested_tab(s.key) == n) {
                setting(&mut group, def);
            }
            if !group.is_empty() {
                rows.push(format!("section\t{tab}\t{}", clean(t(tab))));
                rows.extend(group);
            }
        }
    }
    for (tab, rows) in tabs {
        if !rows.is_empty() {
            out.push(format!("tab\t{tab}\t{}", clean(t(tab))));
            out.extend(rows);
        }
    }
    let mut text = out.join("\n");
    text.push('\n');
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_option_is_listed_once_with_its_values() {
        let text = text();
        let lines: Vec<Vec<&str>> = text.lines().map(|l| l.split('\t').collect()).collect();
        assert_eq!(lines[0], ["catalog", "1"]);
        let options: Vec<&Vec<&str>> = lines.iter().filter(|l| l[0] == "option").collect();
        for l in &options {
            assert_eq!(l.len(), 8, "{l:?}");
            assert!(["settings", "menu", "controls"].contains(&l[1]), "{l:?}");
            assert!(["now", "reset", "start"].contains(&l[4]), "{l:?}");
        }
        // Every option of the settings file, once, but those nothing reads.
        for def in SETTINGS {
            let n = options.iter().filter(|l| l[1] == "settings" && l[3] == def.key).count();
            assert_eq!(n, usize::from(!UNUSED.contains(&def.key)), "{}", def.key);
        }
        // Every start option but those left out, once (shared layer options are listed as
        // `settings` too, so count by key rather than by file).
        for o in STARTS {
            let n = options
                .iter()
                .filter(|l| l[3] == o.key && !SETTINGS.iter().any(|d| d.key == o.key))
                .count();
            assert_eq!(n, usize::from(!NOT_LISTED.contains(&o.key)), "{}", o.key);
        }
        // Each option has its values after it, and its default among them.
        for (at, l) in lines.iter().enumerate().filter(|(_, l)| l[0] == "option") {
            let values: Vec<&str> = lines[at + 1..].iter().take_while(|v| v[0] == "value").map(|v| v[1]).collect();
            assert!(values.len() >= 2, "{l:?}");
            assert!(values.contains(&l[5]), "{l:?} default not a value");
        }
        // Every option is under a tab and a section.
        let first = lines.iter().position(|l| l[0] == "option").expect("options");
        assert!(lines[..first].iter().any(|l| l[0] == "tab") && lines[..first].iter().any(|l| l[0] == "section"));
    }

    #[test]
    fn an_option_that_takes_effect_at_once_says_so() {
        let text = text();
        let when = |key: &str| {
            text.lines()
                .map(|l| l.split('\t').collect::<Vec<_>>())
                .find(|l| l[0] == "option" && l[3] == key)
                .map(|l| l[4].to_owned())
                .unwrap_or_else(|| panic!("{key} is not listed"))
        };
        for key in [
            "sensitivity", "invert_y", "wheel_invert", "overlay_style", "display_mode", "ds_trigger_strength", "ds_lightbar",
            "haptics_gain", "panel_corner", "panel_scale", "panel_opacity", "panel_color", "panel_small_detail",
        ] {
            assert_eq!(when(key), "now", "{key}");
        }
        for key in ["profile", "ds_triggers", "stretch", "stream_budget", "card_budget", "fg_backend", "hdr"] {
            assert_eq!(when(key), "start", "{key}");
        }
    }

    #[test]
    fn hdr_and_the_window_have_one_switch_each() {
        let text = text();
        let listed = |key: &str| text.lines().filter(|l| l.split('\t').nth(3) == Some(key)).count();
        assert_eq!((listed("hdr"), listed("output")), (1, 0));
        assert_eq!((listed("display_mode"), listed("borderless")), (1, 0));
    }

    #[test]
    fn untested_groups_are_sections_under_advanced() {
        let text = text();
        let lines: Vec<Vec<&str>> = text.lines().map(|l| l.split('\t').collect()).collect();
        let tabs: Vec<&str> = lines.iter().filter(|l| l[0] == "tab").map(|l| l[1]).collect();
        assert_eq!(tabs, LAYOUT.iter().map(|(tab, _)| *tab).collect::<Vec<_>>());
        for tab in UNTESTED_TABS {
            assert!(!tabs.contains(&tab), "{tab} is a top-level tab");
            let section = lines
                .iter()
                .position(|l| l[0] == "section" && l[1] == tab)
                .unwrap_or_else(|| panic!("{tab} section missing"));
            // It is under Advanced: no `tab` line between the Advanced tab and this section.
            let advanced = lines.iter().rposition(|l| l[0] == "tab" && l[1] == "look.nav.advanced").expect("advanced tab");
            let between = &lines[advanced + 1..section];
            assert!(!between.iter().any(|l| l[0] == "tab"), "{tab} escaped Advanced");
        }
    }
}
