//! The window's colour schemes. Built-ins ship as embedded `themes/*.json` (Midnight default,
//! Dora, Mothercore); extra or overriding files dropped in a `themes` folder beside the exe, in
//! the working directory, or in the crate's `themes` folder are read at startup. Every colour
//! the window paints is read from here while a frame is drawn.

use eframe::egui::Color32;
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::OnceLock;

/// One colour scheme: the window's own colours, plus the two that only the hero artwork needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Theme {
    pub base: Color32,
    pub side: Color32,
    pub page: Color32,
    pub card: Color32,
    pub card_line: Color32,
    pub field: Color32,
    pub field_hover: Color32,
    pub field_down: Color32,
    pub field_line: Color32,
    pub field_off: Color32,
    pub text: Color32,
    pub sub: Color32,
    pub dim: Color32,
    pub white: Color32,
    pub line: Color32,
    pub accent: Color32,
    pub accent_hover: Color32,
    pub accent_down: Color32,
    pub cyan: Color32,
    pub cyan_hover: Color32,
    pub off: Color32,
    pub focus: Color32,
    pub good: Color32,
    pub warn: Color32,
    pub bad: Color32,
    pub nav_hover: Color32,
    pub nav_sel: Color32,
    pub nav_text: Color32,
    pub nav_icon: Color32,
    pub nav_hint: Color32,
    pub banner_text: Color32,
    pub keycap: Color32,
    pub hero_tint: Color32,
}

/// Mothercore's navy and coral, the scheme the launcher began with.
pub const MOTHERCORE: Theme = Theme {
    base: Color32::from_rgb(10, 16, 25),
    side: Color32::from_rgb(13, 21, 32),
    page: Color32::from_rgb(16, 25, 37),
    card: Color32::from_rgb(20, 32, 48),
    card_line: Color32::from_rgb(38, 57, 80),
    field: Color32::from_rgb(26, 40, 58),
    field_hover: Color32::from_rgb(34, 52, 75),
    field_down: Color32::from_rgb(20, 32, 48),
    field_line: Color32::from_rgb(50, 74, 102),
    field_off: Color32::from_rgb(20, 30, 44),
    text: Color32::from_rgb(236, 243, 250),
    sub: Color32::from_rgb(144, 168, 192),
    dim: Color32::from_rgb(102, 124, 148),
    white: Color32::from_rgb(255, 255, 255),
    line: Color32::from_rgb(32, 48, 68),
    accent: Color32::from_rgb(242, 108, 91),
    accent_hover: Color32::from_rgb(255, 128, 110),
    accent_down: Color32::from_rgb(206, 82, 68),
    cyan: Color32::from_rgb(56, 232, 255),
    cyan_hover: Color32::from_rgb(96, 242, 255),
    off: Color32::from_rgb(42, 56, 74),
    focus: Color32::from_rgb(56, 232, 255),
    good: Color32::from_rgb(52, 211, 153),
    warn: Color32::from_rgb(245, 196, 66),
    bad: Color32::from_rgb(242, 92, 92),
    nav_hover: Color32::from_rgb(19, 30, 46),
    nav_sel: Color32::from_rgb(23, 37, 55),
    nav_text: Color32::from_rgb(204, 219, 234),
    nav_icon: Color32::from_rgb(176, 196, 216),
    nav_hint: Color32::from_rgb(124, 148, 174),
    banner_text: Color32::from_rgb(208, 224, 240),
    keycap: Color32::from_rgb(64, 90, 118),
    hero_tint: Color32::from_rgb(255, 255, 255),
};

/// Dora's deep dark-slate rose: neutral dark grounds with pink-tinted borders, active states and
/// highlights, keeping text high-contrast and readable.
pub const DORA: Theme = Theme {
    base: Color32::from_rgb(18, 10, 16),
    side: Color32::from_rgb(24, 13, 21),
    page: Color32::from_rgb(20, 11, 18),
    card: Color32::from_rgb(33, 18, 28),
    card_line: Color32::from_rgb(77, 41, 64),
    field: Color32::from_rgb(44, 24, 36),
    field_hover: Color32::from_rgb(58, 30, 46),
    field_down: Color32::from_rgb(33, 18, 28),
    field_line: Color32::from_rgb(89, 48, 74),
    field_off: Color32::from_rgb(30, 16, 26),
    text: Color32::from_rgb(248, 240, 245),
    sub: Color32::from_rgb(196, 163, 180),
    dim: Color32::from_rgb(142, 111, 128),
    white: Color32::from_rgb(255, 255, 255),
    line: Color32::from_rgb(61, 34, 48),
    accent: Color32::from_rgb(240, 68, 140),
    accent_hover: Color32::from_rgb(255, 102, 166),
    accent_down: Color32::from_rgb(201, 46, 111),
    cyan: Color32::from_rgb(245, 106, 164),
    cyan_hover: Color32::from_rgb(255, 146, 194),
    off: Color32::from_rgb(54, 28, 42),
    focus: Color32::from_rgb(255, 92, 160),
    good: Color32::from_rgb(126, 216, 160),
    warn: Color32::from_rgb(245, 184, 76),
    bad: Color32::from_rgb(255, 130, 130),
    nav_hover: Color32::from_rgb(45, 22, 36),
    nav_sel: Color32::from_rgb(59, 29, 47),
    nav_text: Color32::from_rgb(248, 240, 245),
    nav_icon: Color32::from_rgb(196, 163, 180),
    nav_hint: Color32::from_rgb(142, 111, 128),
    banner_text: Color32::from_rgb(248, 230, 239),
    keycap: Color32::from_rgb(94, 43, 71),
    hero_tint: Color32::from_rgb(255, 228, 240),
};

/// Midnight: rich dark warm brown grounds with sunset-orange accents, borders and highlights.
/// This is the launcher's default theme.
pub const MIDNIGHT: Theme = Theme {
    base: Color32::from_rgb(18, 10, 8),
    side: Color32::from_rgb(26, 15, 10),
    page: Color32::from_rgb(21, 12, 9),
    card: Color32::from_rgb(32, 20, 15),
    card_line: Color32::from_rgb(82, 46, 28),
    field: Color32::from_rgb(42, 26, 18),
    field_hover: Color32::from_rgb(56, 34, 22),
    field_down: Color32::from_rgb(32, 20, 15),
    field_line: Color32::from_rgb(94, 55, 32),
    field_off: Color32::from_rgb(28, 17, 13),
    text: Color32::from_rgb(247, 238, 230),
    sub: Color32::from_rgb(201, 168, 149),
    dim: Color32::from_rgb(154, 122, 102),
    white: Color32::from_rgb(255, 255, 255),
    line: Color32::from_rgb(66, 38, 26),
    accent: Color32::from_rgb(255, 122, 26),
    accent_hover: Color32::from_rgb(255, 154, 60),
    accent_down: Color32::from_rgb(224, 94, 0),
    cyan: Color32::from_rgb(255, 179, 71),
    cyan_hover: Color32::from_rgb(255, 197, 107),
    off: Color32::from_rgb(56, 35, 25),
    focus: Color32::from_rgb(255, 154, 60),
    good: Color32::from_rgb(126, 216, 160),
    warn: Color32::from_rgb(255, 200, 87),
    bad: Color32::from_rgb(255, 93, 93),
    nav_hover: Color32::from_rgb(42, 24, 16),
    nav_sel: Color32::from_rgb(51, 32, 20),
    nav_text: Color32::from_rgb(247, 238, 230),
    nav_icon: Color32::from_rgb(201, 168, 149),
    nav_hint: Color32::from_rgb(154, 122, 102),
    banner_text: Color32::from_rgb(247, 231, 216),
    keycap: Color32::from_rgb(90, 55, 35),
    hero_tint: Color32::from_rgb(255, 243, 232),
};

#[derive(Clone, Debug)]
pub struct ThemeEntry {
    pub id: String,
    pub name: String,
    pub theme: Theme,
}

/// Luna Bench: deep navy grounds (`#040B18`), glassy blue-black surfaces and cyan-blue accents.
pub const LUNA: Theme = Theme {
    base: Color32::from_rgb(4, 11, 24),
    side: Color32::from_rgb(7, 14, 28),
    page: Color32::from_rgb(6, 13, 26),
    card: Color32::from_rgb(11, 21, 38),
    card_line: Color32::from_rgb(27, 53, 80),
    field: Color32::from_rgb(14, 27, 46),
    field_hover: Color32::from_rgb(22, 36, 54),
    field_down: Color32::from_rgb(11, 21, 38),
    field_line: Color32::from_rgb(30, 59, 87),
    field_off: Color32::from_rgb(10, 19, 34),
    text: Color32::from_rgb(232, 238, 249),
    sub: Color32::from_rgb(135, 149, 173),
    dim: Color32::from_rgb(95, 108, 131),
    white: Color32::from_rgb(255, 255, 255),
    line: Color32::from_rgb(16, 36, 58),
    accent: Color32::from_rgb(14, 165, 233),
    accent_hover: Color32::from_rgb(34, 211, 238),
    accent_down: Color32::from_rgb(2, 132, 199),
    cyan: Color32::from_rgb(56, 189, 248),
    cyan_hover: Color32::from_rgb(125, 211, 252),
    off: Color32::from_rgb(27, 42, 61),
    focus: Color32::from_rgb(56, 189, 248),
    good: Color32::from_rgb(34, 197, 94),
    warn: Color32::from_rgb(245, 158, 11),
    bad: Color32::from_rgb(239, 68, 68),
    nav_hover: Color32::from_rgb(13, 26, 44),
    nav_sel: Color32::from_rgb(19, 37, 59),
    nav_text: Color32::from_rgb(232, 238, 249),
    nav_icon: Color32::from_rgb(135, 149, 173),
    nav_hint: Color32::from_rgb(95, 108, 131),
    banner_text: Color32::from_rgb(215, 228, 245),
    keycap: Color32::from_rgb(34, 56, 79),
    hero_tint: Color32::from_rgb(255, 255, 255),
};

thread_local! {
    static CURRENT: RefCell<Theme> = const { RefCell::new(MOTHERCORE) };
}

/// The scheme this frame is drawn in.
pub fn current() -> Theme {
    CURRENT.with(|c| *c.borrow())
}

/// Makes `theme` the scheme: an id or display name from [`catalogue`]; an unknown name falls back
/// to Mothercore.
pub fn set(theme: &str) {
    let found = catalogue()
        .iter()
        .find(|e| e.id.eq_ignore_ascii_case(theme.trim()) || e.name.eq_ignore_ascii_case(theme.trim()))
        .map(|e| e.theme)
        .unwrap_or(MOTHERCORE);
    CURRENT.with(|c| *c.borrow_mut() = found);
}

/// The default theme id.
pub fn default_id() -> &'static str {
    "mothercore"
}

fn embedded() -> [(&'static str, &'static str); 4] {
    [
        ("midnight", include_str!("../themes/midnight.json")),
        ("dora", include_str!("../themes/dora.json")),
        ("mothercore", include_str!("../themes/mothercore.json")),
        ("luna", include_str!("../themes/luna.json")),
    ]
}

/// A theme's JSON: either flat colour keys or nested under `"colors"` / `"vars"`; string values
/// are `#RRGGBB`, `#RRGGBBAA` or `#RGB`.
pub fn parse_theme(text: &str, fallback_id: &str) -> Option<ThemeEntry> {
    let pairs = json_string_pairs(text);
    let get = |key: &str| pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str());
    let id = get("id").unwrap_or(fallback_id).trim().to_owned();
    let name = get("name").unwrap_or(&id).trim().to_owned();
    let mut theme = match id.to_ascii_lowercase().as_str() {
        "mothercore" => MOTHERCORE,
        "dora" => DORA,
        "luna" => LUNA,
        _ => MIDNIGHT,
    };
    for (key, value) in &pairs {
        if let Some(c) = parse_colour(value) {
            match key.as_str() {
                "base" => theme.base = c,
                "side" => theme.side = c,
                "page" => theme.page = c,
                "card" => theme.card = c,
                "card_line" => theme.card_line = c,
                "field" => theme.field = c,
                "field_hover" => theme.field_hover = c,
                "field_down" => theme.field_down = c,
                "field_line" => theme.field_line = c,
                "field_off" => theme.field_off = c,
                "text" => theme.text = c,
                "sub" => theme.sub = c,
                "dim" => theme.dim = c,
                "white" => theme.white = c,
                "line" => theme.line = c,
                "accent" => theme.accent = c,
                "accent_hover" => theme.accent_hover = c,
                "accent_down" => theme.accent_down = c,
                "cyan" => theme.cyan = c,
                "cyan_hover" => theme.cyan_hover = c,
                "off" => theme.off = c,
                "focus" => theme.focus = c,
                "good" => theme.good = c,
                "warn" => theme.warn = c,
                "bad" => theme.bad = c,
                "nav_hover" => theme.nav_hover = c,
                "nav_sel" => theme.nav_sel = c,
                "nav_text" => theme.nav_text = c,
                "nav_icon" => theme.nav_icon = c,
                "nav_hint" => theme.nav_hint = c,
                "banner_text" => theme.banner_text = c,
                "keycap" => theme.keycap = c,
                "hero_tint" => theme.hero_tint = c,
                _ => {}
            }
        }
    }
    Some(ThemeEntry { id, name, theme })
}

fn parse_colour(s: &str) -> Option<Color32> {
    let t = s.trim();
    let hex = t.strip_prefix('#')?;
    let h = |c: u8| -> Option<u8> {
        match c {
            b'0'..=b'9' => Some(c - b'0'),
            b'a'..=b'f' => Some(c - b'a' + 10),
            b'A'..=b'F' => Some(c - b'A' + 10),
            _ => None,
        }
    };
    let b = hex.as_bytes();
    let byte = |i: usize| -> Option<u8> { Some(h(*b.get(i)?)? * 16 + h(*b.get(i + 1)?)?) };
    match b.len() {
        3 => {
            let n = |i: usize| h(*b.get(i)?).map(|v| v * 17);
            Some(Color32::from_rgb(n(0)?, n(1)?, n(2)?))
        }
        6 => Some(Color32::from_rgb(byte(0)?, byte(2)?, byte(4)?)),
        8 => Some(Color32::from_rgba_unmultiplied(byte(0)?, byte(2)?, byte(4)?, byte(6)?)),
        _ => None,
    }
}

fn parse_json_string(text: &str, i: &mut usize) -> Option<String> {
    let bytes = text.as_bytes();
    while *i < bytes.len() && bytes[*i].is_ascii_whitespace() {
        *i += 1;
    }
    if *i >= bytes.len() || bytes[*i] != b'"' {
        return None;
    }
    *i += 1;
    let mut out = String::new();
    while *i < bytes.len() {
        match bytes[*i] {
            b'"' => {
                *i += 1;
                return Some(out);
            }
            b'\\' => {
                *i += 1;
                if *i >= bytes.len() {
                    break;
                }
                match bytes[*i] {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let hex = text.get(*i + 1..*i + 5)?;
                        let code = u32::from_str_radix(hex, 16).ok()?;
                        if let Some(ch) = char::from_u32(code) {
                            out.push(ch);
                        }
                        *i += 4;
                    }
                    other => out.push(other as char),
                }
                *i += 1;
            }
            _ => {
                let ch = text[*i..].chars().next()?;
                out.push(ch);
                *i += ch.len_utf8();
            }
        }
    }
    None
}

/// Every `"key": "string"` pair in a JSON document, in order (any nesting).
fn json_string_pairs(text: &str) -> Vec<(String, String)> {
    let bytes = text.as_bytes();
    let mut pairs = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i] != b'"' {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let Some(key) = parse_json_string(text, &mut i) else { break };
        let mut j = i;
        while j < bytes.len() && bytes[j].is_ascii_whitespace() {
            j += 1;
        }
        if j < bytes.len() && bytes[j] == b':' {
            let mut k = j + 1;
            if let Some(value) = parse_json_string(text, &mut k) {
                pairs.push((key, value));
                i = k;
            }
        }
    }
    pairs
}

/// Every theme found at startup: embedded Midnight/Dora/Mothercore, then any `themes/*.json` beside
/// the exe, in the working directory, or in the crate folder (an entry with the same id replaces
/// an earlier one; new ids are appended).
pub fn catalogue() -> &'static [ThemeEntry] {
    static CATALOGUE: OnceLock<Vec<ThemeEntry>> = OnceLock::new();
    CATALOGUE.get_or_init(|| {
        let mut list: Vec<ThemeEntry> = Vec::new();
        for (id, json) in embedded() {
            if let Some(entry) = parse_theme(json, id) {
                list.push(entry);
            }
        }
        let mut dirs: Vec<PathBuf> = Vec::new();
        if let Ok(exe) = std::env::current_exe()
            && let Some(parent) = exe.parent()
        {
            dirs.push(parent.join("themes"));
        }
        if let Ok(cwd) = std::env::current_dir() {
            dirs.push(cwd.join("themes"));
        }
        dirs.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("themes"));
        for dir in dirs {
            let Ok(rd) = std::fs::read_dir(&dir) else { continue };
            let mut files: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.extension().and_then(|s| s.to_str()).is_some_and(|s| s.eq_ignore_ascii_case("json"))).collect();
            files.sort();
            for path in files {
                let Ok(text) = std::fs::read_to_string(&path) else { continue };
                let Some(entry) = parse_theme(&text, path.file_stem().and_then(|s| s.to_str()).unwrap_or("custom")) else { continue };
                if let Some(slot) = list.iter_mut().find(|e| e.id.eq_ignore_ascii_case(&entry.id)) {
                    *slot = entry;
                } else {
                    list.push(entry);
                }
            }
        }
        list
    })
}

/// `c` at the alpha `a` of 255, as the window's overlays are painted.
pub fn alpha(c: Color32, a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), a)
}

macro_rules! colours {
    ($($name:ident),+ $(,)?) => {
        $(
            /// The current scheme's colour of this name.
            #[allow(dead_code)]
            pub fn $name() -> Color32 {
                current().$name
            }
        )+
    };
}

colours!(
    base,
    side,
    page,
    card,
    card_line,
    field,
    field_hover,
    field_down,
    field_line,
    field_off,
    text,
    sub,
    dim,
    white,
    line,
    accent,
    accent_hover,
    accent_down,
    cyan,
    cyan_hover,
    off,
    focus,
    good,
    warn,
    bad,
    nav_hover,
    nav_sel,
    nav_text,
    nav_icon,
    nav_hint,
    banner_text,
    keycap,
    hero_tint,
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtins_parse_and_midnight_is_default() {
        for (id, json) in embedded() {
            let entry = parse_theme(json, id).expect("theme");
            assert_eq!(entry.id, id);
        }
        assert_eq!(parse_theme(include_str!("../themes/midnight.json"), "midnight").unwrap().theme, MIDNIGHT);
        assert_eq!(parse_theme(include_str!("../themes/dora.json"), "dora").unwrap().theme, DORA);
        assert_eq!(parse_theme(include_str!("../themes/mothercore.json"), "mothercore").unwrap().theme, MOTHERCORE);
        assert!(catalogue().iter().any(|e| e.id == default_id()));
    }

    #[test]
    fn custom_theme_json_overrides_colours() {
        let json = r##"{ "id": "custom", "name": "Custom", "colors": { "base": "#010203", "accent": "#AABBCC", "badge": "#112233" } }"##;
        let entry = parse_theme(json, "custom").unwrap();
        assert_eq!(entry.name, "Custom");
        assert_eq!(entry.theme.base, Color32::from_rgb(1, 2, 3));
        assert_eq!(entry.theme.accent, Color32::from_rgb(0xAA, 0xBB, 0xCC));
        assert_eq!(parse_colour("#abc"), Some(Color32::from_rgb(0xAA, 0xBB, 0xCC)));
    }
}
