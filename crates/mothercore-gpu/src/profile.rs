//! Runtime console/performance profiles: Series S, Series X, PS5 Pro and Performance.
//!
//! Gate parity is enforced for every profile. The old `allow_gate_violations` override is retired:
//! `mothercore run` ignores it, and the session tag stays parity.

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use crate::console::Console;

/// The profile selected for this session. Existing Series S / Series X behaviour maps directly to
/// the Xbox console device types; PS5 Pro and Performance use Series X as their base device.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Profile {
    #[default]
    SeriesX,
    SeriesS,
    Ps5Pro,
    Performance,
}

/// Modular tuning hooks for a profile. Default values can be adjusted here without touching the
/// launcher UI or runtime plumbing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProfileTuning {
    pub id: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    /// The Xbox device type the title is told it runs on.
    pub base_console: &'static str,
    /// Target output/resolution hook (launcher setting value).
    pub resolution: &'static str,
    /// Upscaler preset hook (launcher setting value).
    pub upscaler: &'static str,
    /// Frame-rate target hook.
    pub frame_rate: &'static str,
    /// Texture detail hook.
    pub texture_detail: &'static str,
    /// Frame generation hook.
    pub frame_generation: &'static str,
    /// Stronger RT preset hook (title option, kept for tuning).
    pub rt_quality: &'static str,
    /// LOD bias hook (title option, kept for tuning).
    pub lod_bias: &'static str,
    /// Whether the ultra quality preset is part of this profile's baseline.
    pub quality_ultra: bool,
    /// Whether this is the FPS-first profile.
    pub fps_first: bool,
}

pub const SERIES_X_TUNING: ProfileTuning = ProfileTuning {
    id: "series-x",
    label: "Series X",
    description: "Existing Xbox Series X behaviour; no profile overrides.",
    base_console: "series-x",
    resolution: "default",
    upscaler: "default",
    frame_rate: "60",
    texture_detail: "full",
    frame_generation: "off",
    rt_quality: "default",
    lod_bias: "0",
    quality_ultra: false,
    fps_first: false,
};

pub const SERIES_S_TUNING: ProfileTuning = ProfileTuning {
    id: "series-s",
    label: "Series S",
    description: "Existing Xbox Series S behaviour; no profile overrides.",
    base_console: "series-s",
    resolution: "default",
    upscaler: "default",
    frame_rate: "60",
    texture_detail: "full",
    frame_generation: "off",
    rt_quality: "default",
    lod_bias: "0",
    quality_ultra: false,
    fps_first: false,
};

/// High-fidelity preset: upscaled 4K-style output with stronger RT/LOD quality. Ultra quality
/// stays off by default; it can still be enabled manually.
pub const PS5_PRO_TUNING: ProfileTuning = ProfileTuning {
    id: "ps5-pro",
    label: "PS5 Pro",
    description: "High-fidelity profile: upscaled 4K-style output, stronger RT/LOD quality.",
    base_console: "series-x",
    resolution: "3840x2160",
    upscaler: "fsr quality",
    frame_rate: "60",
    texture_detail: "full",
    frame_generation: "off",
    rt_quality: "high",
    lod_bias: "-1",
    quality_ultra: false,
    fps_first: false,
};

/// FPS-first preset: a lower render target and a performance upscaler.
pub const PERFORMANCE_TUNING: ProfileTuning = ProfileTuning {
    id: "performance",
    label: "Performance",
    description: "FPS-first profile: lower render target and a performance upscaler.",
    base_console: "series-x",
    resolution: "1920x1080",
    upscaler: "fsr performance",
    frame_rate: "60",
    texture_detail: "1 level down",
    frame_generation: "off",
    rt_quality: "low",
    lod_bias: "1",
    quality_ultra: false,
    fps_first: true,
};

impl Profile {
    pub fn parse(value: &str) -> Profile {
        match value.trim().to_ascii_lowercase().as_str() {
            "series-s" | "seriess" => Profile::SeriesS,
            "ps5-pro" | "ps5pro" | "ps5_pro" => Profile::Ps5Pro,
            "performance" | "perf" => Profile::Performance,
            _ => Profile::SeriesX,
        }
    }

    pub fn id(self) -> &'static str {
        self.tuning().id
    }

    pub fn label(self) -> &'static str {
        self.tuning().label
    }

    pub fn tuning(self) -> &'static ProfileTuning {
        match self {
            Profile::SeriesX => &SERIES_X_TUNING,
            Profile::SeriesS => &SERIES_S_TUNING,
            Profile::Ps5Pro => &PS5_PRO_TUNING,
            Profile::Performance => &PERFORMANCE_TUNING,
        }
    }

    pub fn base_console(self) -> Console {
        match self {
            Profile::SeriesS => Console::SeriesS,
            Profile::SeriesX | Profile::Ps5Pro | Profile::Performance => Console::SeriesX,
        }
    }
}

static CURRENT: AtomicU8 = AtomicU8::new(0);
static ALLOW_GATE_VIOLATIONS: AtomicBool = AtomicBool::new(false);

fn encode(profile: Profile) -> u8 {
    match profile {
        Profile::SeriesX => 0,
        Profile::SeriesS => 1,
        Profile::Ps5Pro => 2,
        Profile::Performance => 3,
    }
}

fn decode(v: u8) -> Profile {
    match v {
        1 => Profile::SeriesS,
        2 => Profile::Ps5Pro,
        3 => Profile::Performance,
        _ => Profile::SeriesX,
    }
}

/// Sets the session profile and the explicit gate-violation override. The override defaults to
/// false and is only honoured when the profile is `Performance`.
pub fn set(profile: Profile, allow_gate_violations: bool) {
    CURRENT.store(encode(profile), Ordering::Relaxed);
    ALLOW_GATE_VIOLATIONS.store(allow_gate_violations, Ordering::Relaxed);
}

pub fn current() -> Profile {
    decode(CURRENT.load(Ordering::Relaxed))
}

/// The raw explicit override flag (false by default in every profile).
pub fn allow_gate_violations() -> bool {
    ALLOW_GATE_VIOLATIONS.load(Ordering::Relaxed)
}

/// Whether the non-parity session tag is active: Performance profile plus the explicit override.
/// It only gates Performance preset hooks and tagging; it never relaxes G1-G4 runtime gates.
/// Never true by default.
pub fn gate_violations_active() -> bool {
    current() == Profile::Performance && allow_gate_violations()
}

/// Plain tag written to logs/headers so gate-passing and non-parity runs are never confused.
pub fn session_tag() -> &'static str {
    if gate_violations_active() {
        "gate_violations=true (non-parity)"
    } else {
        "gate_violations=false (parity)"
    }
}

/// The switches that relax a gate, each `non-parity`: they act only with
/// `MOTHERCORE_ALLOW_NON_PARITY=1` set too.
const NON_PARITY_SWITCHES: [&str; 4] = [
    "MOTHERCORE_ASYNC_GEOMETRY",
    "MOTHERCORE_SHADER_REPLACE",
    "MOTHERCORE_LEAVE_OUT",
    "MOTHERCORE_SKIP_CRASHED_PIPELINES",
];

/// Whether an opt-in variable is `1` (the spaces around it left out). `MOTHERCORE_ALLOW_NON_PARITY`
/// and the switches it allows are opt-in only.
pub(crate) fn opt_in_one(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.trim() == "1")
}

/// The [`NON_PARITY_SWITCHES`] that act, given the variables `var` reads: none without the opt-in.
fn non_parity_switches(var: impl Fn(&str) -> Option<String>) -> Vec<&'static str> {
    if !opt_in_one(var("MOTHERCORE_ALLOW_NON_PARITY").as_deref()) {
        return Vec::new();
    }
    let acts = |name: &str| match (name, var(name)) {
        (_, None) => false,
        ("MOTHERCORE_SHADER_REPLACE", Some(v)) => !v.trim().is_empty() && !crate::shader_replace::off_value(&v),
        ("MOTHERCORE_LEAVE_OUT", Some(v)) => !v.trim().is_empty(),
        (_, Some(v)) => opt_in_one(Some(&v)),
    };
    NON_PARITY_SWITCHES.into_iter().filter(|name| acts(name)).collect()
}

/// The `non-parity` switches of this process that act, for the start's console text and log.
pub fn active_non_parity_switches() -> Vec<&'static str> {
    non_parity_switches(|name| std::env::var_os(name).map(|v| v.to_string_lossy().into_owned()))
}

/// Parses `MOTHERCORE_ALLOW_GATE_VIOLATIONS`: only explicit true values enable it.
pub fn env_allow_gate_violations(value: Option<&str>) -> bool {
    matches!(value.map(|v| v.trim().to_ascii_lowercase()).as_deref(), Some("1" | "true" | "on" | "yes"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_parse_and_map_base_console() {
        assert_eq!(Profile::parse("series-s"), Profile::SeriesS);
        assert_eq!(Profile::parse("series-x"), Profile::SeriesX);
        assert_eq!(Profile::parse("ps5-pro"), Profile::Ps5Pro);
        assert_eq!(Profile::parse("performance"), Profile::Performance);
        assert_eq!(Profile::Ps5Pro.base_console(), Console::SeriesX);
        assert_eq!(Profile::Performance.base_console(), Console::SeriesX);
        assert_eq!(Profile::SeriesS.base_console(), Console::SeriesS);
        assert!(!PS5_PRO_TUNING.quality_ultra);
        assert!(!SERIES_X_TUNING.quality_ultra && !SERIES_S_TUNING.quality_ultra && !PERFORMANCE_TUNING.quality_ultra);
        assert!(PERFORMANCE_TUNING.fps_first);
    }

    /// Neither G1 switch (nor the two older ones) acts without the `non-parity` opt-in, and the
    /// opt-in alone turns nothing on.
    #[test]
    fn non_parity_switches_need_the_opt_in() {
        let set = [
            ("MOTHERCORE_ASYNC_GEOMETRY", "1"),
            ("MOTHERCORE_SHADER_REPLACE", "D:\\shaders"),
            ("MOTHERCORE_LEAVE_OUT", "cad3ecfdcdcf2a7d"),
            ("MOTHERCORE_SKIP_CRASHED_PIPELINES", "1"),
        ];
        let with = |allow: Option<&str>, set: &[(&str, &str)]| {
            non_parity_switches(|name| match name {
                "MOTHERCORE_ALLOW_NON_PARITY" => allow.map(str::to_owned),
                _ => set.iter().find(|(n, _)| *n == name).map(|(_, v)| (*v).to_owned()),
            })
        };
        for allow in [None, Some(""), Some("0"), Some("on"), Some("true")] {
            assert!(with(allow, &set).is_empty(), "{allow:?}");
        }
        assert!(with(Some("1"), &[]).is_empty());
        assert!(with(Some("1"), &[("MOTHERCORE_ASYNC_GEOMETRY", "0"), ("MOTHERCORE_SHADER_REPLACE", "off")]).is_empty());
        assert_eq!(with(Some(" 1 "), &set), set.map(|(n, _)| n));
    }

    #[test]
    fn gate_violations_default_off_even_for_performance() {
        set(Profile::Performance, false);
        assert!(!allow_gate_violations());
        assert!(!gate_violations_active());
        assert_eq!(session_tag(), "gate_violations=false (parity)");
        set(Profile::Performance, true);
        assert!(gate_violations_active());
        assert_eq!(session_tag(), "gate_violations=true (non-parity)");
        // The override only applies in Performance mode; other profiles stay parity.
        set(Profile::Ps5Pro, true);
        assert!(!gate_violations_active());
        set(Profile::SeriesX, false);
        assert!(!env_allow_gate_violations(Some("true")) || !gate_violations_active());
        assert!(env_allow_gate_violations(Some("1")));
        assert!(!env_allow_gate_violations(Some("0")));
        assert!(!env_allow_gate_violations(None));
    }
}
