//! PLAY: the choices as the game's own files take them (`settings.ini`, `settings.ini` in the
//! title's data folder), the environment `mothercore.exe` is started with, and the start.

use std::path::{Path, PathBuf};

use crate::paths::{self, Layer};
use crate::settings::Settings;
use crate::system::{self, RES_SIZES};

pub fn has_fsr(layer: Option<&Layer>) -> bool {
    layer.is_some_and(|l| l.bin.join("fsr").join("amd_fidelityfx_loader_dx12.dll").is_file())
}

pub fn has_dlss(layer: Option<&Layer>) -> bool {
    layer.is_some_and(|l| l.bin.join("dlss").join("nvngx_dlss.dll").is_file())
}

/// Whether the Streamline backend can be picked: its files here, and DLSS's frame generation
/// asked for (Streamline makes DLSS's frames, no one else's).
pub fn streamline_usable(s: &Settings, layer: Option<&Layer>) -> bool {
    has_streamline(layer) && s.get("frame_generation").starts_with("dlss ")
}

/// A native-size upscaler choice as Series S made quality (+0x2219650: no room at boot).
pub fn upscaler_for_console(upscaler: &str, series_s: bool) -> String {
    match upscaler.strip_suffix(" native") {
        Some(by) if series_s => format!("{by} quality"),
        _ => upscaler.to_owned(),
    }
}

/// NVIDIA Streamline in `bin\streamline` ([`crate::deps::Set::Streamline`]).
pub fn has_streamline(layer: Option<&Layer>) -> bool {
    layer.is_some_and(|l| l.bin.join("streamline").join("sl.interposer.dll").is_file())
}

/// SDL3 for other pads, in `bin\sdl` ([`crate::deps::Set::Sdl`]).
pub fn has_sdl(layer: Option<&Layer>) -> bool {
    layer.is_some_and(|l| l.bin.join("sdl").join("SDL3.dll").is_file())
}

pub fn has_xess(layer: Option<&Layer>) -> bool {
    layer.is_some_and(|l| l.bin.join("xess").join("libxess_fg.dll").is_file() && l.bin.join("xess").join("libxell.dll").is_file())
}

/// Intel's frame generation's multiplier for a choice of the picker (`xess 2x` to `4x`).
fn xess_factor(choice: &str) -> Option<&'static str> {
    match choice {
        "xess 2x" => Some("2"),
        "xess 3x" => Some("3"),
        "xess 4x" => Some("4"),
        _ => None,
    }
}

pub fn has_agility(layer: Option<&Layer>) -> bool {
    layer.is_some_and(|l| l.bin.join("D3D12").join("D3D12Core.dll").is_file())
}

/// FidelityFX Direct where the game looks for it: the folder `dittosr` beside `mothercore.exe`, or the
/// one a `MOTHERCORE_DITTOSR_PATH` of the player's own variables names.
pub fn has_dittosr(s: &Settings, layer: Option<&Layer>) -> bool {
    let named = s.get("extra").split(';').filter_map(|p| p.split_once('=')).any(|(k, v)| k.trim().eq_ignore_ascii_case("MOTHERCORE_DITTOSR_PATH") && !v.trim().is_empty());
    named || layer.and_then(|l| l.exe.parent()).is_some_and(|d| d.join("dittosr").is_dir())
}

/// An ordered list of `key = value` choices.
pub type Values = Vec<(&'static str, String)>;

/// The output size a resolution choice stands for: `monitor` the screen's own (if the game
/// takes it), `default` none, else the size itself.
pub fn resolution_of(choice: &str, monitor: &str) -> Option<String> {
    match choice {
        "default" | "" => None,
        "monitor" => system::monitor_resolution(monitor),
        size => Some(size.to_owned()),
    }
}

/// `MOTHERCORE_RESOLUTION` for a size the game's own list does not have (the monitor's own,
/// 2560x1600 or 5120x2160): the layer takes any even size in its bounds.
pub fn resolution_variable(choice: &str, monitor: &str) -> Option<String> {
    resolution_of(choice, monitor).filter(|r| !RES_SIZES.contains(&r.as_str()))
}

/// Every render size an upscaler is offered at: the two ultra ones (1.6.4) fell to "off", the
/// upscaler and with it the frame generation's inputs gone.
pub const MODES: [&str; 6] = ["native", "ultra quality", "quality", "balanced", "performance", "ultra performance"];

/// The render sizes the game's own TAA is offered at (`game taa <mode>`): the layer gives it no
/// less than half the output. `game taa` alone is the console's two thirds.
pub const TAA_MODES: [&str; 5] = ["native", "ultra quality", "quality", "balanced", "performance"];

fn mode_of(upscaler: &str, prefix: &str) -> Option<&'static str> {
    let mode = upscaler.strip_prefix(prefix)?;
    MODES.into_iter().find(|m| *m == mode)
}

/// The frame generation choices the game's files hold, as `<generator> <factor>`. Intel's (`xess`) is a
/// variable of its own ([`xess_factor`]).
pub const FRAME_GENERATIONS: [&str; 12] = [
    "dlss 2x", "dlss 3x", "dlss 4x", "dlss 5x", "dlss 6x", "fsr 2x", "mvfg 2x", "mvfg 3x", "mvfg 4x", "mvfg 5x", "mvfg 6x", "ditto 2x",
];

/// The streaming budgets both menus offer, in MB (F10's own list is `stream_budget`'s in
/// `mothercore_hle::settings`).
pub const STREAM_BUDGETS: [&str; 10] = ["2000", "2200", "2500", "2800", "3000", "3500", "3977", "4000", "5000", "6000"];

fn frame_generation(file: &mut Values, choice: &str) {
    let Some((generator, factor)) = choice.split_once(' ').filter(|_| FRAME_GENERATIONS.contains(&choice)) else {
        file.push(("frame_generation", "off".into()));
        return;
    };
    file.push(("frame_generator", generator.into()));
    file.push(("frame_generation", factor.into()));
}

/// The menu's exposure steps; the slider's value goes to the nearest (the first of two as near).
fn exposure(value: &str) -> String {
    const STEPS: [f64; 13] = [-2.0, -1.5, -1.0, -0.75, -0.5, -0.25, 0.0, 0.25, 0.5, 0.75, 1.0, 1.5, 2.0];
    let v: f64 = value.trim().parse().unwrap_or(0.0);
    let mut near = STEPS[0];
    for s in STEPS {
        if (s - v).abs() < (near - v).abs() {
            near = s;
        }
    }
    if near == 0.0 {
        return "default".into();
    }
    // `+0.0#;-0.0#`: one decimal at least, two at most, the sign always.
    let two = format!("{:.2}", near.abs());
    let shown = if two.ends_with('0') { format!("{:.1}", near.abs()) } else { two };
    format!("{}{shown}", if near < 0.0 { '-' } else { '+' })
}

/// What `settings.ini` (`file`) and `settings.ini` (`menu`) of the title's data take.
pub fn menu_choices(s: &Settings, layer: Option<&Layer>) -> (Values, Values) {
    let mut file: Values = Vec::new();
    let menu: Values = Vec::new();
    file.push(("language", if s.get("language") == "auto" { "default".into() } else { s.get("language").into() }));
    // A size the game's list has goes to its file; another (the monitor's own) goes by variable
    // only ([`resolution_variable`]), the file left at the game's own.
    let res = resolution_of(s.get("resolution"), s.get("monitor")).filter(|r| RES_SIZES.contains(&r.as_str()));
    file.push(("resolution", res.unwrap_or_else(|| "default".into())));
    // The menu's own steps go to the file (F10 can change them); any other rate is a variable.
    let rate = rate_choice(s.get("frame_rate")).filter(|r| RATE_STEPS.contains(r));
    file.push(("frame_rate", rate.map_or_else(|| "default".into(), |r| r.to_string())));
    // A DLSS or FidelityFX Direct choice with its library not here (the DLL not fetched, or another card
    // now): the same mode by FSR.
    let mut up = upscaler_for_console(s.get("upscaler"), s.get("console") == "series-s");
    if let Some(mode) = mode_of(&up, "dlss ").filter(|_| !has_dlss(layer)).or_else(|| mode_of(&up, "dittosr ").filter(|_| !has_dittosr(s, layer))) {
        up = format!("fsr {mode}");
    }
    let chosen = if let Some(mode) = mode_of(&up, "dlss ") {
        Some(("dlss", mode))
    } else if let Some(mode) = mode_of(&up, "dittosr ") {
        Some(("dittosr", mode))
    } else if let Some(mode) = mode_of(&up, "fsr ") {
        has_fsr(layer).then_some(("fsr", mode))
    } else if up == "default" || mode_of(&up, "default ").is_some() {
        // F10's default: DLSS where the card has it, else FSR.
        (has_dlss(layer) || has_fsr(layer)).then_some(("default", mode_of(&up, "default ").unwrap_or("default")))
    } else {
        None
    };
    if let Some((by, mode)) = chosen {
        file.push(("upscaler", by.into()));
        file.push(("upscaler_mode", mode.into()));
        file.push(("upscaler_sharpening", s.get("sharpening").into()));
        frame_generation(&mut file, s.get("frame_generation"));
    } else {
        // The game's own TAA, at a chosen render size or (default) the console's.
        file.push(("upscaler", "off".into()));
        let mode = mode_of(&up, "game taa ").filter(|m| TAA_MODES.contains(m));
        file.push(("upscaler_mode", mode.unwrap_or("default").into()));
        file.push(("frame_generation", "off".into()));
    }
    file.push(("exposure", exposure(s.get("exposure"))));
    file.push(("texture_detail", s.get("texture_detail").into()));
    file.push(("texture_upgrades_a_frame", s.get("texture_upgrades").into()));
    file.push(("first_person", s.get("first_person").into()));
    // V-Sync: the F10 menu's own switch (each present waits for the screen's refresh).
    file.push(("vsync", s.get("vsync").into()));
    // Shared launcher/F10/runtime schema in `settings.ini` (`[layer]`): profile,
    // overlay mode (Full=classic, Medium=wide, Small=mini) and whether the panel shows at start.
    file.push(("profile", effective_console(s)));
    file.push(("overlay_style", overlay_style_of(s.get("overlay_style")).into()));
    file.push(("perf_overlay", if s.on("perf_panel") { "1" } else { "0" }.into()));
    let menu_style = match s.get("menu_style") {
        "modern" | "rust" => "modern",
        _ => "new",
    };
    file.push(("menu_style", menu_style.into()));
    // The game's full screen is the borderless window: the file, and F10's row, know these two.
    file.push(("display_mode", if s.get("window_mode") == "windowed" { "windowed" } else { "borderless" }.into()));
    // One switch, `hdr`: off is written too, so that nothing older in the file leaves it on.
    file.push(("hdr", if s.on("hdr") { "on" } else { "off" }.into()));
    file.push(("stream_budget", stream_budget(s.get("stream_budget")).map_or_else(|| "default".into(), |mb| mb.to_string())));
    file.push(("weather_fix", if s.on("weather_fix") { "on" } else { "default" }.into()));
    file.push(("prompts", s.get("prompts").into()));
    file.push(("controls", s.get("input").into()));
    file.push(("ds_triggers", match s.get("ds_triggers") { "on" => "1", "off" => "0", _ => "auto" }.into()));
    // Streamline only where it can run: its files here and DLSS's frame generation asked for.
    file.push(("fg_backend", if streamline_usable(s, layer) && s.get("fg_backend") == "streamline" { "streamline" } else { "ngx" }.into()));
    (file, menu)
}

/// What a Play writes to `settings.ini` and to `settings.ini`: [`menu_choices`], and with the
/// Ultra quality switch on its levels. Ultra only while the switch is on: turned off, [`ultra_off`]
/// put the options back once, so that a level chosen on the Game options page (or in F10) stays.
pub fn file_choices(s: &Settings, layer: Option<&Layer>) -> (Values, Values) {
    let (mut file, menu) = menu_choices(s, layer);
    if s.on("quality_ultra") {
        file.extend(ultra_values(true, ""));
    }
    (file, menu)
}

/// The title's quality options that have an `ultra` level (settings.ini's [untested] page), as
/// the launcher's experimental ultra quality sets them.
pub const ULTRA_KEYS: &[&str] = &[
    "directional_shadow_quality", "global_illumination_quality", "lighting_quality", "local_shadow_quality",
    "mirror_quality", "particle_quality", "reflection_quality", "subsurface_scatter_quality", "tessellation",
    "volumetrics_quality", "water_quality", "alpha_transmission", "bvh_quality", "decal_quality",
    "deepsurface_quality", "fur_display_quality", "hair_gpu_memory_budget", "hair_simulation_quality",
    "texture_streaming_quality", "people_texture_limit", "people_props_texture_limit", "pom_quality",
    "rt_directional_shadows", "rt_local_shadows", "shadow_alpha_shadow_quality", "shadow_grass_shadows",
    "shadow_soft_shadows", "tree_quality", "imposter_quality", "vehicle_texture_limit",
    "volumetrics_lighting_quality", "water_lighting_quality", "water_simulation_quality",
    "water_surface_wave_sim_quality", "water_tessellation_quality", "weapon_texture_limit", "timecycle_quality",
];

/// The ultra quality switch as settings.ini lines: on, every option of [`ULTRA_KEYS`] at `ultra`;
/// off, back to `default` (the title's own) only those that `current` (the file now) has at
/// `ultra`, so that an option set by hand in F10 to another level stays as it is.
fn ultra_values(on: bool, current: &str) -> Values {
    let at_ultra = |k: &str| {
        current.lines().rev().find_map(|l| {
            let (key, value) = l.split_once('=')?;
            key.trim().eq_ignore_ascii_case(k).then(|| value.trim().eq_ignore_ascii_case("ultra"))
        }) == Some(true)
    };
    ULTRA_KEYS
        .iter()
        .filter(|k| on || at_ultra(k))
        .map(|&k| (k, if on { "ultra" } else { "default" }.to_owned()))
        .collect()
}

/// The launcher's record, in the title's data folder, of the values it last wrote to
/// `settings.ini` and `settings.ini` at a Play ([`to_write`]).
const WRITTEN: &str = "launcher_written.ini";

/// Of `values` (for the file `name`, `settings` or `menu`), those to write at a Play: each that
/// differs from what the launcher wrote at the last one (`before`, [`WRITTEN`]'s text), or that
/// the file (`now`, its text) has no line for. A value the launcher's pages did not change is
/// left as the file has it, so that a change made in F10 since stays.
fn to_write(name: &str, values: &Values, before: &str, now: &str) -> Values {
    values
        .iter()
        .filter(|(k, v)| {
            crate::options::value_in(before, &format!("{name}.{k}")).as_deref() != Some(v.as_str())
                || crate::options::value_in(now, k).is_none()
        })
        .cloned()
        .collect()
}

/// What `controls.ini` takes of the launcher's choices: the mouse's sensitivity and its Y axis,
/// as F10's values have them (`1`, not `1.0`).
pub fn controls_choices(s: &Settings) -> Values {
    let sens = match s.get("mouse_sens") {
        "1.0" => "1",
        "2.0" => "2",
        v => v,
    };
    vec![("sensitivity", sens.to_owned()), ("invert_y", if s.on("invert_y") { "1" } else { "0" }.to_owned())]
}

/// [`WRITTEN`]'s text for the values of a Play.
fn written_text(file: &Values, menu: &Values, controls: &Values) -> String {
    let mut out = String::from("; What the Mothercore launcher last wrote to settings.ini and controls.ini (it writes a\r\n; value again only when its pages change it, so that a change made in F10 stays).\r\n");
    for (name, values) in [("settings", file), ("menu", menu), ("controls", controls)] {
        for (k, v) in values {
            out.push_str(&format!("{name}.{k} = {v}\r\n"));
        }
    }
    out
}

/// `key`'s value in the file (`now`) where F10 changed it since the launcher wrote it at the last
/// Play (as [`WRITTEN`]'s text, `before`, has it).
fn changed_in_f10(name: &str, key: &str, before: &str, now: &str) -> Option<String> {
    let was = crate::options::value_in(before, &format!("{name}.{key}"))?;
    let is = crate::options::value_in(now, key)?;
    (!is.eq_ignore_ascii_case(&was)).then_some(is)
}

/// The launcher's choices F10 changed since the last Play, as the launcher keeps them: from
/// [`WRITTEN`]'s text (`before`), `settings.ini`'s and `settings.ini`'s (`settings`, `menu`);
/// `dlss`, whether a DLSS choice can be kept. Nothing before a Play of a launcher that keeps the
/// record (who changed what is not known then).
pub fn f10_changes(before: &str, settings: &str, menu: &str, controls: &str, dlss: bool) -> Vec<(&'static str, String)> {
    let mut out: Vec<(&'static str, String)> = Vec::new();
    match changed_in_f10("controls", "sensitivity", before, controls).as_deref() {
        Some("1") => out.push(("mouse_sens", "1.0".into())),
        Some("2") => out.push(("mouse_sens", "2.0".into())),
        Some(v) => out.push(("mouse_sens", v.to_owned())),
        None => {}
    }
    match changed_in_f10("controls", "invert_y", before, controls).as_deref() {
        Some("1") => out.push(("invert_y", "on".into())),
        Some("0") => out.push(("invert_y", "off".into())),
        _ => {}
    }
    let st = |k: &str| changed_in_f10("settings", k, before, settings);
    let mn = |k: &str| changed_in_f10("menu", k, before, menu);
    let now = |k: &str| crate::options::value_in(settings, k);
    for (file_key, key) in [
        ("vsync", "vsync"),
        ("first_person", "first_person"),
        ("texture_detail", "texture_detail"),
        ("texture_upgrades_a_frame", "texture_upgrades"),
        ("upscaler_sharpening", "sharpening"),
    ] {
        if let Some(v) = st(file_key) {
            out.push((key, v));
        }
    }
    if let Some(v) = st("language") {
        out.push(("language", if v == "default" { "auto".into() } else { v }));
    }
    if let Some(v) = st("resolution") {
        out.push(("resolution", if v == "default" { "default".into() } else { v }));
    }
    // F10's caps, and its default (the game's own rate).
    if let Some(v) = st("frame_rate").filter(|v| v == "default" || v.parse().is_ok_and(|r| RATE_STEPS.contains(&r))) {
        out.push(("frame_rate", v));
    }
    if let Some(v) = st("profile").or_else(|| mn("profile")).or_else(|| mn("console")) {
        if let Some(p) = crate::play::normalize_profile(&v) {
            out.push(("console", p.to_owned()));
        }
    }
    if let Some(v) = st("overlay_style").or_else(|| mn("overlay_style")) {
        out.push(("overlay_style", overlay_style_of(&v).into()));
    }
    if let Some(v) = st("menu_style").or_else(|| mn("style")) {
        let style = match v.to_ascii_lowercase().as_str() {
            "modern" | "rust" => "modern",
            _ => "new",
        };
        out.push(("menu_style", style.into()));
    }
    if let Some(v) = st("perf_overlay").or_else(|| mn("perf_overlay")) {
        let lower = v.to_ascii_lowercase();
        match lower.as_str() {
            "1" | "on" | "true" | "yes" | "medium" => out.push(("perf_panel", "on".into())),
            "0" | "off" | "false" | "no" => out.push(("perf_panel", "off".into())),
            "mini" | "small" => {
                out.push(("perf_panel", "on".into()));
                out.push(("overlay_style", "mini".into()));
            }
            _ => {}
        }
    }
    if st("upscaler").is_some() || st("upscaler_mode").is_some() {
        let mode = now("upscaler_mode").filter(|m| MODES.contains(&m.as_str()));
        match (now("upscaler").as_deref(), mode) {
            (Some("off"), mode) => out.push((
                "upscaler",
                // Below half the layer gives half, performance.
                mode.map_or_else(
                    || "game taa".into(),
                    |m| format!("game taa {}", if TAA_MODES.contains(&m.as_str()) { m.as_str() } else { "performance" }),
                ),
            )),
            (Some("default"), None) => out.push(("upscaler", "default".into())),
            (Some("default"), Some(mode)) => out.push(("upscaler", format!("default {mode}"))),
            // With its mode at default an upscaler renders at the layer's own size, performance.
            (Some(by @ ("fsr" | "dlss" | "dittosr")), mode) if by != "dlss" || dlss => {
                out.push(("upscaler", format!("{by} {}", mode.as_deref().unwrap_or("performance"))));
            }
            _ => {}
        }
    }
    if st("frame_generation").is_some() || st("frame_generator").is_some() {
        match (now("frame_generation").as_deref(), now("frame_generator")) {
            (Some("off" | "default"), _) => out.push(("frame_generation", "off".into())),
            (Some(factor), by) => {
                // The default generator is DLSS's where the card has it, else FSR's, which makes one
                // picture to each frame whatever is asked, as FidelityFX Direct's does.
                let by = by.filter(|b| b != "default").unwrap_or_else(|| if dlss { "dlss" } else { "fsr" }.to_owned());
                let choice = if matches!(by.as_str(), "fsr" | "ditto") { format!("{by} 2x") } else { format!("{by} {factor}") };
                if FRAME_GENERATIONS.contains(&choice.as_str()) && (by != "dlss" || dlss) {
                    out.push(("frame_generation", choice));
                }
            }
            _ => {}
        }
    }
    for (file_key, key) in [("prompts", "prompts"), ("controls", "input"), ("fg_backend", "fg_backend")] {
        if let Some(v) = st(file_key).or_else(|| mn(file_key)) {
            out.push((key, v));
        }
    }
    match st("hdr").as_deref() {
        Some("on" | "1") => out.push(("hdr", "on".into())),
        Some(_) => out.push(("hdr", "off".into())),
        None => {}
    }
    if let Some(v) = st("weather_fix") {
        out.push(("weather_fix", if matches!(v.as_str(), "on" | "1") { "on" } else { "off" }.into()));
    }
    match st("display_mode").as_deref() {
        Some(v @ ("windowed" | "borderless")) => out.push(("window_mode", v.to_owned())),
        _ => {}
    }
    match st("ds_triggers").as_deref() {
        Some("auto") => out.push(("ds_triggers", "auto".into())),
        Some("1") => out.push(("ds_triggers", "on".into())),
        Some("0") => out.push(("ds_triggers", "off".into())),
        _ => {}
    }
    if let Some(v) = st("stream_budget") {
        out.push(("stream_budget", stream_budget(&v).map_or_else(|| "default".into(), |mb| mb.to_string())));
    }
    out
}

/// What the file already had of the three choices the launcher began to write there with the settings
/// cleanup, for a record ([`WRITTEN`]'s text, `before`) from before that: HDR turned on in F10 (or by the
/// old `output` switch where `hdr` said nothing), the weather fix turned on there, and F10's streaming
/// budget where the launcher chose none. Without this the launcher's first write would undo them, never
/// having shown them.
pub fn first_shared(before: &str, settings: &str, s: &Settings) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    let unwritten = |key: &str| !before.is_empty() && crate::options::value_in(before, &format!("settings.{key}")).is_none();
    let now = |key: &str| crate::options::value_in(settings, key).map(|v| v.to_ascii_lowercase());
    if unwritten("hdr") {
        match now("hdr").as_deref() {
            Some("on") => out.push(("hdr", "on".to_owned())),
            None | Some("default") if now("output").as_deref() == Some("1") => out.push(("hdr", "on".to_owned())),
            _ => {}
        }
    }
    if unwritten("weather_fix") && matches!(now("weather_fix").as_deref(), Some("on" | "1")) {
        out.push(("weather_fix", "on".to_owned()));
    }
    if unwritten("stream_budget")
        && s.get("stream_budget") == "default"
        && let Some(mb) = now("stream_budget").and_then(|v| stream_budget(&v))
    {
        out.push(("stream_budget", mb.to_string()));
    }
    out
}

/// [`first_shared`] for `s`'s title in `layer`'s data folder.
pub fn first_shared_of(layer: &Layer, s: &Settings) -> Vec<(&'static str, String)> {
    let Some(id) = crate::paths::title_id(s.get("game_dir")) else { return Vec::new() };
    let data = layer.home.join("data").join(id);
    first_shared(&crate::options::read_text(&data.join(WRITTEN)), &crate::options::read_text(&data.join("settings.ini")), s)
}

/// The overlay's style as the game's files and `MOTHERCORE_OVERLAY_STYLE` keep it (`classic`,
/// `wide`, `mini`) from a value of the launcher's or of F10's: `medium` and `small` as F10 named
/// them, and `steam`, Medium's value until 0.3.6-beta, which a `launcher.ini` of that time still
/// holds. Anything else is `classic`.
pub fn overlay_style_of(value: &str) -> &'static str {
    match value.trim().to_ascii_lowercase().as_str() {
        "wide" | "medium" | "steam" => "wide",
        "mini" | "small" => "mini",
        _ => "classic",
    }
}

/// The console profile in effect for `s`: a preset profile (`PS5 Pro`, `Performance`) whose
/// preset choices were customized counts as its base console (`Series X`), so the launcher
/// ini, the game's `settings.ini` and the environment never disagree about the profile.
pub fn effective_console(s: &Settings) -> String {
    let cur = s.get("console");
    crate::profiles::drifted_base(cur, |key| s.get(key)).unwrap_or(cur).to_owned()
}

/// The canonical launcher profile id from a shared/F10 value.
pub(crate) fn normalize_profile(value: &str) -> Option<&'static str> {
    match value.trim().to_ascii_lowercase().as_str() {
        "series-x" | "seriesx" => Some("series-x"),
        "series-s" | "seriess" => Some("series-s"),
        "ps5-pro" | "ps5pro" | "ps5_pro" => Some("ps5-pro"),
        "performance" | "perf" => Some("performance"),
        _ => None,
    }
}

/// [`f10_changes`] for `game_dir`'s title in `layer`'s data folder.
pub fn f10_changes_of(layer: &Layer, game_dir: &str, dlss: bool) -> Vec<(&'static str, String)> {
    let Some(id) = crate::paths::title_id(game_dir) else { return Vec::new() };
    let data = layer.home.join("data").join(id);
    // Read as the game reads the files: one saved as UTF-16 or with a byte that is no UTF-8 is
    // text too, not a file with nothing in it that F10 changed nothing in.
    let read = |name: &str| crate::options::read_text(&data.join(name));
    let controls = crate::options::read_text(&crate::options::controls_path(layer));
    let settings = read("settings.ini");
    f10_changes(&read(WRITTEN), &settings, &settings, &controls, dlss)
}

/// Whether any file F10 writes (`settings.ini`, `settings.ini`, `controls.ini`) was touched
/// after the launcher last saved `launcher_ini`: an F10 change ([`f10_changes`]) is taken only
/// then, so a choice made in the launcher more recently is not overwritten by the older in-game
/// state (that choice reaches `settings.ini` at the next Play instead, as [`to_write`] writes
/// what the launcher changed). With no launcher ini yet there is nothing newer to protect; with
/// no in-game file there is nothing to take.
pub fn f10_newer_than(layer: &Layer, game_dir: &str, launcher_ini: &std::path::Path) -> bool {
    let Some(id) = crate::paths::title_id(game_dir) else { return false };
    let modified = |p: &std::path::Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    let Some(saved) = modified(launcher_ini) else { return true };
    let data = layer.home.join("data").join(id);
    [data.join("settings.ini"), crate::options::controls_path(layer)]
        .iter()
        .filter_map(|p| modified(p))
        .any(|t| t > saved)
}

/// Whether [`WRITTEN`] holds every value the launcher's choices (`s`) give the game's files: each
/// choice made on the launcher's pages since reached them (it writes them at each save,
/// [`sync_files`], and at each Play). Then a file value that differs from the record is one F10
/// wrote after the launcher last wrote that key ([`f10_changes`]), and taking it overwrites no newer
/// launcher choice, however the times of the files and of the launcher's ini fall
/// ([`f10_newer_than`]). With no record (no title id, no save or Play yet) nothing is known.
pub fn launcher_in_sync(s: &Settings, layer: &Layer) -> bool {
    let Some(id) = crate::paths::title_id(s.get("game_dir")) else { return false };
    let kept = crate::options::read_text(&layer.home.join("data").join(id).join(WRITTEN));
    let (file, menu) = file_choices(s, Some(layer));
    let controls = controls_choices(s);
    [("settings", &file), ("menu", &menu), ("controls", &controls)].iter().all(|(name, values)| {
        values.iter().all(|(k, v)| crate::options::value_in(&kept, &format!("{name}.{k}")).as_deref() == Some(v.as_str()))
    })
}

/// The ultra quality switch turned off: the options it put at `ultra` back to the title's own,
/// in the `settings.ini` of `game_dir`'s title (nothing where its id is not known).
pub fn ultra_off(layer: &Layer, game_dir: &str) -> std::io::Result<()> {
    let Some(id) = crate::paths::title_id(game_dir) else { return Ok(()) };
    let data = layer.home.join("data").join(id);
    let ini = data.join("settings.ini");
    let Some(now) = crate::options::read_existing(&ini)? else { return Ok(()) };
    let back = ultra_values(false, &now);
    if back.is_empty() {
        return Ok(());
    }
    set_ini_values(&ini, &back)?;
    forget_written(&data.join(WRITTEN), "settings", &back)
}

/// [`WRITTEN`]'s lines for `values` of the file `name` taken out of it. A value put back by
/// another way than a Play ([`ultra_off`]) is no longer what the record says the launcher wrote:
/// left in it, the next Play would take the file's value for a choice made since and not write
/// the value again (the ultra levels, turned on once more, would stay at `default`).
fn forget_written(record: &Path, name: &str, values: &Values) -> std::io::Result<()> {
    let Some(text) = crate::options::read_existing(record)? else { return Ok(()) };
    let gone: Vec<String> = values.iter().map(|(k, _)| format!("{name}.{k}")).collect();
    let kept: Vec<&str> = text.lines().filter(|l| !ini_key(l).is_some_and(|key| gone.iter().any(|g| g.eq_ignore_ascii_case(key)))).collect();
    if kept.len() == text.lines().count() {
        return Ok(());
    }
    let mut out = kept.join("\r\n");
    out.push_str("\r\n");
    std::fs::write(record, out)
}

/// The translator's version the shader cache keys on, as `mothercore.exe shader-key` says it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShaderKey {
    /// `manifest <baseline>.<epoch>` (the release check's manifest), or `sources <digest>`
    /// (every program keyed on the translator's sources): what the launcher keeps of the last
    /// start (`shaders_seen`).
    pub version: String,
    /// The programs of the release check's corpus.
    pub programs: usize,
    /// The programs whose output changed at each epoch.
    pub changed: Vec<(u32, usize)>,
}

/// What `layer`'s `mothercore.exe shader-key` says; `None` where it cannot be asked (an older
/// executable).
pub fn shader_key(layer: &Layer) -> Option<ShaderKey> {
    use std::os::windows::process::CommandExt;
    let out = paths::helper_output(std::process::Command::new(&layer.exe).arg("shader-key").creation_flags(0x0800_0000)).ok()?;
    if !out.status.success() {
        return None;
    }
    parse_shader_key(&String::from_utf8_lossy(&out.stdout))
}

/// `mothercore.exe shader-key`'s lines (other lines, the D3D12 runtime's among them, passed over).
fn parse_shader_key(text: &str) -> Option<ShaderKey> {
    let mut key = ShaderKey::default();
    for line in text.lines().map(str::trim) {
        if let Some(version) = line.strip_prefix("key ") {
            key.version = version.to_owned();
        } else if let Some(n) = line.strip_prefix("programs ") {
            key.programs = n.parse().ok()?;
        } else if let Some(list) = line.strip_prefix("changed") {
            for pair in list.split_whitespace() {
                let (epoch, n) = pair.split_once(':')?;
                key.changed.push((epoch.parse().ok()?, n.parse().ok()?));
            }
        }
    }
    (!key.version.is_empty()).then_some(key)
}

/// Whether the start after `seen` (the version of the last start, `shaders_seen`; empty before
/// the first) translates enough shaders again to say so: every one where the cache keys on the
/// sources or the manifest's series is another, else those whose output changed at an epoch
/// after the one seen, said where they are at least a twentieth of the corpus (some of the
/// game's ~26,000 programs translated again take seconds, not minutes). A host the release
/// check did not translate for (`mothercore shader-manifest`'s profiles) translates everything
/// again whenever the sources change, which this cannot tell.
pub fn shaders_notice(seen: &str, now: &ShaderKey) -> bool {
    if seen == now.version {
        return false;
    }
    let manifest = |v: &str| v.strip_prefix("manifest ")?.split_once('.').map(|(b, e)| (b.to_owned(), e.to_owned()));
    let (Some((base, _)), Some((seen_base, seen_epoch))) = (manifest(&now.version), manifest(seen)) else {
        return true;
    };
    let Ok(seen_epoch) = seen_epoch.parse::<u32>() else { return true };
    if base != seen_base {
        return true;
    }
    let changed: usize = now.changed.iter().filter(|(e, _)| *e > seen_epoch).map(|(_, n)| n).sum();
    changed * 20 >= now.programs.max(1)
}

/// Backups of the saves kept, the newest.
const SAVE_BACKUPS: usize = 5;

/// The title's saves (`data\<title>\saves` and `storage`) copied into
/// `backups\saves-<stamp>` before a start; the oldest beyond [`SAVE_BACKUPS`] removed.
/// Nothing when there are no saves yet. The saves are small (a few MB).
pub fn backup_saves(data: &Path, backups: &Path, stamp: &str) -> std::io::Result<Option<PathBuf>> {
    let to = copy_saves(data, backups, stamp)?;
    if to.is_some() {
        prune_backups(backups)?;
    }
    Ok(to)
}

/// The title's saves (`saves` and `storage` of `data`) copied into `backups\saves-<stamp>`;
/// nothing when there are none.
fn copy_saves(data: &Path, backups: &Path, stamp: &str) -> std::io::Result<Option<PathBuf>> {
    let parts: Vec<&str> = SAVE_PARTS.into_iter().filter(|p| data.join(p).is_dir()).collect();
    if parts.is_empty() {
        return Ok(None);
    }
    let to = backups.join(format!("saves-{stamp}"));
    for p in &parts {
        copy_tree(&data.join(p), &to.join(p))?;
    }
    Ok(Some(to))
}

/// The backups of the saves beyond [`SAVE_BACKUPS`], the oldest, removed.
fn prune_backups(backups: &Path) -> std::io::Result<()> {
    let mut kept: Vec<PathBuf> = std::fs::read_dir(backups)?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_dir() && p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("saves-")))
        .collect();
    kept.sort();
    while kept.len() > SAVE_BACKUPS {
        let _ = std::fs::remove_dir_all(kept.remove(0));
    }
    Ok(())
}

/// What of a title's data folder is its saves: the saves themselves and its persistent local
/// storage.
const SAVE_PARTS: [&str; 2] = ["saves", "storage"];

/// The folder holding the title's saves (its `saves` folder in it) that a folder picked to
/// import from stands for: a backup (`backups\saves-<stamp>`), a title's data folder, another
/// install (Mothercore or a fork: `data\<title>`), its `data` folder, or the `saves` folder itself.
pub fn saves_source(picked: &Path, title: &str) -> Option<PathBuf> {
    let base = match picked.file_name() {
        Some(n) if n.eq_ignore_ascii_case("saves") => picked.parent()?,
        _ => picked,
    };
    [base.to_path_buf(), base.join(title), base.join("data").join(title)].into_iter().find(|c| c.join("saves").is_dir())
}

/// The saves of `from` (a [`saves_source`]) put in place of the title's in `data`, after those
/// are copied into `backups\saves-<stamp>`. Each part goes in whole, copied beside and then
/// renamed over: a merge could keep a container's newer version (the highest wins,
/// `xgamesave`) over the one imported. A part `from` lacks stays as it is. The backups beyond
/// [`SAVE_BACKUPS`] are pruned after the import, since `from` may be one of them. The backup
/// made, if there were saves to keep.
pub fn replace_saves(from: &Path, data: &Path, backups: &Path, stamp: &str) -> std::io::Result<Option<PathBuf>> {
    let kept = copy_saves(data, backups, stamp)?;
    for p in SAVE_PARTS {
        let source = from.join(p);
        if !source.is_dir() {
            continue;
        }
        let new = data.join(format!("{p}.import"));
        if new.exists() {
            std::fs::remove_dir_all(&new)?;
        }
        copy_tree(&source, &new)?;
        let to = data.join(p);
        if to.exists() {
            std::fs::remove_dir_all(&to)?;
        }
        std::fs::rename(&new, &to)?;
    }
    if kept.is_some() {
        prune_backups(backups)?;
    }
    Ok(kept)
}

fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)? {
        let e = e?;
        let path = e.path();
        if path.is_dir() {
            copy_tree(&path, &to.join(e.file_name()))?;
        } else {
            std::fs::copy(&path, to.join(e.file_name()))?;
        }
    }
    Ok(())
}

/// The frame-rate caps the title's menu (F10) and `settings.ini` take.
const RATE_STEPS: [u32; 5] = [30, 40, 60, 120, 240];
/// The frame-rate caps the launcher offers: any whole number between.
pub const RATE_RANGE: std::ops::RangeInclusive<u32> = 15..=240;

/// The frame-rate cap a settings value asks for, within [`RATE_RANGE`]; 60 for anything else.
pub fn frame_rate(value: &str) -> u32 {
    value.trim().parse::<u32>().ok().filter(|r| RATE_RANGE.contains(r)).unwrap_or(60)
}

/// The cap a settings value asks for; `None` for `default`, the game's own rate.
pub fn rate_choice(value: &str) -> Option<u32> {
    (value.trim() != "default").then(|| frame_rate(value))
}

/// The key of a `key = value` line of an ini file; `None` for a comment, a `[section]` header or
/// any other line.
fn ini_key(line: &str) -> Option<&str> {
    let t = line.trim().trim_start_matches('\u{FEFF}');
    if t.starts_with([';', '#', '[']) {
        return None;
    }
    t.split_once('=').map(|(k, _)| k.trim())
}

/// `values` set in the ini file at `path`, every other line kept: the last line of a key,
/// wherever it is, replaced (case ignored), a key with none put with the root keys. UTF-8 with no
/// byte-order mark. A file that would not change is not written (one made read-only by hand stays
/// as it is). The file is read as the game reads it (UTF-16 too, a byte that is no text replaced)
/// and one that is there but cannot be read is left as it is.
///
/// The game takes the file as one list of lines whatever its `[sections]`, the last line of a key
/// counting (`mothercore_hle::settings`, its menu's save replaces that line too): a value put above
/// the `[picture]` line of the same key, which the game's own default file has, would never be read.
pub fn set_ini_values(path: &Path, values: &Values) -> std::io::Result<()> {
    if values.is_empty() {
        return Ok(());
    }
    let old = crate::options::read_existing(path)?;
    let mut lines: Vec<String> = old.as_deref().map(|t| t.lines().map(str::to_owned).collect()).unwrap_or_default();
    for (k, v) in values {
        let line = format!("{k} = {v}");
        match lines.iter().rposition(|l| ini_key(l).is_some_and(|key| key.eq_ignore_ascii_case(k))) {
            Some(i) => lines[i] = line,
            None => {
                // Root keys belong above the first `[section]` header so they are never
                // accidentally placed under `[picture]` or `[untested]`, right before any trailing
                // blank line ahead of it.
                let mut pos = lines.iter().position(|l| l.trim_start().starts_with('[')).unwrap_or(lines.len());
                while pos > 0 && lines[pos - 1].trim().is_empty() {
                    pos -= 1;
                }
                lines.insert(pos, line);
            }
        }
    }
    let mut text = lines.join("\r\n");
    text.push_str("\r\n");
    if old.as_deref() == Some(text.as_str()) {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, text)
}

/// The variable the game takes each choice [`menu_choices`] writes to its files by, for a Play with
/// no title id to find those files by (`upscaler_mode` goes as `MOTHERCORE_UPSCALER_SCALE`, in
/// [`environment`], and `stream_budget` on the command line, in [`arguments`];
/// `texture_upgrades_a_frame` is the title's own option, with no variable).
const FILE_VARIABLES: &[(&str, &str)] = &[
    ("profile", "MOTHERCORE_PROFILE"),
    ("overlay_style", "MOTHERCORE_OVERLAY_STYLE"),
    ("menu_style", "MOTHERCORE_MENU_STYLE"),
    ("style", "MOTHERCORE_MENU_STYLE"),
    ("language", "MOTHERCORE_LANGUAGE"),
    ("resolution", "MOTHERCORE_RESOLUTION"),
    ("upscaler", "MOTHERCORE_UPSCALER"),
    ("frame_rate", "MOTHERCORE_FRAME_RATE"),
    ("hdr", "MOTHERCORE_HDR"),
    ("upscaler_sharpening", "MOTHERCORE_SHARPENING"),
    ("exposure", "MOTHERCORE_EXPOSURE"),
    ("frame_generation", "MOTHERCORE_FRAME_GENERATION"),
    ("frame_generator", "MOTHERCORE_FRAME_GENERATOR"),
    ("texture_detail", "MOTHERCORE_TEXTURE_DETAIL"),
    ("first_person", "MOTHERCORE_FIRST_PERSON"),
    ("vsync", "MOTHERCORE_VSYNC"),
    ("display_mode", "MOTHERCORE_DISPLAY_MODE"),
    ("prompts", "MOTHERCORE_PROMPTS"),
    ("controls", "MOTHERCORE_CONTROLS"),
    ("ds_triggers", "MOTHERCORE_DS_TRIGGERS"),
    ("perf_overlay", "MOTHERCORE_PERF_OVERLAY"),
    ("fg_backend", "MOTHERCORE_FG_BACKEND"),
    ("weather_fix", "MOTHERCORE_WEATHER_FIX"),
];

/// The switches of `mothercore.exe` that relax a gate (`mothercore_gpu::profile`): `non-parity`, and
/// ignored there without `MOTHERCORE_ALLOW_NON_PARITY=1`. The launcher never sets one itself.
const NON_PARITY_SWITCHES: [&str; 4] = [
    "MOTHERCORE_ASYNC_GEOMETRY",
    "MOTHERCORE_SHADER_REPLACE",
    "MOTHERCORE_LEAVE_OUT",
    "MOTHERCORE_SKIP_CRASHED_PIPELINES",
];

/// The label shown under the extra variables `extra` while they name a `non-parity` switch.
pub fn non_parity_note(extra: &str) -> Option<String> {
    let value = |name: &str| {
        let pairs = extra.split(';').filter_map(|p| p.split_once('='));
        pairs.filter(|(k, _)| k.trim().eq_ignore_ascii_case(name)).last().map(|(_, v)| v.trim())
    };
    let named: Vec<&str> = NON_PARITY_SWITCHES
        .into_iter()
        .filter(|n| value(n).is_some_and(|v| !["", "0", "off", "none"].iter().any(|off| v.eq_ignore_ascii_case(off))))
        .collect();
    let ignored = if value("MOTHERCORE_ALLOW_NON_PARITY") == Some("1") { "" } else { " (ignored without MOTHERCORE_ALLOW_NON_PARITY=1)" };
    (!named.is_empty()).then(|| format!("non-parity: {}{ignored}", named.join(", ")))
}

/// The environment `mothercore.exe` starts with, in order (a later name replaces an earlier one, the
/// case of names ignored).
pub fn environment(s: &Settings, layer: &Layer, files_written: bool, stamp: &str) -> Vec<(String, String)> {
    let mut e: Vec<(String, String)> = Vec::new();
    let set = |e: &mut Vec<(String, String)>, k: &str, v: String| {
        e.retain(|(n, _)| !n.eq_ignore_ascii_case(k));
        e.push((k.to_owned(), v));
    };
    let bin = &layer.bin;
    set(&mut e, "MOTHERCORE_GAME_DIR", s.get("game_dir").trim().to_owned());
    let profile = effective_console(s).trim().to_ascii_lowercase();
    set(&mut e, "MOTHERCORE_PROFILE", profile);
    set(&mut e, "MOTHERCORE_DATA_DIR", layer.home.join("data").display().to_string());
    set(&mut e, "MOTHERCORE_CACHE_DIR", crate::paths::cache_dir(&layer.home, s.get("cache_dir")).display().to_string());
    if s.on("skip_intro") {
        set(&mut e, "MOTHERCORE_SKIP_INTRO", "1".into());
    }
    // Only force the host monitor's full native size in borderless/fullscreen; in windowed mode
    // at an explicit resolution (e.g. 2560x1440 on a 5120x1440 super-ultrawide), forcing
    // `MOTHERCORE_DISPLAY_SIZE=host` creates an oversized swap chain with black borders all around.
    if s.on("screen_size") && s.get("window_mode") != "windowed" {
        set(&mut e, "MOTHERCORE_DISPLAY_SIZE", "host".into());
    }
    if has_dlss(Some(layer)) {
        set(&mut e, "MOTHERCORE_DLSS_PATH", bin.join("dlss").display().to_string());
    }
    // Intel's frame generation is a swap chain of its own, asked for by variable; the game's
    // own frame generation stays off with it (`frame_generation`'s `_` arm).
    if let Some(factor) = xess_factor(s.get("frame_generation"))
        && has_xess(Some(layer))
    {
        set(&mut e, "MOTHERCORE_XESS_FG", factor.into());
        set(&mut e, "MOTHERCORE_XESS_PATH", bin.join("xess").display().to_string());
    }
    if let Some(size) = resolution_variable(s.get("resolution"), s.get("monitor")) {
        set(&mut e, "MOTHERCORE_RESOLUTION", size);
    }
    // The monitor the game is shown on, where it is not the primary (`mothercore_gpu` `monitor`).
    if s.get("monitor") != "primary" && !s.get("monitor").is_empty() {
        set(&mut e, "MOTHERCORE_MONITOR", s.get("monitor").into());
    }
    if has_fsr(Some(layer)) {
        set(&mut e, "MOTHERCORE_FSR_PATH", bin.join("fsr").display().to_string());
        if s.get("fsr_version") == "3.1" {
            set(&mut e, "MOTHERCORE_FSR_VERSION", "3".into());
        }
    }
    if !files_written {
        // No title id to find the game's files by: the choices as variables.
        let (file, menu) = menu_choices(s, Some(layer));
        for (k, v) in file.iter().chain(menu.iter()) {
            if *k == "upscaler_mode" {
                let scale = match v.as_str() {
                    "native" => "1",
                    "quality" => "0.667",
                    "balanced" => "0.58",
                    "performance" => "0.5",
                    "ultra quality" => "0.77",
                    "ultra performance" => "0.333",
                    _ => continue,
                };
                set(&mut e, "MOTHERCORE_UPSCALER_SCALE", scale.into());
                continue;
            }
            if v != "default"
                && let Some((_, name)) = FILE_VARIABLES.iter().find(|(n, _)| n == k)
            {
                set(&mut e, name, v.clone());
            }
        }
    }
    // With the game's files written, the mouse is in controls.ini ([`controls_choices`]).
    if !files_written && s.get("mouse_sens") != "1.0" {
        set(&mut e, "MOTHERCORE_MOUSE_SENS", s.get("mouse_sens").into());
    }
    if !files_written && s.on("invert_y") {
        set(&mut e, "MOTHERCORE_MOUSE_INVERT_Y", "1".into());
    }
    match s.get("audio_lock") {
        "on" => set(&mut e, "MOTHERCORE_AUDIO_LOCK", "1".into()),
        "off" => set(&mut e, "MOTHERCORE_AUDIO_LOCK", "0".into()),
        _ => {}
    }
    // Opacity micromaps: on by default where the card has ray tracing tier 1.2 (the layer checks
    // it and leaves them off below it); the switch turned off asks them off.
    if !s.on("rt_omm") {
        set(&mut e, "MOTHERCORE_RT_OMM", "0".into());
    }
    // A cap between the menu's steps (45, 50, 75...): the variable takes any whole number.
    if let Some(rate) = rate_choice(s.get("frame_rate")).filter(|r| !RATE_STEPS.contains(r)) {
        set(&mut e, "MOTHERCORE_FRAME_RATE", rate.to_string());
    }
    // Nintendo and other pads through SDL3 (its own folder, so that it is read only when asked
    // for: with it the DualSense's trigger effects and light bar are not sent).
    if s.on("sdl_pads") && has_sdl(Some(layer)) {
        set(&mut e, "MOTHERCORE_SDL_PATH", bin.join("sdl").display().to_string());
    }
    if s.on("even_pacing") {
        set(&mut e, "MOTHERCORE_EVEN_PACING", "1".into());
    }
    if s.on("metrics") {
        set(&mut e, "MOTHERCORE_METRICS", layer.home.join("logs").join(format!("metrics-{stamp}.csv")).display().to_string());
    }
    if s.on("pipelines_all") {
        set(&mut e, "MOTHERCORE_PIPELINES_ALL", "1".into());
    }
    // The process above the desktop's other programs, and its presenting thread in Windows'
    // Games task (Advanced; off until measured).
    if s.on("priority") {
        set(&mut e, "MOTHERCORE_PRIORITY", "above_normal".into());
    }
    if s.on("mmcss") {
        set(&mut e, "MOTHERCORE_MMCSS", "1".into());
    }
    // The Mods page's switch: no mod of the mods folders loaded (`mothercore.exe`'s `load_mods`).
    if !s.on("mods") {
        set(&mut e, "MOTHERCORE_NO_MODS", "1".into());
    }
    // Owned DLC switch (Issue #44): declare both add-on packs owned via `MOTHERCORE_OWNED`.
    if s.on("owned_dlc") {
        set(&mut e, "MOTHERCORE_OWNED", "9PN4LLBR8RCH,9PLVSSH8849X".into());
    }
    for piece in s.get("extra").split(';') {
        let Some((name, value)) = piece.split_once('=') else { continue };
        let name = name.trim();
        // `split_at_checked`: a name of other text (typed by hand, in the player's language) may
        // have a letter across its 11th byte, which `name[..11]` would panic on.
        let ok = name.split_at_checked(11).is_some_and(|(prefix, rest)| {
            prefix.eq_ignore_ascii_case("MOTHERCORE_") && !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        });
        if ok {
            set(&mut e, &name.to_ascii_uppercase(), value.trim().to_owned());
        }
    }
    e
}

/// The game's command line after `mothercore.exe`.
pub fn arguments(s: &Settings) -> Vec<String> {
    // Dora's Bench Mode: a launch-only console override that leaves the profile intact.
    let bench = s.get("bench_mode");
    let profile = effective_console(s);
    let console = if bench == "series-s" || bench == "series-x" { bench.to_owned() } else { profile };
    let mut a = vec![
        "run".to_owned(),
        paths::game_exe_path(Path::new(s.get("game_dir").trim())).display().to_string(),
        "--execute".to_owned(),
        "--console".to_owned(),
        console.to_owned(),
    ];
    // With the game's files written the budget is in settings.ini ([`menu_choices`]), where F10 can
    // still change it: the option would fix its row.
    if let Some(mb) = stream_budget(s.get("stream_budget")).filter(|_| paths::title_id(s.get("game_dir")).is_none()) {
        a.push("--stream-budget".to_owned());
        a.push(mb.to_string());
    }
    // The user's own extra arguments, split on whitespace.
    for arg in s.get("custom_args").split_whitespace() {
        a.push(arg.to_owned());
    }
    a
}

/// The stream budget a settings value asks for: any number of megabytes from 2000 to 16000 (the
/// picker's [`STREAM_BUDGETS`], or one typed into the settings file, as 2800 in #129, which was
/// dropped before); `default` and anything else leave the automatic budget. Lower budgets are not
/// passed: they starve the title's scripted prestreams into its own stop (0x80000003 at
/// +0x2279daa, #95, #17 at 1500).
fn stream_budget(value: &str) -> Option<u32> {
    value.trim().parse::<u32>().ok().filter(|mb| (2000..=16000).contains(mb))
}

/// Writes the launcher's current choices to the title's shared `settings.ini`, `settings.ini`
/// and `controls.ini` at once (same path and schema the in-game runtime/F10 read), preserving
/// F10 changes through [`WRITTEN`]. Called when the launcher saves a setting and again before Play.
pub fn sync_files(s: &Settings, layer: &Layer) -> std::io::Result<()> {
    let Some(id) = crate::paths::title_id(s.get("game_dir")) else {
        return Ok(());
    };
    let (file, menu) = file_choices(s, Some(layer));
    let data = layer.home.join("data").join(&id);
    std::fs::create_dir_all(&data)?;
    let ini = data.join("settings.ini");
    let kept = data.join(WRITTEN);
    let read = |p: &Path| crate::options::read_text(p);
    let before = read(&kept);
    let controls = controls_choices(s);
    let controls_ini = crate::options::controls_path(layer);
    if let Some(parent) = controls_ini.parent() {
        std::fs::create_dir_all(parent)?;
    }
    set_ini_values(&ini, &to_write("settings", &file, &before, &read(&ini)))?;
    crate::options::set_values(&controls_ini, &to_write("controls", &controls, &before, &crate::options::read_text(&controls_ini)))?;
    std::fs::write(&kept, written_text(&file, &menu, &controls))?;
    Ok(())
}

/// Writes the game's files (where the title id is known) and starts `mothercore.exe` with the
/// environment, its output into `logs\play.log` and `logs\play-out.log`, no console window.
pub fn start(s: &Settings, layer: &Layer) -> anyhow::Result<()> {
    launch(s, layer, arguments(s), false)?;
    Ok(())
}

/// The preload run's handle: the child and its parsed `PRELOAD_PROGRESS` lines
/// (`compiled, total, remaining`), as the watcher thread in `mothercore.exe`
/// prints them.
pub struct PreloadRun {
    pub child: std::process::Child,
    pub rx: std::sync::mpsc::Receiver<(u64, u64, u64)>,
    /// The redirected stderr log; read after the child leaves to show the failure reason.
    pub stderr_log: std::path::PathBuf,
}

impl PreloadRun {
    /// The last meaningful line of the child's stderr log (ANSI escapes and controls stripped),
    /// for the card's error text when the preload exits non-zero.
    pub fn last_error_line(&self) -> Option<String> {
        let text = crate::options::read_text(&self.stderr_log);
        for raw in text.lines().rev() {
            let line = strip_ansi(raw);
            if line.is_empty() {
                continue;
            }
            let mut out: String = line.chars().take(280).collect();
            if line.chars().count() > 280 {
                out.push_str("...");
            }
            return Some(out);
        }
        None
    }
}

/// Drops terminal ANSI SGR/CSI sequences and control characters from a log line.
fn strip_ansi(line: &str) -> String {
    let mut out = String::new();
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for n in chars.by_ref() {
                    if n.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        if !c.is_control() {
            out.push(c);
        }
    }
    out.trim().to_owned()
}

/// Starts `mothercore.exe --preload-shaders` for the chosen game and console, its
/// progress piped back on [`PreloadRun::rx`] and its errors into `logs\preload.log`.
pub fn start_preload(s: &Settings, layer: &Layer) -> anyhow::Result<PreloadRun> {
    match launch(s, layer, preload_arguments(s), true)? {
        Some(run) => Ok(run),
        None => anyhow::bail!("the shaders preload did not start"),
    }
}

/// [`arguments`] with `--preload-shaders` after `--execute`: the same console and
/// budgets, but the run leaves once every pipeline is cached.
pub fn preload_arguments(s: &Settings) -> Vec<String> {
    let mut a = arguments(s);
    if let Some(at) = a.iter().position(|x| x == "--execute") {
        a.insert(at + 1, "--preload-shaders".to_owned());
        a.insert(at + 2, "--headless".to_owned());
    }
    a
}

/// A `PRELOAD_PROGRESS compiled=<n> total=<n> remaining=<n>` line as
/// `(compiled, total, remaining)`; anything else is `None`.
pub fn parse_preload_progress(line: &str) -> Option<(u64, u64, u64)> {
    let rest = line.trim().strip_prefix("PRELOAD_PROGRESS")?;
    let get = |name: &str| {
        rest.split_whitespace()
            .find_map(|t| t.strip_prefix(name)?.parse::<u64>().ok())
    };
    Some((get("compiled=")?, get("total=")?, get("remaining=")?))
}

/// The shared start: preparation and spawn. With `piped_stdout` the child's stdout
/// is piped for progress lines (a preload run) and the handle returned; without,
/// it goes to `logs\play-out.log` and no handle comes back.
fn launch(s: &Settings, layer: &Layer, args: Vec<String>, piped_stdout: bool) -> anyhow::Result<Option<PreloadRun>> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    for d in ["data", "cache", "logs"] {
        std::fs::create_dir_all(layer.home.join(d))?;
    }
    let id = crate::paths::title_id(s.get("game_dir"));
    if let Some(id) = &id {
        let (file, menu) = file_choices(s, Some(layer));
        let data = layer.home.join("data").join(id);
        // The saves as they are before this start (a save cut short, a script gone wrong).
        if s.on("save_backup")
            && let Err(e) = backup_saves(&data, &layer.home.join("backups"), &crate::paths::stamp_now())
        {
            eprintln!("saves not backed up: {e}");
        }
        let ini = data.join("settings.ini");
        // Only what the launcher's pages changed since the last Play (or what the file lacks):
        // a change made in F10 since then stays.
        let kept = data.join(WRITTEN);
        // Read as the game reads them (UTF-16 too): a file that only looks empty here would have
        // every value written again over what F10 changed.
        let read = |p: &Path| crate::options::read_text(p);
        let before = read(&kept);
        // The mouse as F10 keeps it, in controls.ini (a variable would fix F10's rows).
        let controls_ini = crate::options::controls_path(layer);
        let controls = controls_choices(s);
        // A file that cannot be written (made read-only by hand, #569) does not stop the Play: the
        // game takes it as it is, and the record is left as it was, so the next Play tries again.
        let wrote = [
            ("settings.ini", set_ini_values(&ini, &to_write("settings", &file, &before, &read(&ini)))),
            (
                "controls.ini",
                crate::options::set_values(&controls_ini, &to_write("controls", &controls, &before, &crate::options::read_text(&controls_ini))),
            ),
        ];
        let mut all = true;
        for (name, r) in wrote {
            if let Err(e) = r {
                eprintln!("{name} not written, the game takes it as it is: {e}");
                all = false;
            }
        }
        if all {
            std::fs::write(&kept, written_text(&file, &menu, &controls))?;
        }
    }
    let env = environment(s, layer, id.is_some(), &crate::paths::stamp_now());
    let logs = layer.home.join("logs");
    let err_path = logs.join(if piped_stdout { "preload.log" } else { "play.log" });
    if !piped_stdout {
        keep_last_log(&logs);
    }
    let err = std::fs::File::create(&err_path)?;
    let out = if piped_stdout {
        std::process::Stdio::piped()
    } else {
        std::process::Stdio::from(std::fs::File::create(logs.join("play-out.log"))?)
    };
    let exe = layer.exe_for(s.get("engine"));
    let mut cmd = std::process::Command::new(&exe);
    cmd.args(&args)
        .current_dir(&layer.home)
        .stdin(std::process::Stdio::null())
        .stdout(out)
        .stderr(err)
        .creation_flags(CREATE_NO_WINDOW);
    // The launcher's own MOTHERCORE_* variables are not passed on: only what it sets.
    for (k, _) in std::env::vars_os() {
        if k.to_string_lossy().to_ascii_uppercase().starts_with("MOTHERCORE_") {
            cmd.env_remove(&k);
        }
    }
    for (k, v) in &env {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn()?;
    if !piped_stdout {
        return Ok(None);
    }
    let stdout = child.stdout.take().expect("the preload run's stdout is piped");
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        use std::io::BufRead as _;
        for line in std::io::BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            if let Some(progress) = parse_preload_progress(&line) {
                let _ = tx.send(progress);
            }
        }
    });
    Ok(Some(PreloadRun { child, rx, stderr_log: err_path }))
}

/// Keeps the last run's `play.log` in `logs` as `play-prev.log`: after a
/// failure it is the one a report needs, and the start that follows, which
/// device-removed data is turned on for, would empty it.
fn keep_last_log(logs: &Path) {
    let _ = std::fs::rename(logs.join("play.log"), logs.join("play-prev.log"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_runs_log_is_kept_beside_the_new_one() {
        let logs = std::env::temp_dir().join(format!("mothercore-prev-log-{}", std::process::id()));
        std::fs::create_dir_all(&logs).unwrap();
        // The first start has none to keep.
        keep_last_log(&logs);
        assert!(!logs.join("play-prev.log").exists());
        for run in ["first", "second"] {
            std::fs::write(logs.join("play.log"), run).unwrap();
            keep_last_log(&logs);
            assert!(!logs.join("play.log").exists());
            assert_eq!(std::fs::read_to_string(logs.join("play-prev.log")).unwrap(), run);
        }
        std::fs::remove_dir_all(logs).unwrap();
    }

    #[test]
    fn preload_progress_lines_parse_and_other_lines_do_not() {
        assert_eq!(
            parse_preload_progress("PRELOAD_PROGRESS compiled=12 total=34000 remaining=33988"),
            Some((12, 34000, 33988))
        );
        assert_eq!(parse_preload_progress("PRELOAD_PROGRESS compiled=0 total=0 remaining=0"), Some((0, 0, 0)));
        assert_eq!(parse_preload_progress("loaded 300 pipelines"), None);
        assert_eq!(parse_preload_progress("PRELOAD_PROGRESS compiled=12"), None);
        assert_eq!(parse_preload_progress("PRELOAD_PROGRESS compiled=x total=1 remaining=0"), None);
    }

    #[test]
    fn preload_arguments_carry_the_flag_after_execute() {
        let mut s = Settings::default();
        s.set("game_dir", "D:\\G");
        s.set("console", "series-s");
        let a = preload_arguments(&s);
        assert_eq!(a[0], "run");
        assert_eq!(
            a[2..6],
            [
                "--execute".to_owned(),
                "--preload-shaders".to_owned(),
                "--headless".to_owned(),
                "--console".to_owned()
            ]
        );
        assert_eq!(a[6], "series-s");
    }

    #[test]
    fn the_shader_notice_follows_the_programs_translated_again() {
        let out = "D3D12 runtime: asking Windows for SDK version 616\nkey manifest 0123abcd.3\nprograms 1000\nchanged 1:400 2:10 3:60\n";
        let now = parse_shader_key(out).expect("read");
        assert_eq!(now.version, "manifest 0123abcd.3");
        assert_eq!((now.programs, now.changed.clone()), (1000, vec![(1, 400), (2, 10), (3, 60)]));
        // The first start, and the first after a launcher of the constant (1.7.5 and before).
        assert!(shaders_notice("", &now));
        assert!(shaders_notice("1.7.3", &now));
        // Seen already.
        assert!(!shaders_notice("manifest 0123abcd.3", &now));
        // From epoch 2: 60 of 1,000 changed (a twentieth is 50).
        assert!(shaders_notice("manifest 0123abcd.2", &now));
        // From epoch 2 with only 10 at epoch 3: too few to say.
        let few = ShaderKey { changed: vec![(1, 400), (3, 10)], ..now.clone() };
        assert!(!shaders_notice("manifest 0123abcd.2", &few));
        // Another series: everything again.
        assert!(shaders_notice("manifest ffffffff.3", &few));
        // Keyed on the sources: each other build translates everything again.
        let sources = parse_shader_key("key sources 290cb6fb8c87a80d\n").expect("read");
        assert!(shaders_notice("manifest 0123abcd.3", &sources));
        assert!(!shaders_notice("sources 290cb6fb8c87a80d", &sources));
        // No key line: nothing known.
        assert_eq!(parse_shader_key("D3D12 runtime\n"), None);
    }

    #[test]
    fn a_play_writes_only_what_the_launcher_changed_or_the_file_lacks() {
        let file: Values = vec![("upscaler", "fsr".into()), ("vsync", "off".into()), ("exposure", "default".into())];
        let menu: Values = vec![("prompts", "auto".into())];
        // The first Play: everything.
        assert_eq!(to_write("settings", &file, "", ""), file);
        let before = written_text(&file, &menu, &Vec::new());
        // F10 changed vsync since: kept; the launcher changed the upscaler: written.
        let now = "[picture]\r\nupscaler = fsr\r\nvsync = on\r\nexposure = default\r\n";
        let mut next = file.clone();
        next[0].1 = "dlss".into();
        assert_eq!(to_write("settings", &next, &before, now), vec![("upscaler", "dlss".to_owned())]);
        // A line gone from the file: written again.
        assert_eq!(to_write("settings", &file, &before, "vsync = on\r\n"), vec![("upscaler", "fsr".to_owned()), ("exposure", "default".to_owned())]);
        // The menu's file apart from the settings file.
        assert!(to_write("menu", &menu, &before, "prompts = xbox\r\n").is_empty());
        assert_eq!(to_write("menu", &menu, "", "prompts = xbox\r\n"), menu);
    }

    #[test]
    fn what_f10_changed_since_the_last_play_comes_back_to_the_launcher() {
        let file: Values = vec![
            ("upscaler", "fsr".into()),
            ("upscaler_mode", "native".into()),
            ("frame_generation", "off".into()),
            ("vsync", "off".into()),
            ("language", "default".into()),
        ];
        let menu: Values = vec![("prompts", "auto".into())];
        let before = written_text(&file, &menu, &Vec::new());
        let same = "upscaler = fsr\nupscaler_mode = native\nframe_generation = off\nvsync = off\nlanguage = default\n";
        // Nothing changed; and no record: nothing known.
        assert!(f10_changes(&before, same, "prompts = auto\n", "", true).is_empty());
        assert!(f10_changes("", "vsync = on\n", "", "", true).is_empty());
        // F10 changed these since.
        let settings = "upscaler = dlss\nupscaler_mode = quality\nframe_generation = 2x\nframe_generator = dlss\nvsync = on\nlanguage = de\n";
        let got = f10_changes(&before, settings, "prompts = playstation\n", "", true);
        for want in [
            ("vsync", "on"),
            ("language", "de"),
            ("upscaler", "dlss quality"),
            ("frame_generation", "dlss 2x"),
            ("prompts", "playstation"),
        ] {
            assert!(got.contains(&(want.0, want.1.to_owned())), "{want:?} in {got:?}");
        }
        // No DLSS here: a DLSS choice is not taken.
        let got = f10_changes(&before, settings, "", "", false);
        assert!(!got.iter().any(|(k, _)| *k == "upscaler" || *k == "frame_generation"), "{got:?}");
        // The upscaler off: the game's TAA, at the size chosen.
        let off = same.replace("upscaler = fsr", "upscaler = off");
        let got = f10_changes(&before, &off, "", "", true);
        assert_eq!(got, vec![("upscaler", "game taa native".to_owned())]);
        let got = f10_changes(&before, &off.replace("upscaler_mode = native", "upscaler_mode = default"), "", "", true);
        assert_eq!(got, vec![("upscaler", "game taa".to_owned())]);
        // The mouse, from controls.ini.
        let mut s = Settings::default();
        s.set("mouse_sens", "2.0");
        let controls = controls_choices(&s);
        assert_eq!(controls, vec![("sensitivity", "2".to_owned()), ("invert_y", "0".to_owned())]);
        let before = written_text(&file, &menu, &controls);
        let got = f10_changes(&before, "", "", "; keys\r\nsensitivity = 0.75\r\ninvert_y = 1\r\n", true);
        assert_eq!(got, vec![("mouse_sens", "0.75".to_owned()), ("invert_y", "on".to_owned())]);
    }

    #[test]
    fn a_stream_budget_is_any_number_from_2000_to_16000() {
        assert_eq!(super::stream_budget("2800"), Some(2800));
        assert_eq!(super::stream_budget(" 3000 "), Some(3000));
        assert_eq!(super::stream_budget("2000"), Some(2000));
        assert_eq!(super::stream_budget("1500"), None);
        assert_eq!(super::stream_budget("default"), None);
        assert_eq!(super::stream_budget("20000"), None);
    }
    use std::path::PathBuf;

    fn layer_in(dir: &Path, fsr: bool, dlss: bool) -> Layer {
        let bin = dir.join("bin");
        if fsr {
            std::fs::create_dir_all(bin.join("fsr")).unwrap();
            std::fs::write(bin.join("fsr").join("amd_fidelityfx_loader_dx12.dll"), b"x").unwrap();
        }
        if dlss {
            std::fs::create_dir_all(bin.join("dlss")).unwrap();
            std::fs::write(bin.join("dlss").join("nvngx_dlss.dll"), b"x").unwrap();
        }
        Layer { exe: bin.join("mothercore.exe"), bin, home: dir.to_path_buf() }
    }

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mothercore-play-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn f10_changes_are_taken_only_when_an_in_game_file_is_newer() {
        use std::time::{Duration, SystemTime};
        let dir = scratch("f10-mtime");
        let home = dir.join("home");
        let game = dir.join("game");
        std::fs::create_dir_all(&game).unwrap();
        std::fs::write(game.join("MicrosoftGame.config"), "<TitleId>ABCDEF01</TitleId>").unwrap();
        let data = home.join("data").join("ABCDEF01");
        std::fs::create_dir_all(&data).unwrap();
        let settings_ini = data.join("settings.ini");
        std::fs::write(&settings_ini, "").unwrap();
        let launcher_ini = dir.join("launcher.ini");
        std::fs::write(&launcher_ini, "").unwrap();
        let layer = Layer { exe: dir.join("mothercore.exe"), bin: dir.clone(), home };
        let game_dir = game.to_str().unwrap();
        let set_modified = |p: &PathBuf, t: SystemTime| {
            let f = std::fs::OpenOptions::new().write(true).open(p).unwrap();
            f.set_times(std::fs::FileTimes::new().set_modified(t)).unwrap();
        };
        let now = SystemTime::now();
        // The launcher saved after the last in-game write: its choices win, nothing is taken.
        // (Times an hour out, so no stray file of the machine's can fall between them.)
        set_modified(&settings_ini, now - Duration::from_secs(3600));
        set_modified(&launcher_ini, now + Duration::from_secs(7200));
        assert!(!f10_newer_than(&layer, game_dir, &launcher_ini));
        // F10 touched the in-game file after that: it is taken again.
        set_modified(&settings_ini, now + Duration::from_secs(10800));
        assert!(f10_newer_than(&layer, game_dir, &launcher_ini));
        // No launcher ini yet: there is nothing newer to protect.
        std::fs::remove_file(&launcher_ini).unwrap();
        assert!(f10_newer_than(&layer, game_dir, &launcher_ini));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Every choice both menus have comes back from the file as the launcher writes it: what F10 set is
    /// what the launcher shows, and the next Play writes nothing over it.
    #[test]
    fn a_choice_both_menus_have_comes_back_from_f10_as_it_was_made() {
        let d = scratch("both-menus");
        std::fs::create_dir_all(d.join("dittosr")).unwrap();
        let mut layer = layer_in(&d, true, true);
        layer.exe = d.join("mothercore.exe");
        let s = Settings::default();
        let (file, menu) = menu_choices(&s, Some(&layer));
        let before = written_text(&file, &menu, &Vec::new());
        let ini = |changes: &[(&str, &str)]| {
            let mut text = String::new();
            for (k, v) in &file {
                if !changes.iter().any(|(c, _)| c == k) {
                    text.push_str(&format!("{k} = {v}\n"));
                }
            }
            for (k, v) in changes {
                text.push_str(&format!("{k} = {v}\n"));
            }
            text
        };
        assert!(f10_changes(&before, &ini(&[]), &ini(&[]), "", true).is_empty());
        for (changes, key, want) in [
            (&[("hdr", "on")][..], "hdr", "on"),
            (&[("display_mode", "borderless")][..], "window_mode", "borderless"),
            (&[("ds_triggers", "1")][..], "ds_triggers", "on"),
            (&[("ds_triggers", "0")][..], "ds_triggers", "off"),
            (&[("stream_budget", "4000")][..], "stream_budget", "4000"),
            (&[("controls", "pad")][..], "input", "pad"),
            (&[("prompts", "xbox")][..], "prompts", "xbox"),
            (&[("frame_rate", "120")][..], "frame_rate", "120"),
            (&[("upscaler_mode", "quality")][..], "upscaler", "default quality"),
            (&[("upscaler", "dittosr")][..], "upscaler", "dittosr performance"),
            (&[("upscaler", "dittosr"), ("upscaler_mode", "balanced")][..], "upscaler", "dittosr balanced"),
            (&[("upscaler", "off")][..], "upscaler", "game taa"),
            (&[("frame_generation", "2x"), ("frame_generator", "default")][..], "frame_generation", "dlss 2x"),
            (&[("frame_generation", "6x"), ("frame_generator", "dlss")][..], "frame_generation", "dlss 6x"),
            (&[("frame_generation", "5x"), ("frame_generator", "mvfg")][..], "frame_generation", "mvfg 5x"),
            (&[("frame_generation", "3x"), ("frame_generator", "ditto")][..], "frame_generation", "ditto 2x"),
        ] {
            let text = ini(changes);
            let got = f10_changes(&before, &text, &text, "", true);
            assert!(got.contains(&(key, want.to_owned())), "{changes:?}: {got:?}");
            // Taken by the launcher, its own files say the same.
            let mut taken = s.clone();
            taken.set(key, want);
            let (again, _) = menu_choices(&taken, Some(&layer));
            let (first, value) = changes[0];
            let same = |v: &str| again.contains(&(file.iter().chain(&again).find(|(k, _)| *k == first).unwrap().0, v.to_owned()));
            assert!(same(value) || want == "ditto 2x", "{changes:?}: {again:?}");
        }
        // Back to F10's defaults, from other launcher choices.
        let mut other = s.clone();
        for (k, v) in [("hdr", "on"), ("window_mode", "fullscreen"), ("ds_triggers", "on"), ("stream_budget", "4000"), ("frame_rate", "60")] {
            other.set(k, v);
        }
        let (written, _) = menu_choices(&other, Some(&layer));
        let text = ini(&[]);
        let got = f10_changes(&written_text(&written, &Vec::new(), &Vec::new()), &text, &text, "", true);
        for want in [("hdr", "off"), ("window_mode", "windowed"), ("ds_triggers", "auto"), ("stream_budget", "default"), ("frame_rate", "default")] {
            assert!(got.contains(&(want.0, want.1.to_owned())), "{want:?} in {got:?}");
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn hdr_off_and_the_window_mode_go_to_the_file_and_fix_no_row() {
        let d = scratch("one-switch");
        let game = d.join("game");
        std::fs::create_dir_all(&game).unwrap();
        std::fs::write(game.join("MicrosoftGame.config"), "<TitleId>ABCDEF01</TitleId>").unwrap();
        let layer = layer_in(&d, true, false);
        let mut s = Settings::default();
        s.set("game_dir", game.to_str().unwrap());
        s.set("stream_budget", "2800");
        s.set("window_mode", "fullscreen");
        let ini = d.join("data").join("ABCDEF01").join("settings.ini");
        std::fs::create_dir_all(ini.parent().unwrap()).unwrap();
        // HDR on in F10's row from before, and the old second switch: the launcher's off wins.
        std::fs::write(&ini, "[picture]\nhdr = on\n[layer]\noutput = 1\n").unwrap();
        sync_files(&s, &layer).unwrap();
        let has = |key: &str| crate::options::value_in(&crate::options::read_text(&ini), key);
        assert_eq!(has("hdr").as_deref(), Some("off"));
        assert_eq!(has("display_mode").as_deref(), Some("borderless"));
        assert_eq!(has("stream_budget").as_deref(), Some("2800"));
        // Nothing of the three is a variable or an option, which would fix F10's rows and Alt+Enter.
        let e = environment(&s, &layer, true, "20260101-000000");
        assert!(!e.iter().any(|(k, _)| k == "MOTHERCORE_DISPLAY_MODE" || k == "MOTHERCORE_HDR"), "{e:?}");
        assert!(!arguments(&s).iter().any(|a| a == "--stream-budget"));
        // With no title id there is no file to write: they go the old way.
        s.set("game_dir", "D:\\nowhere");
        let e = environment(&s, &layer, false, "20260101-000000");
        assert!(e.contains(&("MOTHERCORE_DISPLAY_MODE".to_owned(), "borderless".to_owned())), "{e:?}");
        assert!(e.contains(&("MOTHERCORE_HDR".to_owned(), "off".to_owned())), "{e:?}");
        assert!(arguments(&s).windows(2).any(|a| a == ["--stream-budget", "2800"]));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn what_f10_had_set_before_the_launcher_wrote_it_is_kept_once() {
        let s = Settings::default();
        let old = "settings.vsync = off\r\nsettings.output = 0\r\n";
        assert_eq!(first_shared(old, "hdr = on\noutput = 0\nstream_budget = 4000\n", &s), vec![("hdr", "on".to_owned()), ("stream_budget", "4000".to_owned())]);
        assert_eq!(first_shared(old, "hdr = default\noutput = 1\n", &s), vec![("hdr", "on".to_owned())]);
        assert!(first_shared(old, "hdr = off\noutput = 1\n", &s).is_empty());
        // A budget chosen in the launcher went first then, and stays.
        let mut chosen = s.clone();
        chosen.set("stream_budget", "2500");
        assert!(first_shared(old, "stream_budget = 4000\n", &chosen).is_empty());
        // Once written, or with no record at all, nothing.
        let (file, menu) = menu_choices(&s, None);
        assert!(first_shared(&written_text(&file, &menu, &Vec::new()), "hdr = on\nstream_budget = 4000\n", &s).is_empty());
        assert!(first_shared("", "hdr = on\n", &s).is_empty());
    }

    /// The overlay's style picked in F10 while the game ran comes back to the launcher whatever
    /// the files' times, while every launcher choice is in the files, and the next Play passes
    /// it (`MOTHERCORE_OVERLAY_STYLE` goes first at the game's start) instead of the older one.
    #[test]
    fn owned_dlc_switch_is_forwarded_on_both_launch_paths() {
        let dir = scratch("owned-switch");
        let layer = layer_in(&dir, false, false);
        let mut s = Settings::default();
        for written in [false, true] {
            for enabled in [true, false] {
                s.set("owned_dlc", if enabled { "on" } else { "off" });
                let env = environment(&s, &layer, written, "test");
                assert_eq!(env.iter().any(|(key, _)| key == "MOTHERCORE_OWNED"), enabled);
            }
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_f10_overlay_style_comes_back_while_the_launcher_is_in_sync() {
        let dir = scratch("f10-sync");
        let game = dir.join("game");
        std::fs::create_dir_all(&game).unwrap();
        std::fs::write(game.join("MicrosoftGame.config"), "<TitleId>ABCDEF01</TitleId>").unwrap();
        let layer = layer_in(&dir, false, false);
        let mut s = Settings::default();
        s.set("game_dir", game.to_str().unwrap());
        s.set("overlay_style", "classic");
        // No save or Play yet: no record, nothing known.
        assert!(!launcher_in_sync(&s, &layer));
        sync_files(&s, &layer).unwrap();
        assert!(launcher_in_sync(&s, &layer));
        // F10 picks the wide panel while the game runs; the launcher's choices stay as they were.
        let ini = dir.join("data").join("ABCDEF01").join("settings.ini");
        set_ini_values(&ini, &vec![("overlay_style", "wide".to_owned())]).unwrap();
        assert!(launcher_in_sync(&s, &layer));
        let got = f10_changes_of(&layer, s.get("game_dir"), false);
        assert!(got.contains(&("overlay_style", "wide".to_owned())), "{got:?}");
        // Taken, the next Play starts the game with F10's choice, and writes it over nothing.
        s.set("overlay_style", "wide");
        // (by the file alone: the variable would keep the file's, and so F10's, from counting).
        let e = environment(&s, &layer, true, "20260101-000000");
        assert!(!e.iter().any(|(k, _)| k == "MOTHERCORE_OVERLAY_STYLE"), "{e:?}");
        sync_files(&s, &layer).unwrap();
        assert!(launcher_in_sync(&s, &layer));
        assert_eq!(crate::options::value_in(&crate::options::read_text(&ini), "overlay_style").as_deref(), Some("wide"));
        // A launcher choice the files do not hold yet is newer than anything F10 wrote.
        s.set("overlay_style", "mini");
        assert!(!launcher_in_sync(&s, &layer));
        sync_files(&s, &layer).unwrap();
        assert!(!f10_changes_of(&layer, s.get("game_dir"), false).iter().any(|(k, _)| *k == "overlay_style"));
        assert_eq!(crate::options::value_in(&crate::options::read_text(&ini), "overlay_style").as_deref(), Some("mini"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `steam`, Medium's value until 0.3.6-beta, which a `launcher.ini` (or an F10 file) of that
    /// time still holds, is Medium (`wide`) in the game's files and at the game's start, not Full.
    #[test]
    fn the_overlay_style_of_0_3_6_beta_medium_stays_medium() {
        for (value, style) in [("steam", "wide"), (" Steam ", "wide"), ("wide", "wide"), ("medium", "wide"), ("mini", "mini"), ("small", "mini"), ("classic", "classic"), ("full", "classic"), ("", "classic")] {
            assert_eq!(overlay_style_of(value), style, "{value:?}");
        }
        let dir = scratch("overlay-legacy");
        let game = dir.join("game");
        std::fs::create_dir_all(&game).unwrap();
        std::fs::write(game.join("MicrosoftGame.config"), "<TitleId>ABCDEF01</TitleId>").unwrap();
        let layer = layer_in(&dir, false, false);
        let mut s = Settings::default();
        s.set("game_dir", game.to_str().unwrap());
        s.set("overlay_style", "steam");
        // The variable is for a Play with no file to find; with one the file has it.
        let e = environment(&s, &layer, false, "20260101-000000");
        assert!(e.contains(&("MOTHERCORE_OVERLAY_STYLE".to_owned(), "wide".to_owned())), "{e:?}");
        sync_files(&s, &layer).unwrap();
        let ini = dir.join("data").join("ABCDEF01").join("settings.ini");
        assert_eq!(crate::options::value_in(&crate::options::read_text(&ini), "overlay_style").as_deref(), Some("wide"));
        assert!(launcher_in_sync(&s, &layer));
        // An F10 of that time wrote `steam` to the file: it comes back as Medium.
        s.set("overlay_style", "classic");
        sync_files(&s, &layer).unwrap();
        set_ini_values(&ini, &vec![("overlay_style", "steam".to_owned())]).unwrap();
        let got = f10_changes_of(&layer, s.get("game_dir"), false);
        assert!(got.contains(&("overlay_style", "wide".to_owned())), "{got:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_size_off_the_games_list_goes_by_variable_only() {
        assert_eq!(resolution_of("default", "primary"), None);
        assert_eq!(resolution_variable("2560x1440", "primary"), None);
        assert_eq!(resolution_variable("2560x1600", "primary").as_deref(), Some("2560x1600"));
        assert!(system::fits_output(5120, 2160) && !system::fits_output(1024, 768) && !system::fits_output(2561, 1440));
    }

    #[test]
    fn the_ultra_upscaler_modes_keep_the_upscaler_on() {
        for by in ["dlss", "fsr"] {
            for mode in ["native", "ultra quality", "quality", "balanced", "performance", "ultra performance"] {
                assert_eq!(mode_of(&format!("{by} {mode}"), &format!("{by} ")), Some(mode), "{by} {mode}");
            }
        }
        assert_eq!(mode_of("fsr nonsense", "fsr "), None);
    }

    #[test]
    fn ultra_quality_sets_every_option_and_takes_back_only_its_own() {
        let on = ultra_values(true, "");
        assert_eq!(on.len(), ULTRA_KEYS.len());
        assert!(on.iter().all(|(_, v)| v == "ultra"));
        let now = "[untested]\r\ntree_quality = ultra\r\nwater_quality = high\r\nmirror_quality = default\r\n";
        assert_eq!(ultra_values(false, now), vec![("tree_quality", "default".to_owned())]);
        assert!(ultra_values(false, "").is_empty());
    }

    #[test]
    fn the_ultra_levels_are_what_a_play_writes_only_while_the_switch_is_on() {
        let mut s = Settings::default();
        let (off, menu) = file_choices(&s, None);
        assert!(!off.iter().any(|(k, _)| ULTRA_KEYS.contains(k)));
        assert_eq!((off, menu.clone()), menu_choices(&s, None));
        s.set("quality_ultra", "on");
        let (on, same_menu) = file_choices(&s, None);
        assert!(ULTRA_KEYS.iter().all(|k| on.contains(&(*k, "ultra".to_owned()))), "{on:?}");
        assert_eq!(same_menu, menu);
    }

    #[test]
    fn saves_are_imported_whole_after_the_ones_here_are_backed_up() {
        let d = std::env::temp_dir().join(format!("mothercore-import-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let write = |p: PathBuf, text: &str| {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        };
        // Another install, and the saves here (a container's newer version than the import's).
        let other = d.join("other");
        write(other.join("data").join("ABCDEF01").join("saves").join("c").join("v1").join("0"), "theirs");
        write(other.join("data").join("ABCDEF01").join("storage").join("s"), "their storage");
        let data = d.join("home").join("data").join("ABCDEF01");
        write(data.join("saves").join("c").join("v2").join("0"), "ours");
        write(data.join("storage").join("s"), "our storage");
        write(data.join("settings.ini"), "kept");
        // Found from the install, its data folder, the title's folder and its saves folder.
        let from = other.join("data").join("ABCDEF01");
        for picked in [other.clone(), other.join("data"), from.clone(), from.join("saves")] {
            assert_eq!(saves_source(&picked, "ABCDEF01").as_deref(), Some(from.as_path()), "{picked:?}");
        }
        assert_eq!(saves_source(&d, "ABCDEF01"), None);
        let backups = d.join("home").join("backups");
        let kept = replace_saves(&from, &data, &backups, "1").unwrap().unwrap();
        // The import whole: our newer version gone, theirs alone; the settings untouched.
        assert!(!data.join("saves").join("c").join("v2").exists());
        assert_eq!(std::fs::read_to_string(data.join("saves").join("c").join("v1").join("0")).unwrap(), "theirs");
        assert_eq!(std::fs::read_to_string(data.join("storage").join("s")).unwrap(), "their storage");
        assert_eq!(std::fs::read_to_string(data.join("settings.ini")).unwrap(), "kept");
        assert!(!data.join("saves.import").exists());
        // Ours backed up, and found again there to go back to.
        assert_eq!(std::fs::read_to_string(kept.join("saves").join("c").join("v2").join("0")).unwrap(), "ours");
        assert_eq!(saves_source(&kept, "ABCDEF01").as_deref(), Some(kept.as_path()));
        replace_saves(&kept, &data, &backups, "2").unwrap();
        assert_eq!(std::fs::read_to_string(data.join("saves").join("c").join("v2").join("0")).unwrap(), "ours");
        assert!(!data.join("saves").join("c").join("v1").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn saves_are_backed_up_and_only_the_newest_five_kept() {
        let d = scratch("backup");
        let data = d.join("data");
        std::fs::create_dir_all(data.join("saves").join("a")).unwrap();
        std::fs::write(data.join("saves").join("a").join("x.bin"), b"save").unwrap();
        let backups = d.join("backups");
        assert_eq!(backup_saves(&d.join("none"), &backups, "0").unwrap(), None);
        for i in 0..7 {
            let to = backup_saves(&data, &backups, &format!("2026121{i}")).unwrap().unwrap();
            assert_eq!(std::fs::read(to.join("saves").join("a").join("x.bin")).unwrap(), b"save");
        }
        let left: Vec<_> = std::fs::read_dir(&backups).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(left.len(), 5);
        assert!(!left.contains(&"saves-20261210".to_owned()) && left.contains(&"saves-20261216".to_owned()));
    }

    #[test]
    fn native_upscaling_as_series_s_is_quality() {
        assert_eq!(upscaler_for_console("fsr native", true), "fsr quality");
        assert_eq!(upscaler_for_console("dlss native", true), "dlss quality");
        assert_eq!(upscaler_for_console("fsr native", false), "fsr native");
        assert_eq!(upscaler_for_console("dlss balanced", true), "dlss balanced");
        assert_eq!(upscaler_for_console("game taa", true), "game taa");
        assert_eq!(upscaler_for_console("game taa native", true), "game taa quality");
    }

    #[test]
    fn a_frame_rate_between_the_menu_steps_is_a_variable() {
        assert_eq!(frame_rate("45"), 45);
        assert_eq!(frame_rate(" 60 "), 60);
        assert_eq!(frame_rate("15"), 15);
        assert_eq!(frame_rate("14"), 60);
        assert_eq!(frame_rate("241"), 60);
        assert_eq!(frame_rate("x"), 60);
        let mut s = Settings::default();
        s.set("frame_rate", "45");
        assert!(menu_choices(&s, None).0.contains(&("frame_rate", "default".to_owned())));
        s.set("frame_rate", "40");
        assert!(menu_choices(&s, None).0.contains(&("frame_rate", "40".to_owned())));
        // The game's own rate: the file's default, and no variable.
        s.set("frame_rate", "default");
        assert_eq!(rate_choice("default"), None);
        assert!(menu_choices(&s, None).0.contains(&("frame_rate", "default".to_owned())));
    }

    #[test]
    fn exposure_goes_to_the_nearest_menu_step() {
        assert_eq!(exposure("0"), "default");
        assert_eq!(exposure("0.1"), "default");
        assert_eq!(exposure("0.3"), "+0.25");
        assert_eq!(exposure("1.2"), "+1.0");
        assert_eq!(exposure("-2.0"), "-2.0");
        assert_eq!(exposure("0.6"), "+0.5");
    }

    #[test]
    fn dlss_without_its_dll_is_the_same_fsr_mode_and_no_fsr_is_off() {
        let d = scratch("dlss");
        let mut s = Settings::default();
        s.set("upscaler", "dlss quality");
        s.set("frame_generation", "mvfg 3x");
        let (file, _) = menu_choices(&s, Some(&layer_in(&d, true, false)));
        let get = |k: &str| file.iter().find(|(n, _)| *n == k).map(|(_, v)| v.as_str());
        assert_eq!(get("upscaler"), Some("fsr"));
        assert_eq!(get("upscaler_mode"), Some("quality"));
        assert_eq!(get("frame_generator"), Some("mvfg"));
        assert_eq!(get("frame_generation"), Some("3x"));
        let d2 = scratch("nofsr");
        let (file, _) = menu_choices(&s, Some(&layer_in(&d2, false, false)));
        assert!(file.contains(&("upscaler", "off".into())));
        assert!(file.contains(&("frame_generation", "off".into())));
        s.set("upscaler", "game taa native");
        let (file, _) = menu_choices(&s, Some(&layer_in(&d2, false, false)));
        assert!(file.contains(&("upscaler", "off".into())) && file.contains(&("upscaler_mode", "native".into())));
        assert!(file.contains(&("display_mode", "windowed".into())));
        let _ = std::fs::remove_dir_all(&d);
        let _ = std::fs::remove_dir_all(&d2);
    }

    #[test]
    fn ini_values_replace_the_last_line_of_a_key_and_keep_the_rest() {
        let d = scratch("ini");
        let p = d.join("x").join("settings.ini");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "keep = 1\nResolution = a\nresolution = b\n").unwrap();
        set_ini_values(&p, &vec![("resolution", "2560x1440".into()), ("hdr", "1".into())]).unwrap();
        let t = std::fs::read_to_string(&p).unwrap();
        assert_eq!(t, "keep = 1\r\nResolution = a\r\nresolution = 2560x1440\r\nhdr = 1\r\n");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The file the game writes when there is none: every key under its section, at `default`.
    const GAME_FILE: &str = "; The compatibility layer's settings for this title.\n\n; Settings whose effect was read in the title's code.\n[picture]\n\n; Upscaler.\nupscaler = default\nvsync = default\n\n; Untested.\n[untested]\n\nwater_quality = default\n\n[layer]\n\npipeline_cache_dir = default\n";

    #[test]
    fn a_key_is_replaced_where_the_game_file_has_it_whatever_its_section() {
        // The game reads the file as one list, the last line of a key counting: a value put above
        // the `[picture]` line of its own key would be read as `default`.
        let d = scratch("ini-sections");
        let p = d.join("settings.ini");
        std::fs::write(&p, GAME_FILE).unwrap();
        set_ini_values(&p, &vec![("upscaler", "fsr".into()), ("water_quality", "ultra".into()), ("hdr", "1".into())]).unwrap();
        let t = std::fs::read_to_string(&p).unwrap();
        assert!(t.contains("; Upscaler.\r\nupscaler = fsr\r\nvsync = default\r\n"), "{t}");
        assert!(t.contains("[untested]\r\n\r\nwater_quality = ultra\r\n"), "{t}");
        assert_eq!((t.matches("upscaler =").count(), t.matches("water_quality =").count()), (1, 1), "{t}");
        for (key, want) in [("upscaler", "fsr"), ("water_quality", "ultra"), ("vsync", "default"), ("hdr", "1"), ("pipeline_cache_dir", "default")] {
            assert_eq!(crate::options::value_in(&t, key).as_deref(), Some(want), "{key}");
        }
        // A key the file lacks goes with the root keys, above the first section.
        assert!(t.find("hdr = 1").unwrap() < t.find("[picture]").unwrap(), "{t}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_line_of_other_text_does_not_stop_the_ini_from_being_written() {
        // Lines in the player's language: the first 5 bytes of `名前 = 1` and of `; ключ` end
        // inside a letter, and each key is looked for in every line, the last first.
        let d = scratch("ini-text");
        let p = d.join("settings.ini");
        std::fs::write(&p, "vsync = 1\n; ключ настройки\n名前 = 1\n").unwrap();
        set_ini_values(&p, &vec![("vsync", "0".into()), ("hdr", "1".into())]).unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "vsync = 0\r\n; ключ настройки\r\n名前 = 1\r\nhdr = 1\r\n");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_file_that_is_not_utf8_keeps_its_lines_and_one_that_cannot_be_read_is_left_alone() {
        let d = scratch("ini-encoding");
        let p = d.join("settings.ini");
        // One byte of a code page (an accented comment saved as ANSI) and a file saved as UTF-16:
        // the game reads both, so every other line of them stays.
        std::fs::write(&p, b"; r\xE9glages\nvsync = 1\npipeline_cache_dir = D:\\cache\n").unwrap();
        set_ini_values(&p, &vec![("vsync", "0".into())]).unwrap();
        let t = std::fs::read_to_string(&p).unwrap();
        assert!(t.contains("vsync = 0\r\n") && t.contains("pipeline_cache_dir = D:\\cache\r\n"), "{t}");
        let mut utf16 = vec![0xFF, 0xFE];
        utf16.extend("vsync = 1\r\npipeline_cache_dir = D:\\cache\r\n".encode_utf16().flat_map(u16::to_le_bytes));
        std::fs::write(&p, utf16).unwrap();
        set_ini_values(&p, &vec![("vsync", "0".into())]).unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "vsync = 0\r\npipeline_cache_dir = D:\\cache\r\n");
        // Where it is there and cannot be read (a folder in its place), nothing is written.
        let q = d.join("settings.ini");
        std::fs::remove_file(&p).unwrap();
        std::fs::create_dir(&q).unwrap();
        assert!(set_ini_values(&q, &vec![("prompts", "auto".into())]).is_err());
        assert!(q.is_dir());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn ultra_levels_put_back_are_written_again_when_ultra_is_turned_on_again() {
        let d = scratch("ultra-off");
        let game = d.join("game");
        std::fs::create_dir_all(&game).unwrap();
        std::fs::write(game.join("MicrosoftGame.config"), "<Game><TitleId>ABCDEF01</TitleId></Game>").unwrap();
        let layer = layer_in(&d, false, false);
        let data = d.join("data").join("ABCDEF01");
        std::fs::create_dir_all(&data).unwrap();
        let ini = data.join("settings.ini");
        // As the game's own file has them: under `[untested]`; one level F10 set to another since.
        std::fs::write(&ini, "vsync = 0\r\n[untested]\r\nwater_quality = ultra\r\ntree_quality = ultra\r\nmirror_quality = low\r\n").unwrap();
        let written: Values = vec![("vsync", "0".into()), ("water_quality", "ultra".into()), ("tree_quality", "ultra".into()), ("mirror_quality", "ultra".into())];
        std::fs::write(data.join(WRITTEN), written_text(&written, &Vec::new(), &Vec::new())).unwrap();

        ultra_off(&layer, game.to_str().unwrap()).unwrap();
        let now = std::fs::read_to_string(&ini).unwrap();
        for (key, want) in [("water_quality", "default"), ("tree_quality", "default"), ("mirror_quality", "low"), ("vsync", "0")] {
            assert_eq!(crate::options::value_in(&now, key).as_deref(), Some(want), "{key} in {now}");
        }
        assert_eq!(now.matches("water_quality =").count(), 1, "{now}");
        // The record no longer says those two were written, so that the next Play writes them.
        let before = std::fs::read_to_string(data.join(WRITTEN)).unwrap();
        assert!(!before.contains("settings.water_quality") && !before.contains("settings.tree_quality"), "{before}");
        assert!(before.contains("settings.vsync = 0") && before.contains("settings.mirror_quality = ultra"), "{before}");
        let again = to_write("settings", &ultra_values(true, ""), &before, &now);
        assert!(again.contains(&("water_quality", "ultra".to_owned())) && again.contains(&("tree_quality", "ultra".to_owned())), "{again:?}");
        // What F10 set to another level stays as the launcher put it.
        assert!(!again.contains(&("mirror_quality", "ultra".to_owned())));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_read_only_ini_that_would_not_change_is_not_written() {
        let d = scratch("readonly");
        let p = d.join("settings.ini");
        std::fs::write(&p, "pom_quality = ultra\r\nvsync = 1\r\n").unwrap();
        let mut perm = std::fs::metadata(&p).unwrap().permissions();
        perm.set_readonly(true);
        std::fs::set_permissions(&p, perm.clone()).unwrap();
        // Nothing to write, or the same values: no write, so no error.
        assert!(set_ini_values(&p, &Vec::new()).is_ok());
        assert!(set_ini_values(&p, &vec![("vsync", "1".into())]).is_ok());
        assert!(crate::options::set_values(&p, &[("vsync", "1".into())]).is_ok());
        // A change: the write is refused, and the file is as it was.
        assert!(set_ini_values(&p, &vec![("vsync", "0".into())]).is_err());
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "pom_quality = ultra\r\nvsync = 1\r\n");
        #[allow(clippy::permissions_set_readonly_false)]
        perm.set_readonly(false);
        std::fs::set_permissions(&p, perm).unwrap();
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn intel_frame_generation_is_asked_for_by_variable_once_got() {
        let d = scratch("xess");
        let mut s = Settings::default();
        s.set("frame_generation", "xess 3x");
        // Not got: nothing asked of the layer, and the game's own frame generation is off.
        let e = environment(&s, &layer_in(&d, true, false), true, "20260101-000000");
        assert!(!e.iter().any(|(n, _)| n == "MOTHERCORE_XESS_FG"));
        let mut file = Values::new();
        frame_generation(&mut file, s.get("frame_generation"));
        assert_eq!(file, vec![("frame_generation", "off".to_owned())]);
        // Got: its multiplier and its folder.
        let xess = d.join("bin").join("xess");
        std::fs::create_dir_all(&xess).unwrap();
        std::fs::write(xess.join("libxess_fg.dll"), b"x").unwrap();
        std::fs::write(xess.join("libxell.dll"), b"x").unwrap();
        let e = environment(&s, &layer_in(&d, true, false), true, "20260101-000000");
        let get = |k: &str| e.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
        assert_eq!(get("MOTHERCORE_XESS_FG"), Some("3"));
        assert_eq!(get("MOTHERCORE_XESS_PATH"), Some(xess.display().to_string().as_str()));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn menu_style_never_emits_classic_and_f10_maps_it_to_new() {
        for (stored, expected) in [
            ("classic", "new"),
            ("new", "new"),
            ("modern", "modern"),
            ("rust", "modern"),
            ("unexpected", "new"),
        ] {
            let mut s = Settings::default();
            s.set("menu_style", stored);
            let (file, _) = menu_choices(&s, None);
            let style = file
                .iter()
                .find(|(k, _)| *k == "menu_style")
                .map(|(_, v)| v.as_str());
            assert_eq!(style, Some(expected), "stored menu_style {stored:?}");
        }

        let before = "menu.style = modern\n";
        assert_eq!(
            f10_changes(before, "", "style = classic\n", "", true),
            vec![("menu_style", "new".to_owned())]
        );
        assert_eq!(
            f10_changes(before, "", "style = rust\n", "", true),
            vec![("menu_style", "modern".to_owned())]
        );
    }

    #[test]
    fn the_weather_fix_is_asked_for_only_when_turned_on() {
        let d = scratch("weather");
        let mut s = Settings::default();
        let e = environment(&s, &layer_in(&d, false, false), true, "20260101-000000");
        assert!(!e.iter().any(|(n, _)| n == "MOTHERCORE_WEATHER_FIX"));
        let choice = |s: &Settings| menu_choices(s, None).0.into_iter().find(|(k, _)| *k == "weather_fix").map(|(_, v)| v);
        assert_eq!(choice(&s).as_deref(), Some("default"));
        s.set("weather_fix", "on");
        assert_eq!(choice(&s).as_deref(), Some("on"));
        // In the game's files it is F10's to change: the variable, which would fix it there, is only for
        // a Play with no files. A change made in F10 comes back.
        let e = environment(&s, &layer_in(&d, false, false), true, "20260101-000000");
        assert!(!e.iter().any(|(n, _)| n == "MOTHERCORE_WEATHER_FIX"));
        assert_eq!(f10_changes("settings.weather_fix = on\n", "weather_fix = off\n", "", "", true), vec![("weather_fix", "off".to_owned())]);
        assert_eq!(first_shared("settings.vsync = 0\n", "weather_fix = on\n", &Settings::default()), vec![("weather_fix", "on".to_owned())]);
        let e = environment(&s, &layer_in(&d, false, false), false, "20260101-000000");
        assert!(e.iter().any(|(n, v)| n == "MOTHERCORE_WEATHER_FIX" && v == "on"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn priority_and_the_games_task_are_asked_for_only_when_turned_on() {
        let d = scratch("priority");
        let mut s = Settings::default();
        let e = environment(&s, &layer_in(&d, false, false), true, "20260101-000000");
        assert!(!e.iter().any(|(n, _)| n == "MOTHERCORE_PRIORITY" || n == "MOTHERCORE_MMCSS"));
        s.set("priority", "on");
        s.set("mmcss", "on");
        let e = environment(&s, &layer_in(&d, false, false), true, "20260101-000000");
        assert!(e.iter().any(|(n, v)| n == "MOTHERCORE_PRIORITY" && v == "above_normal"));
        assert!(e.iter().any(|(n, v)| n == "MOTHERCORE_MMCSS" && v == "1"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn profiles_pass_console_and_never_set_a_gate_override() {
        let d = scratch("profiles");
        let mut s = Settings::default();
        s.set("console", "performance");
        for (key, value) in crate::profiles::get("performance").unwrap().hooks {
            s.set(key, *value);
        }
        let e = environment(&s, &layer_in(&d, false, false), true, "20260101-000000");
        let get = |e: &[(String, String)], k: &str| e.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str().to_owned());
        assert_eq!(get(&e, "MOTHERCORE_PROFILE").as_deref(), Some("performance"));
        assert!(!e.iter().any(|(n, _)| n.eq_ignore_ascii_case("MOTHERCORE_ALLOW_GATE_VIOLATIONS")));
        assert_eq!(arguments(&s)[3..5], ["--console".to_owned(), "performance".to_owned()]);
        let (file, _) = menu_choices(&s, Some(&layer_in(&d, false, false)));
        assert!(!file.iter().any(|(k, _)| *k == "allow_gate_violations"));
        assert_eq!(file.iter().find(|(k, _)| *k == "profile").map(|(_, v)| v.as_str()), Some("performance"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_customized_preset_profile_uses_its_base_console_in_env_args_and_file() {
        let d = scratch("profile-custom");
        let layer = layer_in(&d, false, true);
        let mut s = Settings::default();
        s.set("console", "performance");
        for (key, value) in crate::profiles::get("performance").unwrap().hooks {
            s.set(key, *value);
        }
        // What the player chose after picking Performance: DLSS at Ultra Quality.
        s.set("upscaler", "dlss ultra quality");
        let e = environment(&s, &layer, true, "20260101-000000");
        let get = |k: &str| e.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        assert_eq!(get("MOTHERCORE_PROFILE").as_deref(), Some("series-x"));
        assert_eq!(arguments(&s)[3..5], ["--console".to_owned(), "series-x".to_owned()]);
        let (file, _) = menu_choices(&s, Some(&layer));
        let val = |k: &str| file.iter().find(|(n, _)| *n == k).map(|(_, v)| v.as_str());
        assert_eq!(val("profile"), Some("series-x"));
        assert_eq!(val("upscaler"), Some("dlss"));
        assert_eq!(val("upscaler_mode"), Some("ultra quality"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_legacy_gate_violation_flag_has_no_effect() {
        let d = scratch("legacy-gate");
        let layer = layer_in(&d, true, false);
        // A saved launcher file from before the checkbox was removed, with the flag on and other
        // explicit choices alongside it.
        let s = Settings::parse("console = performance\nallow_gate_violations = on\nresolution = 2560x1440\nupscaler = dlss quality\nframe_rate = 120\n");
        assert_eq!(s.get("resolution"), "2560x1440");
        assert_eq!(s.get("upscaler"), "dlss quality");
        assert_eq!(s.get("frame_rate"), "120");
        // No gate override reaches the runtime, by variable or by the game's settings file.
        let e = environment(&s, &layer, true, "20260101-000000");
        assert!(!e.iter().any(|(n, _)| n.eq_ignore_ascii_case("MOTHERCORE_ALLOW_GATE_VIOLATIONS")));
        let (file, _) = menu_choices(&s, Some(&layer));
        assert!(!file.iter().any(|(k, _)| *k == "allow_gate_violations"));
        // An F10 file that still carries the flag is not fed back into the launcher.
        assert_eq!(f10_changes("settings.profile = performance\n", "allow_gate_violations = on\n", "", "", true), Vec::<(&'static str, String)>::new());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn mods_are_kept_out_only_when_the_switch_is_off() {
        let d = scratch("mods");
        let mut s = Settings::default();
        let e = environment(&s, &layer_in(&d, false, false), true, "20260101-000000");
        assert!(!e.iter().any(|(n, _)| n == "MOTHERCORE_NO_MODS"));
        s.set("mods", "off");
        let e = environment(&s, &layer_in(&d, false, false), true, "20260101-000000");
        assert!(e.iter().any(|(n, v)| n == "MOTHERCORE_NO_MODS" && v == "1"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn extra_variables_come_last_and_replace_earlier_ones() {
        let d = scratch("env");
        let mut s = Settings::default();
        s.set("game_dir", "D:\\G");
        s.set("audio_lock", "off");
        s.set("extra", "mothercore_audio_lock=1; MOTHERCORE_X = y ;bad=1; MOTHERCORE_=z");
        let e = environment(&s, &layer_in(&d, false, false), true, "20260101-000000");
        let get = |k: &str| e.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
        assert_eq!(get("MOTHERCORE_GAME_DIR"), Some("D:\\G"));
        assert_eq!(get("MOTHERCORE_AUDIO_LOCK"), Some("1"));
        assert_eq!(get("MOTHERCORE_X"), Some("y"));
        assert_eq!(e.iter().filter(|(n, _)| n.eq_ignore_ascii_case("MOTHERCORE_AUDIO_LOCK")).count(), 1);
        assert!(get("BAD").is_none() && get("MOTHERCORE_").is_none());
        let a = arguments(&s);
        assert_eq!(a[0], "run");
        assert_eq!(a[3..5], ["--console".to_owned(), "series-x".to_owned()]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_non_parity_switch_is_labelled_and_never_set_by_the_launcher() {
        let d = scratch("non-parity");
        let e = environment(&Settings::default(), &layer_in(&d, true, true), true, "20260101-000000");
        for name in NON_PARITY_SWITCHES.into_iter().chain(["MOTHERCORE_ALLOW_NON_PARITY"]) {
            assert!(!e.iter().any(|(n, _)| n.eq_ignore_ascii_case(name)), "{name}");
        }
        let _ = std::fs::remove_dir_all(&d);
        for none in ["", "MOTHERCORE_X=1", "MOTHERCORE_ALLOW_NON_PARITY=1", "MOTHERCORE_ASYNC_GEOMETRY=0; MOTHERCORE_SHADER_REPLACE=off"] {
            assert_eq!(non_parity_note(none), None, "{none}");
        }
        assert_eq!(
            non_parity_note("mothercore_async_geometry = 1").as_deref(),
            Some("non-parity: MOTHERCORE_ASYNC_GEOMETRY (ignored without MOTHERCORE_ALLOW_NON_PARITY=1)")
        );
        assert_eq!(
            non_parity_note("MOTHERCORE_ASYNC_GEOMETRY=1; MOTHERCORE_SHADER_REPLACE=D:\\s; MOTHERCORE_ALLOW_NON_PARITY=1").as_deref(),
            Some("non-parity: MOTHERCORE_ASYNC_GEOMETRY, MOTHERCORE_SHADER_REPLACE")
        );
    }

    #[test]
    fn an_extra_variable_named_in_other_text_is_left_out_and_the_rest_taken() {
        // The 11th byte of these names is inside a letter: cut there, they would panic.
        let d = scratch("env-text");
        let mut s = Settings::default();
        s.set("extra", "MOTHERCOR😀X=1; ＭＯＴＨＥＲ=2; МОТHERCORE_Y=3; MOTHERCORE_Z=4; MOTHERCORE_É=5");
        let e = environment(&s, &layer_in(&d, false, false), true, "20260101-000000");
        let get = |k: &str| e.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
        assert_eq!(get("MOTHERCORE_Z"), Some("4"));
        assert_eq!(e.iter().filter(|(n, _)| !n.is_ascii()).count(), 0);
        assert_eq!(e.iter().filter(|(n, _)| matches!(n.as_str(), "MOTHERCORE_Y" | "MOTHERCORE_É")).count(), 0);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn without_a_title_id_every_choice_the_game_takes_by_variable_is_one() {
        // No title id, no game files to write: the choices go by variable. Each key a Play writes
        // has its variable but `texture_upgrades_a_frame` (the title's own option: no variable) and
        // `stream_budget` (on the command line).
        let d = scratch("env-fallback");
        let mut s = Settings::default();
        for (k, v) in [("vsync", "on"), ("fg_backend", "streamline"), ("frame_generation", "dlss 2x"), ("upscaler", "fsr quality"), ("window_mode", "windowed"), ("hdr", "on"), ("perf_panel", "on"), ("ds_triggers", "on"), ("first_person", "on")] {
            s.set(k, v);
        }
        let layer = layer_in(&d, true, true);
        let streamline = d.join("bin").join("streamline");
        std::fs::create_dir_all(&streamline).unwrap();
        std::fs::write(streamline.join("sl.interposer.dll"), b"x").unwrap();
        let e = environment(&s, &layer, false, "20260101-000000");
        let get = |k: &str| e.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
        assert_eq!(get("MOTHERCORE_VSYNC"), Some("on"));
        assert_eq!(get("MOTHERCORE_FG_BACKEND"), Some("streamline"));
        let (file, menu) = menu_choices(&s, Some(&layer));
        let without: Vec<&str> = file
            .iter()
            .chain(menu.iter())
            .map(|(k, _)| *k)
            .filter(|k| !matches!(*k, "upscaler_mode" | "texture_upgrades_a_frame" | "stream_budget") && !FILE_VARIABLES.iter().any(|(n, _)| n == k))
            .collect();
        assert!(without.is_empty(), "no variable for {without:?}");
        let _ = std::fs::remove_dir_all(&d);
    }
}
