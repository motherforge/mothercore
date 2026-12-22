//! `launcher.ini`: the launcher's choices, as `launcher.ps1` kept them (the same keys, defaults,
//! order and format, so that an update keeps every choice). A line `key = value`; unknown keys
//! are dropped, a key missing takes its default.

use std::io::Write;
use std::path::Path;

/// `prompts_version` of a file written since the button icons' default became `auto` (1.7.4):
/// the icons follow the last device used. A file without it had `xbox` as the default, written
/// out whether chosen or not; it is read as `auto` once.
pub const PROMPTS_VERSION: &str = "2";

/// Every key with its default, in the order they are written. A choice F10 has too begins as F10's
/// does (the upscaler, the window, the frame-rate cap, the DualSense's triggers): a file saved before
/// has its values written out, and keeps them.
pub const DEFAULTS: &[(&str, &str)] = &[
    ("ui_language", ""),
    ("game_dir", ""),
    ("console", "series-x"),
    ("language", "auto"),
    ("skip_intro", "off"),
    ("window_mode", "windowed"),
    ("monitor", "primary"),
    ("resolution", "default"),
    ("screen_size", "on"),
    ("frame_rate", "default"),
    ("vsync", "off"),
    ("even_pacing", "off"),
    ("hdr", "off"),
    ("exposure", "0"),
    ("upscaler", "default"),
    ("fsr_version", "newest"),
    ("sharpening", "default"),
    ("frame_generation", "off"),
    ("fg_backend", "ngx"),
    ("texture_detail", "full"),
    ("stream_budget", "default"),
    ("texture_upgrades", "default"),
    ("input", "auto"),
    ("mouse_sens", "1.0"),
    ("invert_y", "off"),
    ("prompts", "auto"),
    ("prompts_version", PROMPTS_VERSION),
    ("ds_triggers", "auto"),
    ("sdl_pads", "off"),
    ("first_person", "off"),
    ("perf_panel", "off"),
    ("overlay_style", "classic"),
    ("menu_style", "new"),
    ("audio_lock", "auto"),
    ("weather_fix", "off"),
    ("cache_dir", ""),
    ("rt_omm", "on"),
    ("quality_ultra", "off"),
    ("metrics", "off"),
    ("pipelines_all", "off"),
    ("priority", "off"),
    ("mmcss", "off"),
    ("mods", "on"),
    ("owned_dlc", "off"),
    ("rpc", "off"),
    ("extra", ""),
    ("reco_version", ""),
    ("driver_dismissed", ""),
    ("shaders_seen", ""),
    ("rebar_seen", ""),
    ("save_backup", "on"),
    ("memory_check", "on"),
    ("close_on_play", "on"),
    ("last_tab", "game"),
    ("theme", "midnight"),
    ("tray", "off"),
    ("nv_heap", "ask"),
    ("nv_heap_crash", "0"),
    ("update_check", "on"),
    ("update_tests", "off"),
    ("saves_import", "ask"),
    ("crash_seen", "0"),
    ("custom_args", ""),
    ("bench_mode", "off"),
    ("allow_gate_violations", "off"),
];

/// The keys a Reset puts back to their defaults: every choice of the pages (the game folder is
/// kept by the caller); the language of the launcher and the hidden keys are not touched.
pub const RESET_KEEPS: &[&str] =
    &["ui_language", "game_dir", "last_tab", "nv_heap", "nv_heap_crash", "update_check", "saves_import", "crash_seen", "prompts_version"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    values: Vec<(&'static str, String)>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { values: DEFAULTS.iter().map(|&(k, v)| (k, v.to_owned())).collect() }
    }
}

impl Settings {
    pub fn get(&self, key: &str) -> &str {
        self.values.iter().find(|(k, _)| *k == key).map_or("", |(_, v)| v.as_str())
    }

    pub fn set(&mut self, key: &str, value: impl Into<String>) {
        if let Some(slot) = self.values.iter_mut().find(|(k, _)| *k == key) {
            slot.1 = value.into();
        }
    }

    pub fn on(&self, key: &str) -> bool {
        self.get(key) == "on"
    }

    /// The defaults with every line of `text` that names a known key (`key = value`).
    pub fn parse(text: &str) -> Settings {
        let mut s = Settings::default();
        let mut prompts_version = None;
        for line in text.lines() {
            let line = line.trim_start_matches('\u{feff}');
            let Some((key, value)) = line.split_once('=') else { continue };
            let key = key.trim();
            if key.is_empty() || !key.bytes().all(|b| b.is_ascii_lowercase() || b == b'_') {
                continue;
            }
            if key == "prompts_version" {
                prompts_version = Some(value.trim());
            }
            s.set(key, value.trim());
        }
        // Written before 1.7.4 (see [`PROMPTS_VERSION`]): `xbox`, the old default, becomes `auto`.
        if prompts_version != Some(PROMPTS_VERSION) {
            if s.get("prompts") == "xbox" {
                s.set("prompts", "auto");
            }
            s.set("prompts_version", PROMPTS_VERSION);
        }
        s
    }

    pub fn load(path: &Path) -> Settings {
        // Bytes decoded lossily, never all-or-nothing: a file with a stray non-UTF-8 byte
        // (an editor saved it in Windows-1252) keeps every readable key instead of falling
        // back to the defaults and losing every choice at once. A missing file defaults.
        match std::fs::read(path) {
            Ok(bytes) => Settings::parse(&String::from_utf8_lossy(&bytes)),
            Err(_) => Settings::default(),
        }
    }

    pub fn text(&self) -> String {
        let mut out = String::from("; Mothercore launcher settings (written by the Mothercore launcher)\r\n");
        for (k, v) in &self.values {
            out.push_str(k);
            out.push_str(" = ");
            out.push_str(v);
            out.push_str("\r\n");
        }
        out
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        // Written beside the file, flushed to disk, then renamed over it: a crash or a killed
        // launcher mid-write leaves the previous file whole instead of a truncated one (which
        // the next start would read as defaults, losing every choice).
        let tmp = path.with_extension("ini.tmp");
        {
            let mut file = std::fs::File::create(&tmp)?;
            file.write_all(self.text().as_bytes())?;
            file.sync_all()?;
        }
        std::fs::rename(&tmp, path).or_else(|e| {
            let _ = std::fs::remove_file(path);
            std::fs::rename(&tmp, path).map_err(|_| e)
        })
    }

    /// The choices back to their defaults, but the game folder (`game_dir`) and what
    /// [`RESET_KEEPS`] names.
    pub fn reset(&mut self, game_dir: &str) {
        for (k, v) in DEFAULTS {
            if !RESET_KEEPS.contains(k) {
                self.set(k, *v);
            }
        }
        self.set("game_dir", game_dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_keys_are_read_unknown_ones_dropped_and_missing_ones_defaulted() {
        let s = Settings::parse("; comment\r\ngame_dir = D:\\Games\\x \r\nupscaler=dlss quality\nbogus = 1\nKEY = 2\n");
        assert_eq!(s.get("game_dir"), "D:\\Games\\x");
        assert_eq!(s.get("upscaler"), "dlss quality");
        assert_eq!(s.get("console"), "series-x");
        assert_eq!(s.get("bogus"), "");
        let back = Settings::parse(&s.text());
        assert_eq!(back, s);
    }

    #[test]
    fn a_choice_f10_has_too_begins_as_f10_does_and_a_saved_one_stays() {
        let s = Settings::default();
        for (key, value) in [("upscaler", "default"), ("window_mode", "windowed"), ("frame_rate", "default"), ("ds_triggers", "auto"), ("hdr", "off")] {
            assert_eq!(s.get(key), value, "{key}");
        }
        let old = Settings::parse("window_mode = borderless\r\nframe_rate = 60\r\nupscaler = game taa\r\nds_triggers = off\r\npipeline_wait = off\r\n");
        for (key, value) in [("upscaler", "game taa"), ("window_mode", "borderless"), ("frame_rate", "60"), ("ds_triggers", "off")] {
            assert_eq!(old.get(key), value, "{key}");
        }
        // The key nothing read is gone from the file.
        assert!(!old.text().contains("pipeline_wait"));
    }

    #[test]
    fn a_file_from_before_auto_icons_reads_xbox_as_auto_once() {
        // Before 1.7.4: `xbox` was the default and always written.
        let old = Settings::parse("prompts = xbox\r\n");
        assert_eq!(old.get("prompts"), "auto");
        assert_eq!(old.get("prompts_version"), PROMPTS_VERSION);
        // Another choice of then is kept.
        assert_eq!(Settings::parse("prompts = playstation\r\n").get("prompts"), "playstation");
        // Xbox chosen since: kept.
        let mut s = Settings::default();
        assert_eq!(s.get("prompts"), "auto");
        s.set("prompts", "xbox");
        assert_eq!(Settings::parse(&s.text()).get("prompts"), "xbox");
    }

    #[test]
    fn reset_keeps_the_folder_and_the_hidden_keys() {
        let mut s = Settings::default();
        s.set("upscaler", "game taa");
        s.set("crash_seen", "42");
        s.set("ui_language", "pt");
        s.reset("C:\\g");
        assert_eq!(s.get("upscaler"), "default");
        assert_eq!(s.get("crash_seen"), "42");
        assert_eq!(s.get("ui_language"), "pt");
        assert_eq!(s.get("game_dir"), "C:\\g");
    }

    #[test]
    fn load_tolerates_non_utf8_bytes_without_losing_the_keys() {
        let dir = std::env::temp_dir().join(format!("mothercore-settings-lossy-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("launcher.ini");
        // A Windows-1252 byte in a comment, the keys themselves plain ASCII.
        let mut bytes = b"; caf\xe9\r\nupscaler = dlss quality\r\n".to_vec();
        bytes.extend_from_slice(b"frame_rate = 120\r\n");
        std::fs::write(&path, &bytes).unwrap();
        let s = Settings::load(&path);
        assert_eq!(s.get("upscaler"), "dlss quality");
        assert_eq!(s.get("frame_rate"), "120");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn save_writes_the_whole_file_and_leaves_no_temp_behind() {
        let dir = std::env::temp_dir().join(format!("mothercore-settings-atomic-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("launcher.ini");
        let mut s = Settings::default();
        s.set("upscaler", "dlss ultra quality");
        s.save(&path).unwrap();
        assert!(!path.with_extension("ini.tmp").exists());
        assert_eq!(Settings::load(&path).get("upscaler"), "dlss ultra quality");
        // A second save replaces the file rather than failing or appending.
        s.set("upscaler", "fsr quality");
        s.save(&path).unwrap();
        assert_eq!(Settings::load(&path).get("upscaler"), "fsr quality");
        let _ = std::fs::remove_file(&path);
    }
}
