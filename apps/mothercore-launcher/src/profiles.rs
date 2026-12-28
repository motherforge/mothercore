//! Launcher profile presets: Series S, Series X, PS5 Pro and Performance.
//!
//! Each profile keeps its tunable hooks in one place so the defaults for PS5 Pro and Performance
//! can be adjusted later without changing the UI or launch plumbing.

/// One profile: its console/device base and its launcher setting hooks.
pub struct ProfileDef {
    pub id: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    /// The `--console` value the runtime receives (existing Xbox values for Series S/X).
    pub base_console: &'static str,
    /// Preset hooks applied when the user selects this profile.
    pub hooks: &'static [(&'static str, &'static str)],
}

pub const SERIES_X: ProfileDef = ProfileDef {
    id: "series-x",
    label: "Series X",
    description: "Existing Xbox Series X behaviour; no preset overrides.",
    base_console: "series-x",
    hooks: &[],
};

pub const SERIES_S: ProfileDef = ProfileDef {
    id: "series-s",
    label: "Series S",
    description: "Existing Xbox Series S behaviour; no preset overrides.",
    base_console: "series-s",
    hooks: &[],
};

/// High-fidelity preset: upscaled 4K-style output with stronger RT/LOD quality. Ultra quality
/// stays off by default; users can still turn it on manually in Advanced.
pub const PS5_PRO: ProfileDef = ProfileDef {
    id: "ps5-pro",
    label: "PS5 Pro",
    description: "High-fidelity profile: upscaled 4K-style output, stronger RT/LOD quality (Ultra quality off by default).",
    base_console: "series-x",
    hooks: &[
        ("resolution", "3840x2160"),
        ("upscaler", "fsr quality"),
        ("frame_rate", "60"),
        ("texture_detail", "full"),
        ("frame_generation", "off"),
        ("quality_ultra", "off"),
    ],
};

/// FPS-first preset: a lower render target and a performance upscaler.
pub const PERFORMANCE: ProfileDef = ProfileDef {
    id: "performance",
    label: "Performance",
    description: "FPS-first profile: lower render target and performance upscaler.",
    base_console: "series-x",
    hooks: &[
        ("resolution", "1920x1080"),
        ("upscaler", "fsr performance"),
        ("frame_rate", "60"),
        ("texture_detail", "1 level down"),
        ("frame_generation", "off"),
        ("quality_ultra", "off"),
    ],
};

pub const PROFILES: [ProfileDef; 4] = [SERIES_S, SERIES_X, PS5_PRO, PERFORMANCE];

pub fn get(id: &str) -> Option<&'static ProfileDef> {
    PROFILES.iter().find(|p| p.id.eq_ignore_ascii_case(id.trim()))
}

pub fn label(id: &str) -> &'static str {
    get(id).map_or("Series X", |p| p.label)
}

/// The base console a preset profile (`PS5 Pro`, `Performance`) drifts to once one of its
/// preset choices no longer matches the current settings: `None` when the profile has no
/// preset hooks or still matches all of them. Keeps the profile key and badge in step with
/// the choices written to `launcher.ini`, the environment and `settings.ini`.
pub fn drifted_base<'a>(id: &str, value: impl Fn(&str) -> &'a str) -> Option<&'static str> {
    let def = get(id)?;
    if def.hooks.is_empty() {
        return None;
    }
    let differs = def.hooks.iter().any(|(key, want)| value(key) != *want);
    differs.then_some(def.base_console)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_are_explicit_and_do_not_relax_gates() {
        assert_eq!(PROFILES.len(), 4);
        for id in ["series-s", "series-x", "ps5-pro", "performance"] {
            let p = get(id).expect("profile");
            assert!(!p.hooks.iter().any(|(k, v)| *k == "resolution" && *v == "1280x720"), "{} must not relax resolution", p.id);
            assert!(!p.hooks.iter().any(|(k, v)| *k == "upscaler" && *v == "fsr ultra performance"), "{} must not relax upscaler", p.id);
            assert!(!p.hooks.iter().any(|(k, _)| *k == "priority"), "{} must not raise priority", p.id);
        }
        assert!(get("ps5-pro").unwrap().hooks.iter().any(|(k, v)| *k == "quality_ultra" && *v == "off"));
        for p in PROFILES {
            assert!(!p.hooks.iter().any(|(k, v)| *k == "quality_ultra" && *v == "on"), "{} must default ultra off", p.id);
        }
        assert_eq!(get("performance").unwrap().base_console, "series-x");
        let perf = get("performance").unwrap();
        assert!(perf.hooks.iter().any(|(k, v)| *k == "upscaler" && *v == "fsr performance"));
        assert!(perf.hooks.iter().any(|(k, v)| *k == "resolution" && *v == "1920x1080"));
    }

    #[test]
    fn a_preset_profile_falls_back_to_its_base_console_when_a_hook_is_customized() {
        let perf: std::collections::BTreeMap<&str, &str> = get("performance").unwrap().hooks.iter().copied().collect();
        let value = |k: &str| perf.get(k).copied().unwrap_or("default");
        assert_eq!(drifted_base("performance", value), None, "preset still matches");
        assert_eq!(drifted_base("series-x", |_| "anything"), None, "no hooks");
        assert_eq!(drifted_base("series-s", |_| "anything"), None, "no hooks");
        let custom = |k: &str| if k == "upscaler" { "dlss ultra quality" } else { value(k) };
        assert_eq!(drifted_base("performance", custom), Some("series-x"));
        let custom = |k: &str| if k == "resolution" { "2560x1440" } else { value(k) };
        assert_eq!(drifted_base("performance", custom), Some("series-x"));
        let pro: std::collections::BTreeMap<&str, &str> = get("ps5-pro").unwrap().hooks.iter().copied().collect();
        let custom = |k: &str| if k == "frame_rate" { "120" } else { pro.get(k).copied().unwrap_or("default") };
        assert_eq!(drifted_base("ps5-pro", custom), Some("series-x"));
    }
}
