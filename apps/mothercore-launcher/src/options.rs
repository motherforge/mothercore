//! GAME OPTIONS: the options of the menu over the game (F10) on a page of the launcher. Their
//! list comes from `mothercore.exe settings-catalog` (tabs, sections, names and values in the
//! launcher's language), their values from the files F10 keeps (`settings.ini` and
//! `settings.ini` in the title's data folder, `controls.ini`), and a change is written to its
//! file at once, as F10 writes it: both show and change the same thing.
//!
//! What the launcher's own pages choose (the upscaler, the frame rate, the mouse...) is written
//! at each Play ([`crate::play::menu_choices`]) or given by variable, which would undo a change
//! made here: those options are left out of this page ([`managed`]).

use std::path::{Path, PathBuf};

use crate::paths::Layer;
use crate::settings::Settings;

/// The file an option is kept in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Store {
    /// `settings.ini`, under its section.
    Settings,
    /// `settings.ini`.
    Menu,
    /// `controls.ini`.
    Controls,
}

/// When a change takes effect in a running game.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum When {
    Now,
    /// At once, by the title's frame reset (a short pause).
    Reset,
    /// At the next start.
    Start,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Opt {
    pub store: Store,
    pub key: String,
    pub when: When,
    /// The value a key missing from its file means.
    pub default: String,
    pub name: String,
    pub help: String,
    /// Each value as kept and as shown.
    pub values: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    pub id: String,
    pub title: String,
    pub opts: Vec<Opt>,
}

impl Section {
    /// A group of options whose effect on a PC is not known: the four untested
    /// groups nested under Advanced, or an older catalogue's `look.section.untested`.
    pub fn untested(&self) -> bool {
        matches!(
            self.id.as_str(),
            "look.section.untested" | "look.tab.quality" | "look.tab.shadows" | "look.tab.textures" | "look.tab.water"
        )
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tab {
    pub id: String,
    pub name: String,
    pub sections: Vec<Section>,
}

impl Tab {
    /// A tab of the options whose effect on a PC is not known.
    pub fn untested(&self) -> bool {
        self.sections.iter().any(|s| s.id == "look.section.untested")
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Catalog {
    pub tabs: Vec<Tab>,
}

impl Catalog {
    /// Older `mothercore.exe` catalogues list the four untested option groups as top-level
    /// tabs (`look.tab.quality|shadows|textures|water`, each with one `look.section.untested`
    /// section). Fold them under Advanced so the launcher always shows F10's tabs
    /// while keeping every group and option editable.
    fn fold_legacy_untested(&mut self) {
        let legacy = |tab: &Tab| {
            tab.untested()
                || matches!(tab.id.as_str(), "look.tab.quality" | "look.tab.shadows" | "look.tab.textures" | "look.tab.water")
        };
        if !self.tabs.iter().any(legacy) {
            return;
        }
        let mut folded = Vec::new();
        let mut tabs = Vec::new();
        for mut tab in std::mem::take(&mut self.tabs) {
            if legacy(&tab) {
                for mut section in tab.sections.drain(..) {
                    if section.id == "look.section.untested" {
                        section.id = tab.id.clone();
                        section.title = tab.name.clone();
                    }
                    folded.push(section);
                }
            } else {
                tabs.push(tab);
            }
        }
        let advanced = match tabs.iter().position(|t| t.id == "look.nav.advanced") {
            Some(at) => at,
            None => {
                tabs.push(Tab { id: "look.nav.advanced".into(), name: "Advanced".into(), sections: Vec::new() });
                tabs.len() - 1
            }
        };
        tabs[advanced].sections.extend(folded);
        self.tabs = tabs;
    }
}

/// The groups of the Settings page's tabs, F10's six, by their ids in the catalogue.
pub const GROUPS: [&str; 6] =
    ["look.nav.display", "look.nav.performance", "look.nav.picture", "look.nav.controls", "look.nav.overlay", "look.nav.advanced"];

impl Catalog {
    /// The sections shown in the group `id`. Tabs of no group (an older `mothercore.exe` has others) go
    /// with Advanced, the last, so that every option it lists has a place.
    pub fn sections_of(&self, id: &str) -> Vec<&Section> {
        let last = GROUPS[GROUPS.len() - 1];
        self.tabs.iter().filter(|t| t.id == id || (id == last && !GROUPS.contains(&t.id.as_str()))).flat_map(|t| &t.sections).collect()
    }
}

/// The catalogue's format this launcher reads (`catalog <n>`, its first line).
const FORMAT: &str = "1";

/// `mothercore.exe settings-catalog`'s text; `None` when it is not one (an older `mothercore.exe`, or
/// another format). Lines of other kinds (the D3D12 runtime's) are passed over.
pub fn parse(text: &str) -> Option<Catalog> {
    let mut cat = Catalog::default();
    let mut format = None;
    for line in text.lines() {
        let f: Vec<&str> = line.trim_end_matches('\r').split('\t').collect();
        match f.as_slice() {
            ["catalog", n] => format = Some(*n),
            ["tab", id, name] => cat.tabs.push(Tab { id: (*id).into(), name: (*name).into(), sections: Vec::new() }),
            ["section", id, title] => {
                cat.tabs.last_mut()?.sections.push(Section { id: (*id).into(), title: (*title).into(), opts: Vec::new() });
            }
            ["option", file, _section, key, when, default, name, help] => {
                let store = match *file {
                    "settings" => Store::Settings,
                    "menu" => Store::Menu,
                    "controls" => Store::Controls,
                    _ => return None,
                };
                let when = match *when {
                    "now" => When::Now,
                    "reset" => When::Reset,
                    _ => When::Start,
                };
                cat.tabs.last_mut()?.sections.last_mut()?.opts.push(Opt {
                    store,
                    key: (*key).into(),
                    when,
                    default: (*default).into(),
                    name: (*name).into(),
                    help: (*help).into(),
                    values: Vec::new(),
                });
            }
            ["value", kept, shown] => {
                let opt = cat.tabs.last_mut()?.sections.last_mut()?.opts.last_mut()?;
                opt.values.push(((*kept).into(), (*shown).into()));
            }
            _ => {}
        }
    }
    if format != Some(FORMAT) || cat.tabs.is_empty() {
        return None;
    }
    cat.fold_legacy_untested();
    Some(cat)
}

/// The language `mothercore.exe` is asked for, for one of the launcher's.
fn mothercore_language(code: &str) -> &str {
    code
}

/// The catalogue as `layer`'s `mothercore.exe` gives it in the launcher's language `code`.
pub fn load(layer: &Layer, code: &str) -> Option<Catalog> {
    use std::os::windows::process::CommandExt;
    let out = crate::paths::helper_output(
        std::process::Command::new(&layer.exe)
            .args(["--lang", mothercore_language(code), "settings-catalog"])
            .current_dir(&layer.home)
            .creation_flags(0x0800_0000),
    )
    .ok()?;
    if !out.status.success() {
        return None;
    }
    parse(&String::from_utf8_lossy(&out.stdout))
}

/// The options the launcher's own pages choose, written at each Play or given by variable (see
/// [`crate::play::menu_choices`] and [`crate::play::environment`]): not on this page.
pub fn managed(s: &Settings) -> Vec<&'static str> {
    let mut keys = vec![
        // settings.ini, at each Play.
        "language",
        "resolution",
        "frame_rate",
        "upscaler",
        "upscaler_mode",
        "upscaler_sharpening",
        "frame_generation",
        "frame_generator",
        "exposure",
        "texture_detail",
        "texture_upgrades_a_frame",
        "first_person",
        "vsync",
        // shared settings.ini [layer], at each Play.
        "display_mode",
        "hdr",
        "prompts",
        "controls",
        "ds_triggers",
        "perf_overlay",
        "overlay_style",
        "menu_style",
        "style",
        "profile",
        "allow_gate_violations",
        "fg_backend",
        "stream_budget",
        // In controls.ini, or by variable.
        "sensitivity",
        "invert_y",
        "weather_fix",
    ];
    if s.on("quality_ultra") {
        keys.extend_from_slice(crate::play::ULTRA_KEYS);
    }
    keys
}

/// The files the options are kept in, for the title of the game folder (`None` where its id is
/// not known: the game folder not set yet).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Files {
    pub settings: PathBuf,
    pub menu: PathBuf,
    pub controls: PathBuf,
}

impl Files {
    pub fn of(layer: &Layer, game_dir: &str) -> Option<Files> {
        let data = layer.home.join("data").join(crate::paths::title_id(game_dir)?);
        Some(Files { settings: data.join("settings.ini"), menu: data.join("settings.ini"), controls: controls_path(layer) })
    }

    fn path(&self, store: Store) -> &Path {
        match store {
            Store::Settings | Store::Menu => &self.settings,
            Store::Controls => &self.controls,
        }
    }
}

/// The `controls.ini` the game reads, as `mothercore.exe` looks for it (`settings::extra`): the
/// first there of the folder above `mothercore.exe`'s, that folder's `data\<title-id>`, `mothercore.exe`'s
/// own and the working folder (the launcher's), else one beside `mothercore.exe`.
pub fn controls_path(layer: &Layer) -> PathBuf {
    let beside = layer.exe.parent().map_or_else(|| layer.home.clone(), Path::to_path_buf);
    let mut places = Vec::new();
    if let Some(root) = beside.parent() {
        places.push(root.join("controls.ini"));
        if let Ok(entries) = std::fs::read_dir(root.join("data")) {
            let mut found: Vec<PathBuf> = entries.flatten().map(|e| e.path().join("controls.ini")).collect();
            found.sort();
            places.extend(found);
        }
    }
    places.push(beside.join("controls.ini"));
    places.push(layer.home.join("controls.ini"));
    places.into_iter().find(|p| p.is_file()).unwrap_or_else(|| beside.join("controls.ini"))
}

/// A file's text: UTF-16 by its byte order mark, else UTF-8 (a byte that is not, replaced).
fn decode(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        let units: Vec<u16> = rest.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
        return String::from_utf16_lossy(&units);
    }
    String::from_utf8_lossy(bytes).trim_start_matches('\u{FEFF}').to_owned()
}

/// A file's text as [`decode`] reads it; empty where there is none.
pub fn read_text(path: &Path) -> String {
    std::fs::read(path).map(|b| decode(&b)).unwrap_or_default()
}

/// A file's text as [`decode`] reads it: `None` where there is no file, an error where there is
/// one that cannot be read (a file written over from nothing would lose every line it had).
pub fn read_existing(path: &Path) -> std::io::Result<Option<String>> {
    match std::fs::read(path) {
        Ok(b) => Ok(Some(decode(&b))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// `values` set in the ini at `path` ([`with_value`]), its other lines kept; read as F10 reads it
/// (UTF-16 too). A file that is there but cannot be read is left as it is.
pub fn set_values(path: &Path, values: &[(&str, String)]) -> std::io::Result<()> {
    if values.is_empty() {
        return Ok(());
    }
    let old = read_existing(path)?;
    let mut text = old.clone().unwrap_or_default();
    for (k, v) in values {
        text = with_value(&text, k, v);
    }
    // Unchanged: not written (a file made read-only by hand stays as it is).
    if old.as_deref() == Some(text.as_str()) {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, text)
}

/// `key`'s value in an ini text: its last `key = value` line, the value without its comment
/// (from `;` or `#`) and quotes, the case of the key ignored; `None` when no line has it.
pub fn value_in(text: &str, key: &str) -> Option<String> {
    text.lines().rev().find_map(|l| {
        let t = l.trim().trim_start_matches('\u{FEFF}');
        if t.starts_with([';', '#', '[']) {
            return None;
        }
        let (k, v) = t.split_once('=')?;
        if !k.trim().eq_ignore_ascii_case(key) {
            return None;
        }
        let v = v.trim();
        let v = match v.strip_prefix('"').and_then(|r| r.split_once('"')) {
            Some((inside, _)) => inside,
            None => v.split([';', '#']).next().unwrap_or("").trim(),
        };
        Some(v.to_owned())
    })
}

/// The values the files have now, one for each option of `cat` (its default where its file has
/// none, or one not among its values).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Values {
    values: Vec<(Store, String, String)>,
}

impl Values {
    pub fn read(cat: &Catalog, files: &Files) -> Values {
        let texts: Vec<(Store, String)> = [Store::Settings, Store::Menu, Store::Controls]
            .into_iter()
            .map(|st| (st, std::fs::read(files.path(st)).map(|b| decode(&b)).unwrap_or_default()))
            .collect();
        let mut values = Vec::new();
        for opt in cat.tabs.iter().flat_map(|t| &t.sections).flat_map(|s| &s.opts) {
            let text = &texts.iter().find(|(st, _)| *st == opt.store).expect("every store").1;
            let key = if opt.key == "style" { "menu_style" } else { opt.key.as_str() };
            let kept = value_in(text, key)
                .and_then(|v| opt.values.iter().find(|(k, _)| k.eq_ignore_ascii_case(&v)).map(|(k, _)| k.clone()))
                .unwrap_or_else(|| opt.default.clone());
            values.push((opt.store, opt.key.clone(), kept));
        }
        Values { values }
    }

    pub fn get<'a>(&'a self, opt: &'a Opt) -> &'a str {
        self.values.iter().find(|(st, k, _)| *st == opt.store && *k == opt.key).map_or(opt.default.as_str(), |(_, _, v)| v)
    }

    fn set(&mut self, opt: &Opt, value: &str) {
        if let Some(slot) = self.values.iter_mut().find(|(st, k, _)| *st == opt.store && *k == opt.key) {
            slot.2 = value.to_owned();
        }
    }
}

/// `opt` set to `value` in its file, the file's other lines kept, and in `values`.
pub fn write(files: &Files, values: &mut Values, opt: &Opt, value: &str) -> std::io::Result<()> {
    let path = files.path(opt.store);
    // A file that is there but cannot be read is left as it is: written from nothing, it would
    // lose every other line.
    let text = read_existing(path)?.unwrap_or_default();
    // The folder (`data\<title>`, before a Play or the game made it) is made first: without it
    // the write fails with ERROR_PATH_NOT_FOUND ("os error 3") and the change is lost.
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let key = if opt.key == "style" { "menu_style" } else { opt.key.as_str() };
    std::fs::write(path, with_value(&text, key, value))?;
    values.set(opt, value);
    Ok(())
}

/// `text` with `key = value` (its last line of the key replaced, or one added at the end).
fn with_value(text: &str, key: &str, value: &str) -> String {
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let line = format!("{key} = {value}");
    let at = lines.iter().rposition(|l| {
        let t = l.trim_start().trim_start_matches('\u{FEFF}');
        !t.starts_with([';', '#', '[']) && t.split_once('=').is_some_and(|(k, _)| k.trim().eq_ignore_ascii_case(key))
    });
    match at {
        Some(i) => lines[i] = line,
        None => lines.push(line),
    }
    let mut out = lines.join("\r\n");
    out.push_str("\r\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "D3D12 runtime: asking Windows for SDK version 616\n\
        catalog\t1\n\
        tab\tlook.tab.display\tDisplay\n\
        section\tlook.section.image\tImage\n\
        option\tsettings\tpicture\tgamma\tnow\tdefault\tGamma\tBrightness of the picture.\n\
        value\tdefault\tTitle\n\
        value\t0.8\t0.8\n\
        value\t1.2\t1.2\n\
        section\tlook.section.mouse\tMouse\n\
        option\tcontrols\t-\twheel_invert\tstart\t0\tInvert wheel\tScroll the other way.\n\
        value\t0\tOff\n\
        value\t1\tOn\n\
        tab\tlook.tab.water\tWater\n\
        section\tlook.section.untested\tUntested\n\
        option\tsettings\tuntested\twater_quality\treset\tdefault\tWater\tIts quality.\n\
        value\tdefault\tTitle\n\
        value\tultra\tUltra\n";

    #[test]
    fn the_catalogue_is_read_and_other_lines_passed_over() {
        let cat = parse(SAMPLE).expect("read");
        assert_eq!(cat.tabs.len(), 2);
        assert_eq!(cat.tabs[0].sections.len(), 2);
        let gamma = &cat.tabs[0].sections[0].opts[0];
        assert_eq!((gamma.store, gamma.key.as_str(), gamma.when, gamma.default.as_str()), (Store::Settings, "gamma", When::Now, "default"));
        assert_eq!(gamma.values.len(), 3);
        assert_eq!(cat.tabs[0].sections[1].opts[0].store, Store::Controls);
        // The sample has a legacy top-level untested tab: it folds under Advanced.
        assert!(!cat.tabs[0].untested() && !cat.tabs[1].untested());
        assert_eq!(cat.tabs[1].name, "Advanced");
        assert_eq!(cat.tabs[1].sections[0].id, "look.tab.water");
        assert!(cat.tabs[1].sections[0].untested());
        // Another format, or nothing: none.
        assert_eq!(parse(&SAMPLE.replace("catalog\t1", "catalog\t2")), None);
        assert_eq!(parse("error: unrecognized subcommand"), None);
    }

    #[test]
    fn legacy_nine_tab_catalogues_fold_untested_groups_under_advanced() {
        let text = "catalog\t1\n\
            tab\tlook.nav.profiles\tProfiles\n\
            tab\tlook.nav.display\tDisplay & Overlay\n\
            tab\tlook.nav.controls\tControls & Audio\n\
            tab\tlook.nav.diagnostics\tDiagnostics\n\
            tab\tlook.nav.advanced\tAdvanced\n\
            section\tlook.section.advanced\tAdvanced\n\
            tab\tlook.tab.quality\tQuality\n\
            section\tlook.section.untested\tUntested\n\
            option\tsettings\tuntested\twater_quality\treset\tdefault\tWater\tIts quality.\n\
            value\tdefault\tTitle\n\
            tab\tlook.tab.shadows\tShadows\n\
            section\tlook.section.untested\tUntested\n\
            option\tsettings\tuntested\tshadow_quality\treset\tdefault\tShadows\tIts quality.\n\
            value\tdefault\tTitle\n\
            tab\tlook.tab.textures\tTextures\n\
            section\tlook.section.untested\tUntested\n\
            option\tsettings\tuntested\ttexture_quality\treset\tdefault\tTextures\tIts quality.\n\
            value\tdefault\tTitle\n\
            tab\tlook.tab.water\tWater and volumetrics\n\
            section\tlook.section.untested\tUntested\n\
            option\tsettings\tuntested\twater_reflections\treset\tdefault\tWater reflections\tIts quality.\n\
            value\tdefault\tTitle\n";
        let cat = parse(text).expect("read old catalogue");
        assert_eq!(cat.tabs.len(), 5);
        assert_eq!(
            cat.tabs.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            ["look.nav.profiles", "look.nav.display", "look.nav.controls", "look.nav.diagnostics", "look.nav.advanced"]
        );
        assert!(cat.tabs.iter().all(|t| !t.untested()));
        let advanced = cat.tabs.last().unwrap();
        assert_eq!(
            advanced.sections.iter().map(|s| (s.id.as_str(), s.title.as_str())).collect::<Vec<_>>(),
            [
                ("look.section.advanced", "Advanced"),
                ("look.tab.quality", "Quality"),
                ("look.tab.shadows", "Shadows"),
                ("look.tab.textures", "Textures"),
                ("look.tab.water", "Water and volumetrics"),
            ]
        );
        assert!(advanced.sections[1..].iter().all(|s| s.untested()));
        assert_eq!(
            advanced.sections[1..].iter().map(|s| s.opts[0].key.as_str()).collect::<Vec<_>>(),
            ["water_quality", "shadow_quality", "texture_quality", "water_reflections"]
        );
        assert!(advanced.sections[1..].iter().all(|s| s.opts[0].values.len() == 1));
    }

    #[test]
    fn every_listed_option_is_in_one_group_even_from_an_older_mothercore() {
        let option = |key: &str| format!("section\tlook.section.{key}\t{key}\noption\tsettings\tpicture\t{key}\tnow\tdefault\t{key}\t.\nvalue\tdefault\tTitle\n");
        let tabs = |ids: &[&str]| {
            let mut text = "catalog\t1\n".to_owned();
            for id in ids {
                text.push_str(&format!("tab\t{id}\t{id}\n{}", option(id.rsplit('.').next().unwrap())));
            }
            parse(&text).expect("read")
        };
        let keys = |cat: &Catalog, id: &str| cat.sections_of(id).iter().flat_map(|s| s.opts.iter().map(|o| o.key.clone())).collect::<Vec<_>>();
        let now = tabs(&GROUPS);
        for id in GROUPS {
            assert_eq!(keys(&now, id), [id.rsplit('.').next().unwrap()]);
        }
        let old = tabs(&["look.nav.profiles", "look.nav.display", "look.nav.controls", "look.nav.diagnostics", "look.nav.advanced"]);
        assert_eq!(keys(&old, "look.nav.display"), ["display"]);
        assert!(keys(&old, "look.nav.picture").is_empty());
        assert_eq!(keys(&old, "look.nav.advanced"), ["profiles", "diagnostics", "advanced"]);
    }

    #[test]
    fn a_value_is_read_from_its_last_line_without_its_comment() {
        let text = "\u{FEFF}[picture]\r\n; gamma = 0.5\r\ngamma = 0.8\r\nGAMMA = 1.2 ; brighter\r\ncache = \"D:\\a;b\" ; x\r\n";
        assert_eq!(value_in(text, "gamma").as_deref(), Some("1.2"));
        assert_eq!(value_in(text, "cache").as_deref(), Some("D:\\a;b"));
        assert_eq!(value_in(text, "vignette"), None);
    }

    #[test]
    fn a_value_written_replaces_its_line_and_keeps_the_others() {
        let text = "; comment\r\n[picture]\r\ngamma = 0.8 ; mine\r\n";
        assert_eq!(with_value(text, "gamma", "1.2"), "; comment\r\n[picture]\r\ngamma = 1.2\r\n");
        assert_eq!(with_value(text, "vignette", "off"), "; comment\r\n[picture]\r\ngamma = 0.8 ; mine\r\nvignette = off\r\n");
        assert_eq!(with_value("", "wheel_invert", "1"), "wheel_invert = 1\r\n");
    }

    #[test]
    fn a_utf16_file_is_read() {
        let mut bytes = vec![0xFF, 0xFE];
        for u in "wheel_invert = 1\r\n".encode_utf16() {
            bytes.extend_from_slice(&u.to_le_bytes());
        }
        assert_eq!(value_in(&decode(&bytes), "wheel_invert").as_deref(), Some("1"));
    }

    #[test]
    fn values_come_from_the_files_and_go_back_to_them() {
        let dir = std::env::temp_dir().join(format!("mothercore-options-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let files = Files { settings: dir.join("settings.ini"), menu: dir.join("settings.ini"), controls: dir.join("controls.ini") };
        std::fs::write(&files.settings, "[picture]\r\ngamma = 1.2\r\n[untested]\r\nwater_quality = bogus\r\n").unwrap();
        let cat = parse(SAMPLE).unwrap();
        let mut values = Values::read(&cat, &files);
        let gamma = &cat.tabs[0].sections[0].opts[0];
        let wheel = &cat.tabs[0].sections[1].opts[0];
        let water = &cat.tabs[1].sections[0].opts[0];
        assert_eq!(values.get(gamma), "1.2");
        // Not in its file: the default; not one of its values: the default too.
        assert_eq!(values.get(wheel), "0");
        assert_eq!(values.get(water), "default");
        write(&files, &mut values, wheel, "1").unwrap();
        write(&files, &mut values, gamma, "default").unwrap();
        let again = Values::read(&cat, &files);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(again, values);
        assert_eq!((again.get(wheel), again.get(gamma)), ("1", "default"));
    }

    #[test]
    fn a_write_makes_the_folder_the_file_lives_in() {
        // Before the game's first run there is no `data\<title>` yet: the change must land
        // (it used to fail with os error 3, "Not saved" on the page).
        let dir = std::env::temp_dir().join(format!("mothercore-options-folders-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let files = Files { settings: dir.join("data").join("ABCDEF01").join("settings.ini"), menu: dir.join("settings.ini"), controls: dir.join("controls.ini") };
        let cat = parse(SAMPLE).unwrap();
        let mut values = Values::read(&cat, &files);
        let gamma = &cat.tabs[0].sections[0].opts[0];
        write(&files, &mut values, gamma, "1.2").unwrap();
        let again = Values::read(&cat, &files);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(again.get(gamma), "1.2");
    }

    #[test]
    fn what_the_launcher_writes_at_each_play_is_not_on_the_page() {
        let mut s = Settings::default();
        s.set("upscaler", "dlss quality");
        s.set("frame_generation", "dlss 2x");
        s.set("window_mode", "windowed");
        s.set("quality_ultra", "on");
        let (file, menu) = crate::play::menu_choices(&s, None);
        let keys = managed(&s);
        for (k, _) in file.iter().chain(menu.iter()) {
            assert!(keys.contains(k), "{k} is written at each Play");
        }
        for k in crate::play::ULTRA_KEYS {
            assert!(keys.contains(k));
        }
        s.set("quality_ultra", "off");
        assert!(!managed(&s).contains(&"water_quality"));
    }
}
