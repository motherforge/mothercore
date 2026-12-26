//! NVIDIA DLSS or AMD FSR in place of the title's FidelityFX upscaler
//! (on by default; `MOTHERCORE_UPSCALER=off` leaves the title as it is).
//!
//! The title calls FidelityFX through four imports of
//! `amd_fidelityfx_loader_xbox.dll`; `apps/mothercore` puts [`create_context`],
//! [`destroy_context`], [`query`] and [`dispatch`] in their slots, so the
//! console's FidelityFX code never runs. The descriptions are FidelityFX's
//! public API (`ffx_api.h`, `ffx_upscale.h`): a context is an object of
//! ours, made for DLSS or for FSR ([`crate::fsr`]) as the upscaler taken
//! when the title makes it. On a DLSS context the jitter queries are
//! answered as FSR answers them, and a dispatch is a DLSS evaluation
//! recorded into the title's host list where the dispatch stands; on an
//! FSR context both are AMD's runtime's. The title picks the FidelityFX path
//! only on a Series S; `apps/mothercore` detours its pick, after [`prepare`]
//! or [`crate::fsr::prepare`] said one of the two is ready.
//!
//! FidelityFX Direct ([`DITTO`]) is a third answer, on the FSR path with its own
//! FidelityFX runtime ([`crate::ffx::Library::Ditto`]).
//!
//! Which upscaler answers (the title's own, DLSS or FSR), and at what part
//! of the output size the title renders for DLSS or FSR, is asked for at any
//! time ([`ask_upscaler`], [`ask_scale`]: the layer's settings) and taken up
//! where the title takes up its own
//! settings: at its start and at its frame reset, which makes the
//! render-size targets, the upscaler and its context again from sizes it
//! asks for anew: every reset
//! destroys the title's FidelityFX context and makes it again (its callback
//! 18, "FidelityFX upscaler (FSR)"), so a change between DLSS and FSR is
//! a context of the other kind. The reset's
//! callback that sets those sizes is detoured ([`resetting`]) and what is
//! asked is taken there, so every size the reset reads is the new one and
//! none read before it is; outside a reset the title is answered as it was
//! at the last. A change asks the title for the reset by the request its
//! own settings raise, on the title's render thread as it begins a frame
//! ([`render_frame_begins`]). The thread matters: the render thread tests
//! the request twice at a frame's end, before and after it lets the update
//! thread go on. A reset found at the first test runs while the update
//! thread waits; one found only at the second runs while the update thread
//! builds the next frame, which is then recorded with pointers the reset
//! freed (the cascade shadows' shader instance, for one). Raised on the
//! render thread at its frame's begin, the request is there at the first test.
//!
//! NGX is called by function pointer from the driver's core library
//! (`_nvngx.dll`), not linked: nothing of NVIDIA's is part of this program.
//! Its parameter maps are a C++ interface, called through its table of
//! virtual functions, whose layout is checked at start ([`Layout`]).

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::ID3D12Resource;
use windows::core::Interface;

use crate::object::This;

/// The title's upscaler is answered by DLSS or FSR where the host has one
/// (checked when the title loads; with neither, the title keeps its own).
/// `MOTHERCORE_UPSCALER=off` (or `0`, its number) leaves the title's own, unhooked.
pub fn wanted() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| wanted_for(std::env::var("MOTHERCORE_UPSCALER").ok().as_deref()))
}

/// [`wanted`] for the variable's value: every value but `off` or `0`, the
/// settings' off by its text or its number (`mothercore_hle::settings`).
fn wanted_for(value: Option<&str>) -> bool {
    value.is_none_or(|v| {
        let v = v.trim();
        !(v.eq_ignore_ascii_case("off") || v == "0")
    })
}

#[cfg(test)]
mod wanted_tests {
    use super::wanted_for;

    #[test]
    fn upscaler_off_by_text_or_number_is_unhooked() {
        assert!(wanted_for(None));
        for off in ["off", " OFF ", "0", " 0 "] {
            assert!(!wanted_for(Some(off)), "{off:?}");
        }
        for on in ["dlss", "fsr", "dittosr", "1", "2", "3", ""] {
            assert!(wanted_for(Some(on)), "{on:?}");
        }
    }
}

/// The upscalers: the title's own (TAA2), DLSS, FSR.
pub const OWN: u32 = 0;
pub const DLSS: u32 = 1;
pub const FSR: u32 = 2;
pub const DITTO: u32 = 3;
/// Asked for: the default ([`ask_upscaler`]).
const DEFAULT: u32 = u32::MAX;

/// What is asked for: the upscaler, and the render size as a part of the
/// output size (an `f32`'s bits).
static ASKED_UPSCALER: AtomicU32 = AtomicU32::new(DEFAULT);
static ASKED_SCALE: AtomicU32 = AtomicU32::new(0x3F00_0000);

/// The part of the output the title's own upscaler renders at when nothing
/// else is chosen, and the least it is given (PengVIn's floor for it).
const OWN_SCALE: f32 = 2.0 / 3.0;
const OWN_LEAST: f32 = 0.5;

/// The sizes of the title's own upscaler are hooked ([`own_render_size`]).
static OWN_HOOKED: AtomicBool = AtomicBool::new(false);

/// A render scale was chosen, not left at the settings' default (half, which
/// is meant for DLSS and FSR): only then does the title's own upscaler leave
/// its two thirds.
static SCALE_CHOSEN: AtomicBool = AtomicBool::new(false);

/// When a setting the title's frame reset takes was last changed
/// ([`choice_made`]), in `crate::host::now_ms`; 0, never.
static CHOSEN_MS: AtomicU64 = AtomicU64::new(0);

/// How long such a setting stands unchanged before the reset is asked for:
/// the title makes all its targets again in one, with the picture held for
/// about 1.3 s, and a player stepping through a setting's values asked for
/// one at every step.
const SETTLE_MS: u64 = 500;

/// What the title is answered with: the scale's bits, the upscaler above
/// them ([`UPSCALER_SHIFT`]); nothing until the title first asks.
static TAKEN: AtomicU64 = AtomicU64::new(NOT_TAKEN);
const NOT_TAKEN: u64 = u64::MAX;
const UPSCALER_SHIFT: u32 = 32;

/// Why DLSS and FSR, by their number less one, cannot answer in this run.
static MISSING: [OnceLock<String>; 3] = [const { OnceLock::new() }; 3];

/// The title's request for its frame reset (`g_frame_reset_request`, a
/// byte), as an address; 0 where the reset is not hooked, and what is asked
/// later than the start is then for the next start.
static RESET_REQUEST: AtomicUsize = AtomicUsize::new(0);

/// The title's render thread tells its frames' begins
/// ([`render_frame_begins`]); without them the request is not raised.
static RENDER_THREAD: AtomicBool = AtomicBool::new(false);

/// Why neither DLSS nor FSR answers in this run, where neither can.
static NOT_USED: OnceLock<String> = OnceLock::new();

/// Both sides of the title's render size are multiples of this: it makes
/// targets of a half, a quarter and a sixteenth of the size rounding down
/// and counts the 16-pixel tiles they hold rounding up.
const GRID: i32 = 16;

/// Whether `upscaler` can answer in this run.
fn ready(upscaler: u32) -> bool {
    match upscaler {
        DLSS => NGX.get().is_some(),
        FSR => crate::fsr::ready(crate::ffx::Library::Amd),
        DITTO => crate::fsr::ready(crate::ffx::Library::Ditto),
        _ => true,
    }
}

fn name(upscaler: u32) -> &'static str {
    match upscaler {
        DLSS => "DLSS",
        FSR => "FSR",
        DITTO => "FidelityFX Direct",
        _ => "the title's own",
    }
}

/// The upscaler of what is asked or taken.
fn upscaler_of(taken: u64) -> u32 {
    (taken >> UPSCALER_SHIFT) as u32
}

/// The PCI vendor ids DXGI gives the makers of the cards.
const NVIDIA: u32 = 0x10de;
const AMD: u32 = 0x1002;
const INTEL: u32 = 0x8086;

/// The upscalers the default picks from on a card of `vendor`, the first
/// that is ready: NVIDIA's own on an NVIDIA card, and FSR, which runs on
/// any, on an AMD or an Intel one. (Intel's own would be XeSS; the layer
/// runs only its frame generation, `crate::xefg`.)
fn defaults(vendor: u32) -> [u32; 2] {
    match vendor {
        AMD | INTEL => [FSR, DLSS],
        _ => [DLSS, FSR],
    }
}

/// What answers the title where `asked` is asked for on a card of `vendor`:
/// the upscaler asked for if it is `ready`, else the title's own; for the
/// default, the first of [`defaults`] that is ready, else the title's own.
fn answer(asked: u32, vendor: u32, ready: impl Fn(u32) -> bool) -> u32 {
    match asked {
        DEFAULT => defaults(vendor).into_iter().find(|&u| ready(u)).unwrap_or(OWN),
        u if ready(u) => u,
        _ => OWN,
    }
}

/// The upscaler that should answer and is not `ready`, for [`status`] and
/// the log: the one asked for, or by default DLSS on an NVIDIA card, which
/// another then stands in for.
fn missed(asked: u32, vendor: u32, ready: impl Fn(u32) -> bool) -> Option<u32> {
    let due = if asked == DEFAULT && vendor == NVIDIA { DLSS } else { asked };
    (matches!(due, DLSS | FSR | DITTO) && !ready(due)).then_some(due)
}

/// The vendor id of the card the title runs on; 0 before the host device is
/// made.
fn vendor() -> u32 {
    static VENDOR: OnceLock<u32> = OnceLock::new();
    match VENDOR.get() {
        Some(&vendor) => vendor,
        None => crate::host::host_if_initialized().map_or(0, |h| *VENDOR.get_or_init(|| h.adapter_vendor())),
    }
}

/// The upscaler asked for, as it can answer ([`answer`]); [`status`] says
/// why one that should answer does not.
fn asked_upscaler() -> u32 {
    answer(ASKED_UPSCALER.load(Relaxed), vendor(), ready)
}

fn asked_for() -> u64 {
    let (upscaler, scale) = (asked_upscaler(), ASKED_SCALE.load(Relaxed));
    let scale = if upscaler == OWN {
        own_scale(OWN_HOOKED.load(Relaxed), SCALE_CHOSEN.load(Relaxed), f32::from_bits(scale)).to_bits()
    } else {
        scale
    };
    u64::from(scale) | u64::from(upscaler) << UPSCALER_SHIFT
}

/// The scale the title's own upscaler runs at where `asked` is asked for:
/// its two thirds unless its sizes are `hooked` and a scale was `chosen`.
fn own_scale(hooked: bool, chosen: bool, asked: f32) -> f32 {
    if hooked && chosen { asked.clamp(OWN_LEAST, 1.0) } else { OWN_SCALE }
}

/// Whether a title that has taken `taken` runs as `asked` already. (For its
/// own upscaler [`asked_for`] gives a scale that changes only where the
/// title follows it.)
fn stands(taken: u64, asked: u64) -> bool {
    taken == asked
}

#[cfg(test)]
mod choice_tests {
    use super::{
        AMD, DEFAULT, DITTO, DLSS, FSR, INTEL, NVIDIA, OWN, OWN_SCALE, SETTLE_MS, UPSCALER_SHIFT, answer, missed,
        own_scale, settled, shown_as, stands,
    };

    /// Off in the settings is the title's own on every card, though DLSS is ready; and an
    /// upscaler not used in this run is not shown as on.
    #[test]
    fn off_is_the_titles_own_and_is_shown_so() {
        for vendor in [NVIDIA, AMD, INTEL, 0] {
            assert_eq!(shown_as(true, answer(OWN, vendor, |_| true)), OWN);
            assert_eq!(shown_as(false, answer(DEFAULT, vendor, |_| true)), OWN);
        }
        assert_eq!(shown_as(true, answer(DEFAULT, NVIDIA, |_| true)), DLSS);
    }

    /// With no upscaler set, the maker of the card decides.
    #[test]
    fn the_default_goes_by_the_maker_of_the_card() {
        assert_eq!(answer(DEFAULT, NVIDIA, |_| true), DLSS);
        assert_eq!(answer(DEFAULT, AMD, |_| true), FSR);
        assert_eq!(answer(DEFAULT, INTEL, |_| true), FSR, "the layer has no XeSS upscaler");
        assert_eq!(answer(DEFAULT, 0, |_| true), DLSS, "a maker DXGI does not name");
        // The one ready stands in for the other; with none, the title's own.
        for vendor in [NVIDIA, AMD, INTEL, 0] {
            for only in [DLSS, FSR] {
                assert_eq!(answer(DEFAULT, vendor, |u| u == only), only);
            }
            assert_eq!(answer(DEFAULT, vendor, |_| false), OWN);
        }
    }

    /// An upscaler the player set is taken on every card; one that cannot
    /// run leaves the title's own, never another.
    #[test]
    fn a_set_upscaler_wins_on_every_card() {
        for vendor in [NVIDIA, AMD, INTEL, 0] {
            for set in [OWN, DLSS, FSR, DITTO] {
                assert_eq!(answer(set, vendor, |_| true), set, "{vendor:#x}");
            }
            for set in [DLSS, FSR, DITTO] {
                assert_eq!(answer(set, vendor, |u| u != set), OWN, "{vendor:#x}");
            }
        }
    }

    /// FSR in DLSS's place on an NVIDIA card is said, as is a set upscaler
    /// that is not there; a default that is its maker's is not.
    #[test]
    fn fsr_by_default_on_an_nvidia_card_is_said() {
        let no_dlss = |u| u != DLSS;
        assert_eq!(answer(DEFAULT, NVIDIA, no_dlss), FSR);
        assert_eq!(missed(DEFAULT, NVIDIA, no_dlss), Some(DLSS));
        assert_eq!(missed(DEFAULT, NVIDIA, |_| true), None);
        for vendor in [AMD, INTEL, 0] {
            assert_eq!(missed(DEFAULT, vendor, no_dlss), None, "{vendor:#x}");
        }
        assert_eq!(missed(DLSS, AMD, no_dlss), Some(DLSS));
        assert_eq!(missed(FSR, NVIDIA, no_dlss), None, "FSR was asked for");
        assert_eq!(missed(OWN, NVIDIA, |_| false), None);
    }

    /// The title's frame reset is asked for only where it changes something.
    #[test]
    fn the_frame_reset_is_asked_for_only_by_a_change() {
        let with = |upscaler: u32, scale: f32| u64::from(scale.to_bits()) | u64::from(upscaler) << UPSCALER_SHIFT;
        assert!(stands(with(DLSS, 0.5), with(DLSS, 0.5)));
        assert!(!stands(with(DLSS, 0.5), with(DLSS, 1.0)));
        assert!(!stands(with(DLSS, 0.5), with(FSR, 0.5)));
        assert!(!stands(with(OWN, 0.5), with(OWN, 1.0)));
        assert!(!stands(with(OWN, 0.5), with(DLSS, 0.5)));
        assert!(!stands(with(DLSS, 0.5), with(OWN, 0.5)));
    }

    /// The title's own upscaler keeps its two thirds until a scale is chosen,
    /// and where its sizes could not be hooked.
    #[test]
    fn the_title_s_own_upscaler_takes_a_chosen_scale() {
        assert_eq!(own_scale(true, false, 0.5), OWN_SCALE);
        assert_eq!(own_scale(false, true, 1.0), OWN_SCALE);
        assert_eq!(own_scale(true, true, 1.0), 1.0);
        assert_eq!(own_scale(true, true, 0.5), 0.5);
        assert_eq!(own_scale(true, true, 1.0 / 3.0), 0.5);
    }

    /// Each step through a setting starts the wait anew; none made, none.
    #[test]
    fn a_choice_settles_once_left_alone() {
        assert!(settled(0, 1));
        assert!(!settled(10_000, 10_000));
        assert!(!settled(10_000, 10_000 + SETTLE_MS - 1));
        assert!(settled(10_000, 10_000 + SETTLE_MS));
        // Another thread's later clock.
        assert!(!settled(10_001, 10_000));
    }
}

/// A setting the title's frame reset takes was changed: the reset waits
/// until [`choices_settled`].
pub fn choice_made() {
    CHOSEN_MS.store(crate::host::now_ms().max(1), Relaxed);
}

/// No setting the title's frame reset takes was changed within the last
/// [`SETTLE_MS`]: the reset for the changes made may be asked for.
pub fn choices_settled() -> bool {
    settled(CHOSEN_MS.load(Relaxed), crate::host::now_ms())
}

/// [`choices_settled`] for the last change at `chosen` ms (0: none) and the
/// time `now`.
fn settled(chosen: u64, now: u64) -> bool {
    chosen == 0 || now.saturating_sub(chosen) >= SETTLE_MS
}

/// Asks for an upscaler: [`OWN`], [`DLSS`], [`FSR`] or [`DITTO`]; `None` (or
/// any other number) for the card's default ([`defaults`]). From any thread,
/// taken at the title's frame reset (module comment).
pub fn ask_upscaler(which: Option<u32>) {
    let which = which.filter(|w| matches!(*w, OWN | DLSS | FSR | DITTO)).unwrap_or(DEFAULT);
    if ASKED_UPSCALER.swap(which, Relaxed) != which {
        choice_made();
    }
}

/// Which upscaler answers from the start and why that one, for the start's
/// log, once each was readied or found [`missing`]. Another in place of the
/// one that should answer ([`missed`]) is a warning too: the picture is not
/// what the player takes it for.
pub fn choice_line() -> String {
    let (asked, vendor) = (ASKED_UPSCALER.load(Relaxed), vendor());
    let takes = name(asked_upscaler());
    let by = match (asked, vendor) {
        (DEFAULT, NVIDIA) => "the default on an NVIDIA card",
        (DEFAULT, AMD) => "the default on an AMD card",
        (DEFAULT, INTEL) => "the default on an Intel card",
        (DEFAULT, _) => "the default",
        _ => "the settings' choice",
    };
    let Some(due) = missed(asked, vendor, ready).map(name) else {
        return format!("{takes} answers, {by}");
    };
    let line = format!("{takes} answers: {due}, {by}, is not there");
    tracing::warn!(vendor = format_args!("{vendor:#06x}"), "upscaler: {line}");
    line
}

/// `upscaler` ([`DLSS`] or [`FSR`]) cannot answer in this run: why, for
/// [`status`].
pub fn missing(upscaler: u32, why: &str) {
    if let Some(slot) = upscaler.checked_sub(1).and_then(|i| MISSING.get(i as usize)) {
        let _ = slot.set(why.to_owned());
    }
}

/// Why `upscaler` cannot answer in this run, where [`missing`] was told.
pub(crate) fn why_missing(upscaler: u32) -> Option<&'static str> {
    MISSING.get(upscaler.checked_sub(1)? as usize)?.get().map(String::as_str)
}

/// Asks for a render size of `scale` of the output size (to the title's
/// grid: [`render_size`]); from any thread, taken at the title's frame
/// reset.
pub fn ask_scale(scale: f64) {
    let bits = (scale as f32).to_bits();
    if ASKED_SCALE.swap(bits, Relaxed) != bits {
        SCALE_CHOSEN.store(true, Relaxed);
        choice_made();
    }
}

/// The settings or the environment name a render scale, be it the default's
/// own value. Told before the title runs.
pub fn scale_chosen() {
    SCALE_CHOSEN.store(true, Relaxed);
}

/// The sizes of the title's own upscaler are asked of [`own_render_size`].
pub fn own_sizes_hooked() {
    OWN_HOOKED.store(true, Relaxed);
}

/// The title's frame reset is hooked ([`resetting`] is called from it) and
/// its request is the byte at `request`.
pub fn reset_hooked(request: usize) {
    RESET_REQUEST.store(request, Relaxed);
}

/// The begin of the render thread's frames is hooked
/// ([`render_frame_begins`] is called from it).
pub fn render_thread_hooked() {
    RENDER_THREAD.store(true, Relaxed);
}

/// Neither DLSS nor FSR can answer in this run: why, for [`status`].
pub fn not_used(why: &str) {
    let _ = NOT_USED.set(why.to_owned());
}

/// What is asked for is taken while the title runs.
pub fn live() -> bool {
    NOT_USED.get().is_none() && RESET_REQUEST.load(Relaxed) != 0 && RENDER_THREAD.load(Relaxed)
}

/// For the settings menu: how the upscaler stands against what was asked
/// for: which answers (and FSR's version), why one asked is not there, or
/// when what is asked is taken; empty with nothing to say.
pub fn status() -> String {
    if let Some(why) = NOT_USED.get() {
        return mothercore_core::i18n::format("status.not_there", &[why]);
    }
    let mut said = Vec::new();
    if let Some(due) = missed(ASKED_UPSCALER.load(Relaxed), vendor(), ready) {
        let why = why_missing(due).unwrap_or_else(|| mothercore_core::i18n::text("status.not_readied"));
        said.push(mothercore_core::i18n::format("status.upscaler_missing", &[&name(due), &why]));
    }
    match TAKEN.load(Relaxed) {
        taken if taken != NOT_TAKEN && !stands(taken, asked_for()) => {
            let key = if live() { "status.waits_frame_reset" } else { "status.taken_next_start" };
            said.push(mothercore_core::i18n::text(key).to_owned());
        }
        taken => match upscaler_of(if taken == NOT_TAKEN { asked_for() } else { taken }) {
            DLSS => said.push(mothercore_core::i18n::text("status.dlss_answers").to_owned()),
            DITTO => said.push(match crate::fsr::version(crate::ffx::Library::Ditto) {
                Some(v) => mothercore_core::i18n::format("status.ditto_version_answers", &[&v]),
                None => mothercore_core::i18n::text("status.ditto_answers").to_owned(),
            }),
            FSR => said.push(match crate::fsr::version(crate::ffx::Library::Amd) {
                Some(v) => mothercore_core::i18n::format("status.fsr_version_answers", &[&v]),
                None => mothercore_core::i18n::text("status.fsr_answers").to_owned(),
            }),
            _ => {}
        },
    }
    said.join(" ")
}

/// What the title is answered with: at its first question what is asked,
/// from then on what its last frame reset took ([`resetting`]).
fn taken() -> u64 {
    let asked = asked_for();
    match TAKEN.compare_exchange(NOT_TAKEN, asked, Relaxed, Relaxed) {
        Ok(_) => asked,
        Err(taken) => taken,
    }
}

/// The title's render thread begins a frame: while what is asked is not
/// what the title was answered with, and has stood a moment
/// ([`choices_settled`]), its request for the frame reset is
/// raised, here and on this thread so that the frame's end finds it at its
/// first test (module comment), and at every frame until the reset has
/// taken it.
pub fn render_frame_begins() {
    let request = RESET_REQUEST.load(Relaxed);
    let taken = TAKEN.load(Relaxed);
    if request != 0 && taken != NOT_TAKEN && !stands(taken, asked_for()) && choices_settled() {
        // SAFETY: the title's global in its mapped image, a byte its own
        // code sets to 1 (`frame_reset_request`) and reads on its update
        // and render threads.
        unsafe { (request as *mut u8).write_volatile(1) };
    }
}

/// The upscaler that answers as the title was last told, or as asked
/// before it was told anything (for the settings menu): [`OWN`], [`DLSS`]
/// or [`FSR`].
pub(crate) fn upscaler() -> u32 {
    let told = match TAKEN.load(Relaxed) {
        NOT_TAKEN => asked_for(),
        taken => taken,
    };
    shown_as(wanted() && NOT_USED.get().is_none(), upscaler_of(told))
}

/// The upscaler shown for `told`: the title's own where the layer's is not `used` in this
/// run (off by the variable, or not hooked), whatever was asked, as [`answers`] has it.
fn shown_as(used: bool, told: u32) -> u32 {
    if used { told } else { OWN }
}

/// The upscaler that answers, for the performance panel: its name and, for
/// FSR and FidelityFX Direct, the version running; `None` for the title's own.
pub(crate) fn panel_name() -> Option<String> {
    let with = |name: &str, library| match crate::fsr::running_version(library) {
        Some(v) => format!("{name} {v}"),
        None => name.to_owned(),
    };
    match upscaler() {
        DLSS => Some("DLSS".to_owned()),
        FSR => Some(with("FSR", crate::ffx::Library::Amd)),
        DITTO => Some(with("FidelityFX Direct", crate::ffx::Library::Ditto)),
        _ => None,
    }
}

/// DLSS or FSR answers as the title was last told, or as asked before it
/// was told anything (for the settings menu).
pub(crate) fn on() -> bool {
    upscaler() != OWN
}

/// The title's frame reset is about to set its output and render size, the
/// first thing it makes again: what is asked is taken from here on.
pub fn resetting() {
    crate::slotfree::frame_reset();
    crate::indirect::sizes_reset();
    crate::gbuffer::reset_targets();
    crate::rrhit::clear();
    let asked = asked_for();
    let was = TAKEN.swap(asked, Relaxed);
    if was != asked {
        tracing::info!(
            upscaler = name(upscaler_of(asked)),
            scale = f32::from_bits(asked as u32),
            "upscaler: the settings' choice taken at the title's frame reset"
        );
        say_pool("at the reset");
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_secs(10));
            say_pool("10 s after the reset");
        });
    }
}

/// The alias pool's account with an upscaler change: the title's objects
/// in it and the layouts kept, the pool objects that ended so far and the
/// title textures released while the layer still held their host copy
/// (a list not reset, a staged view).
fn say_pool(when: &str) {
    let [members, layouts, spares, reused] = crate::poolheap::alive();
    let [outlived, ended] = crate::resource::endings();
    let pool_mb = crate::hostmem::now().pools[crate::hostmem::Pool::AliasPool as usize][crate::hostmem::Place::Card as usize] >> 20;
    tracing::info!(when, members, layouts, spares, reused, pool_mb, pool_objects_ended = ended, released_while_held = outlived, "alias pool");
}

/// DLSS or FSR answers in place of the title's own upscaler (for the
/// detour of its pick): the layer answers the title's FidelityFX path.
pub fn answers() -> bool {
    wanted() && NOT_USED.get().is_none() && upscaler_of(taken()) != OWN
}

/// The render size on the path DLSS or FSR answers for an output of `width` x
/// `height` ([`scaled_size`]).
pub fn render_size(width: i32, height: i32) -> (i32, i32) {
    let taken = taken();
    let scale = f64::from(f32::from_bits(taken as u32));
    let (width, height) = scaled_size(width, height, scale, upscaler_of(taken));
    // (Asked while the title's own upscaler runs, it is no size the title renders at.)
    if upscaler_of(taken) != OWN {
        crate::indirect::renders_at(width as u32, height as u32);
    }
    (width, height)
}

/// The render size of the title's own upscaler for an output of `width` x
/// `height`, and its scale; `None` leaves the title its own answer (another
/// upscaler answers, or no scale was chosen).
///
/// After PengVIn's hooks of the same two functions (commit d3d6687,
/// `apps/pengvin/src/pengvin_menu/ultrawide.rs`, GPL-3.0-or-later, see NOTICE).
pub fn own_render_size(width: i32, height: i32) -> Option<((i32, i32), f32)> {
    let taken = taken();
    if upscaler_of(taken) != OWN
        || !OWN_HOOKED.load(Relaxed)
        || !SCALE_CHOSEN.load(Relaxed)
        || width <= 0
        || height <= 0
    {
        return None;
    }
    let scale = f32::from_bits(taken as u32);
    let (w, h) = own_size(width, height, scale);
    crate::indirect::renders_at(w as u32, h as u32);
    Some(((w, h), scale))
}

/// Each side of an output of `width` x `height` at `scale` for the title's
/// own upscaler: even, as an odd width speckles its ray traced lighting; on an
/// output wider than 16:9 a width of whole 16-pixel tiles, as the lighting
/// leaves out a partial last column; and no lone rows in a last tile
/// ([`whole_rows`]). The rules are PengVIn's (`resolution.rs` `aligned_size`).
fn own_size(width: i32, height: i32, scale: f32) -> (i32, i32) {
    let side = |output: i32| (output as f32 * scale) as i32;
    let wide = f64::from(width) / f64::from(height) > 16.0 / 9.0 * 1.01;
    let unit = if wide { GRID } else { 2 };
    ((side(width) / unit * unit).max(2), whole_rows(side(height) & !1).max(2))
}

/// `rows` without the last few where they reach less than four into a
/// 16-pixel tile (PengVIn's trim of a lone row at half size).
fn whole_rows(rows: i32) -> i32 {
    if rows % GRID < 4 { rows / GRID * GRID } else { rows }
}

/// Each side of an output of `width` x `height` at `scale` for `upscaler`:
/// the nearest line of the title's grid ([`GRID`]) that is not past the
/// output's. At native size (scale 1) the output's own lines instead: 1080 is
/// no multiple of the grid, and the grid cut it to 1072, a render size the
/// output then stretched by 8 lines. Every scaled size keeps the grid.
/// (DLAA at the output's own size: ported from Tequila; the same for FSR's
/// native anti-aliasing: after PengVIn. Both GPL-3.0-or-later, see NOTICE.)
fn scaled_size(width: i32, height: i32, scale: f64, upscaler: u32) -> (i32, i32) {
    if scale == 1.0 && upscaler != DLSS {
        return own_size(width, height, 1.0);
    }
    let unit = if scale == 1.0 { 1 } else { GRID };
    let side = |output: i32| {
        let lines = (f64::from(output) * scale / f64::from(unit) + 0.5).floor() as i32;
        lines.min(output / unit).max(1) * unit
    };
    (side(width), side(height))
}

#[cfg(test)]
mod size_tests {
    use super::{DITTO, DLSS, FSR, GRID, OWN_SCALE, own_size, scaled_size};

    #[test]
    fn the_title_s_own_upscaler_renders_the_scale_chosen() {
        assert_eq!(own_size(1920, 1080, 1.0), (1920, 1080));
        assert_eq!(own_size(2560, 1440, 1.0), (2560, 1440));
        assert_eq!(own_size(3840, 2160, 1.0), (3840, 2160));
        assert_eq!(own_size(3840, 2160, 0.5), (1920, 1080));
        // Two thirds as the title makes them itself.
        assert_eq!(own_size(1920, 1080, OWN_SCALE), (1280, 720));
        assert_eq!(own_size(2560, 1440, OWN_SCALE), (1706, 960));
        for (w, h) in [(1920, 1080), (2560, 1440), (3440, 1440), (2560, 1600), (5120, 1440)] {
            for scale in [0.5, 0.58, OWN_SCALE, 0.77, 1.0] {
                let (rw, rh) = own_size(w, h, scale);
                assert_eq!((rw % 2, rh % 2), (0, 0), "{w}x{h} at {scale}");
                assert!(rw <= w && rh <= h, "{w}x{h} at {scale}");
                assert!(w * 9 <= h * 16 || rw % GRID == 0, "{w}x{h} at {scale}: a partial column");
            }
        }
    }

    #[test]
    fn native_dlss_renders_the_output_size_even_off_the_grid() {
        assert_eq!(scaled_size(1920, 1080, 1.0, DLSS), (1920, 1080));
        assert_eq!(scaled_size(2560, 1080, 1.0, DLSS), (2560, 1080));
        assert_eq!(scaled_size(3440, 1440, 1.0, DLSS), (3440, 1440));
        assert_eq!(scaled_size(1366, 768, 1.0, DLSS), (1366, 768));
    }

    #[test]
    fn scaled_sizes_stay_on_the_grid() {
        // The grid as before: whole tiles, never past the output.
        assert_eq!(scaled_size(1920, 1080, 0.999, FSR), (1920, 1072));
        // Native size is the output's own for them too.
        assert_eq!(scaled_size(1920, 1080, 1.0, FSR), (1920, 1080));
        assert_eq!(scaled_size(1920, 1080, 1.0, DITTO), (1920, 1080));
        for (w, h) in [(1920, 1080), (2560, 1440), (3440, 1440), (3840, 2160)] {
            for scale in [f64::from(2.0f32 / 3.0), 0.58, 0.5, f64::from(1.0f32 / 3.0)] {
                for upscaler in [DLSS, FSR] {
                    let (rw, rh) = scaled_size(w, h, scale, upscaler);
                    assert_eq!((rw % GRID, rh % GRID), (0, 0), "{w}x{h} at {scale} for {upscaler}");
                    assert!(rw <= w && rh <= h && rw >= GRID && rh >= GRID, "{w}x{h} at {scale}");
                }
            }
        }
        // 1080 lines at Quality: 720 is on the grid; 1440 at Quality: 960.
        assert_eq!(scaled_size(1920, 1080, f64::from(2.0f32 / 3.0), DLSS), (1280, 720));
        assert_eq!(scaled_size(2560, 1440, f64::from(2.0f32 / 3.0), DLSS), (1712, 960));
    }
}

// FidelityFX API constants (`ffx_api.h`, `ffx_upscale.h`).
const FFX_OK: u32 = 0;
const FFX_ERROR: u32 = 1;
const FFX_UNKNOWN_DESCTYPE: u32 = 2;
const FFX_PARAMETER: u32 = 6;
const CREATE_UPSCALE: u64 = 0x0001_0000;
const DISPATCH_UPSCALE: u64 = 0x0001_0001;
const QUERY_PHASE_COUNT: u64 = 0x0001_0004;
const QUERY_JITTER_OFFSET: u64 = 0x0001_0005;
const QUERY_GPU_MEMORY: u64 = 0x0001_0008;
/// `FFX_UPSCALE_ENABLE_*` create flags.
const FFX_HDR: u32 = 1 << 0;
const FFX_DISPLAY_RESOLUTION_MV: u32 = 1 << 1;
const FFX_MV_JITTERED: u32 = 1 << 2;
const FFX_DEPTH_INVERTED: u32 = 1 << 3;
const FFX_AUTO_EXPOSURE: u32 = 1 << 5;

// NGX constants (`nvsdk_ngx_defs.h`).
const NGX_VERSION_API: u32 = 0x15;
const NGX_ENGINE_CUSTOM: i32 = 0;
const NGX_FEATURE_SUPER_SAMPLING: i32 = 1;
const DLSS_IS_HDR: i32 = 1 << 0;
const DLSS_MV_LOW_RES: i32 = 1 << 1;
const DLSS_MV_JITTERED: i32 = 1 << 2;
const DLSS_DEPTH_INVERTED: i32 = 1 << 3;
const DLSS_AUTO_EXPOSURE: i32 = 1 << 6;
/// `NVSDK_NGX_DLSS_Hint_Render_Preset_M`: the preset requested by default.
const PRESET_M: u32 = 13;

/// `NVSDK_NGX_Result_Success`.
const NGX_SUCCESS: u32 = 1;
/// Consecutive DLSS-RR frames required before releasing an idle DLSS-SR feature.
const SR_RELEASE_HYSTERESIS: u32 = 60;

/// `NVSDK_NGX_SUCCEED`.
pub(crate) fn succeeded(result: u32) -> bool {
    result & 0xFFF0_0000 != 0xBAD0_0000
}

/// What NGX's header says of a failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ResultName {
    /// The header's name for it, without the `NVSDK_NGX_Result_` or
    /// `NVSDK_NGX_Result_FAIL_` before it.
    pub name: &'static str,
    /// The header's comment on it, in short.
    pub meaning: &'static str,
}

/// The name and meaning NGX's header gives a failure (`NVSDK_NGX_Result`).
/// None: a success, or a failure the header has no name for.
///
/// From `include/nvsdk_ngx_defs.h` of NVIDIA/DLSS (commit 9981c63), lines
/// 96 to 178; each arm names the line of its value.
pub(crate) fn result_name(result: u32) -> Option<ResultName> {
    let (name, meaning) = match result {
        // Line 102.
        0xBAD0_0000 => ("Fail", "a failure of no named kind"),
        // Line 106.
        0xBAD0_0001 => (
            "FeatureNotSupported",
            "not supported by this system, card or graphics API",
        ),
        // Line 113.
        0xBAD0_0002 => (
            "PlatformError",
            "an error in the graphics API, the operating system or a library NGX uses, such as NvAPI",
        ),
        // Line 118.
        0xBAD0_0003 => (
            "FeatureAlreadyExists",
            "a feature with the same parameters exists already",
        ),
        // Line 121.
        0xBAD0_0004 => ("FeatureNotFound", "no feature of this handle was found"),
        // Line 125.
        0xBAD0_0005 => (
            "InvalidParameter",
            "a parameter had the wrong value or type, or a required one was missing",
        ),
        // Line 130.
        0xBAD0_0006 => (
            "ScratchBufferTooSmall",
            "a scratch buffer was needed, and none or too small a one was given",
        ),
        // Line 134.
        0xBAD0_0007 => ("NotInitialized", "NGX was not initialised"),
        // Line 138.
        0xBAD0_0008 => (
            "UnsupportedInputFormat",
            "an input buffer has a format that is not supported",
        ),
        // Line 143.
        0xBAD0_0009 => (
            "RWFlagMissing",
            "an output buffer does not allow unordered access",
        ),
        // Line 146.
        0xBAD0_000A => ("MissingInput", "a required input was not given"),
        // Line 150.
        0xBAD0_000B => (
            "UnableToInitializeFeature",
            "the feature could not be initialised, likely because its library was not found",
        ),
        // Line 154.
        0xBAD0_000C => ("OutOfDate", "a newer driver or feature library is needed"),
        // Line 158.
        0xBAD0_000D => ("OutOfGPUMemory", "not enough GPU memory"),
        // Line 161.
        0xBAD0_000E => (
            "UnsupportedFormat",
            "a buffer has a format that is not supported",
        ),
        // Line 165.
        0xBAD0_000F => (
            "UnableToWriteToAppDataPath",
            "NGX has no permission to write to its data folder",
        ),
        // Line 169.
        0xBAD0_0010 => (
            "UnsupportedParameter",
            "a parameter or its value is not supported by this version",
        ),
        // Line 173.
        0xBAD0_0011 => (
            "Denied",
            "NVIDIA has restricted the feature for this application",
        ),
        // Line 177.
        0xBAD0_0012 => (
            "NotImplemented",
            "not implemented in this version of NGX, the driver or the feature library",
        ),
        _ => return None,
    };
    Some(ResultName { name, meaning })
}

/// A result code as a message shows it: the number, and where the header
/// names it ([`result_name`]) the name and meaning, as in
/// `0xbad00005 (InvalidParameter: a parameter had the wrong value ...)`.
pub(crate) fn result_text(result: u32) -> String {
    match result_name(result) {
        Some(ResultName { name, meaning }) => format!("{result:#x} ({name}: {meaning})"),
        None => format!("{result:#x}"),
    }
}

/// A feature's `FeatureInitResult` capability parameter as a message shows
/// it: a result code ([`result_text`]) NGX gives as a signed integer, or
/// that NGX gave none.
pub(crate) fn init_result_text(init_result: Option<i32>) -> String {
    init_result.map_or("not given".to_owned(), |result| result_text(result as u32))
}

#[cfg(test)]
mod result_tests {
    use super::{init_result_text, result_name, result_text, succeeded};

    /// Every failure of the header's `NVSDK_NGX_Result`, in its order.
    const NAMES: [(u32, &str); 19] = [
        (0xBAD0_0000, "Fail"),
        (0xBAD0_0001, "FeatureNotSupported"),
        (0xBAD0_0002, "PlatformError"),
        (0xBAD0_0003, "FeatureAlreadyExists"),
        (0xBAD0_0004, "FeatureNotFound"),
        (0xBAD0_0005, "InvalidParameter"),
        (0xBAD0_0006, "ScratchBufferTooSmall"),
        (0xBAD0_0007, "NotInitialized"),
        (0xBAD0_0008, "UnsupportedInputFormat"),
        (0xBAD0_0009, "RWFlagMissing"),
        (0xBAD0_000A, "MissingInput"),
        (0xBAD0_000B, "UnableToInitializeFeature"),
        (0xBAD0_000C, "OutOfDate"),
        (0xBAD0_000D, "OutOfGPUMemory"),
        (0xBAD0_000E, "UnsupportedFormat"),
        (0xBAD0_000F, "UnableToWriteToAppDataPath"),
        (0xBAD0_0010, "UnsupportedParameter"),
        (0xBAD0_0011, "Denied"),
        (0xBAD0_0012, "NotImplemented"),
    ];

    #[test]
    fn every_failure_of_the_header_has_its_name() {
        for (at, (result, name)) in NAMES.into_iter().enumerate() {
            assert_eq!(result, 0xBAD0_0000 + at as u32, "{name}");
            assert!(!succeeded(result), "{name}");
            assert_eq!(
                result_name(result).map(|named| named.name),
                Some(name),
                "{result:#x}"
            );
        }
    }

    #[test]
    fn every_name_has_a_meaning_of_its_own() {
        let meanings: std::collections::BTreeSet<&str> = NAMES
            .iter()
            .filter_map(|&(result, _)| result_name(result))
            .map(|named| named.meaning)
            .collect();
        assert_eq!(meanings.len(), NAMES.len(), "{meanings:?}");
        assert!(meanings.iter().all(|meaning| !meaning.is_empty()));
    }

    #[test]
    fn a_result_the_header_names_is_shown_with_its_name_and_meaning() {
        assert_eq!(
            result_text(0xBAD0_0005),
            "0xbad00005 (InvalidParameter: a parameter had the wrong value or type, or a required one was missing)"
        );
        assert_eq!(
            result_text(0xBAD0_0000),
            "0xbad00000 (Fail: a failure of no named kind)"
        );
        assert!(result_text(0xBAD0_0012).starts_with("0xbad00012 (NotImplemented: "));
    }

    #[test]
    fn a_result_the_header_does_not_name_is_shown_as_its_number() {
        // One past the header's last, a success and a number of another library's.
        for (result, shown) in [
            (0xBAD0_0013, "0xbad00013"),
            (1, "0x1"),
            (0x8007_000E, "0x8007000e"),
        ] {
            assert_eq!(result_name(result), None, "{shown}");
            assert_eq!(result_text(result), shown);
        }
    }

    #[test]
    fn a_feature_init_result_is_shown_as_the_result_code_it_is() {
        // 0xBAD0000B as NGX gives it, in a signed integer.
        let shown = init_result_text(Some(0xBAD0_000B_u32 as i32));
        assert!(
            shown.starts_with("0xbad0000b (UnableToInitializeFeature: "),
            "{shown}"
        );
        assert_eq!(init_result_text(Some(1)), "0x1");
        assert_eq!(init_result_text(None), "not given");
    }
}

// The core's exports (`nvsdk_ngx.h`; `__cdecl`, the Win64 convention).
type InitProjectId = unsafe extern "C" fn(
    project: *const u8,
    engine: i32,
    engine_version: *const u8,
    data_path: *const u16,
    device: *mut c_void,
    version: u32,
    info: *const CommonInfo,
) -> u32;
pub(crate) type GetParams = unsafe extern "C" fn(out: *mut *mut Params) -> u32;
pub(crate) type DestroyParams = unsafe extern "C" fn(params: *mut Params) -> u32;
pub(crate) type CreateFeature =
    unsafe extern "C" fn(list: *mut c_void, feature: i32, params: *mut Params, handle: *mut *mut c_void) -> u32;
pub(crate) type EvaluateFeature =
    unsafe extern "C" fn(list: *mut c_void, handle: *const c_void, params: *const Params, progress: *const c_void) -> u32;
pub(crate) type ReleaseFeature = unsafe extern "C" fn(handle: *mut c_void) -> u32;
type LogCallback = unsafe extern "C" fn(message: *const u8, level: u32, feature: i32);

/// `NVSDK_NGX_FeatureCommonInfo`.
#[repr(C)]
struct CommonInfo {
    paths: *const *const u16,
    path_count: u32,
    internal: *mut c_void,
    log: Option<LogCallback>,
    log_level: u32,
    other_sinks_off: bool,
}

/// `NVSDK_NGX_Parameter`: a C++ object, its virtual function table first.
#[repr(C)]
pub(crate) struct Params {
    vtable: *const usize,
}

/// Where each `Set` and `Get` overload of `NVSDK_NGX_Parameter` is in its
/// table. Declared: `Set` for u64, f32, f64, u32, i32, D3D11, D3D12,
/// pointer, the same eight `Get`, then `Reset`. MSVC places the overloads
/// of one name in reverse order of declaration; which layout the core has
/// is found at start ([`probe`]).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Layout {
    set_u32: usize,
    set_i32: usize,
    set_f32: usize,
    set_d3d12: usize,
    set_pointer: usize,
    get_u32: usize,
    get_i32: usize,
    get_f32: usize,
    name: &'static str,
}

const LAYOUTS: [Layout; 2] = [
    Layout {
        set_u32: 4,
        set_i32: 3,
        set_f32: 6,
        set_d3d12: 1,
        set_pointer: 0,
        get_u32: 12,
        get_i32: 11,
        get_f32: 14,
        name: "overloads in reverse order",
    },
    Layout {
        set_u32: 3,
        set_i32: 4,
        set_f32: 1,
        set_d3d12: 6,
        set_pointer: 7,
        get_u32: 11,
        get_i32: 12,
        get_f32: 9,
        name: "overloads in declared order",
    },
];

/// A parameter map of NGX's and the layout of its table.
#[derive(Clone, Copy)]
pub(crate) struct Map {
    pub(crate) params: *mut Params,
    pub(crate) layout: Layout,
}

impl Map {
    fn slot(&self, index: usize) -> usize {
        // SAFETY: a live map from the core; its table has 17 entries and
        // every index here is below that.
        unsafe { (*self.params).vtable.add(index).read() }
    }

    pub(crate) fn set_u32(&self, name: &std::ffi::CStr, value: u32) {
        // SAFETY: the table's entry for this overload ([`Layout`]).
        let f: unsafe extern "C" fn(*mut Params, *const u8, u32) =
            unsafe { std::mem::transmute(self.slot(self.layout.set_u32)) };
        // SAFETY: a live map and a terminated name.
        unsafe { f(self.params, name.as_ptr().cast(), value) };
    }

    pub(crate) fn set_i32(&self, name: &std::ffi::CStr, value: i32) {
        // SAFETY: as `set_u32`.
        let f: unsafe extern "C" fn(*mut Params, *const u8, i32) =
            unsafe { std::mem::transmute(self.slot(self.layout.set_i32)) };
        // SAFETY: as `set_u32`.
        unsafe { f(self.params, name.as_ptr().cast(), value) };
    }

    pub(crate) fn set_f32(&self, name: &std::ffi::CStr, value: f32) {
        // SAFETY: as `set_u32`.
        let f: unsafe extern "C" fn(*mut Params, *const u8, f32) =
            unsafe { std::mem::transmute(self.slot(self.layout.set_f32)) };
        // SAFETY: as `set_u32`.
        unsafe { f(self.params, name.as_ptr().cast(), value) };
    }

    pub(crate) fn set_resource(&self, name: &std::ffi::CStr, value: *mut c_void) {
        // SAFETY: as `set_u32`.
        let f: unsafe extern "C" fn(*mut Params, *const u8, *mut c_void) =
            unsafe { std::mem::transmute(self.slot(self.layout.set_d3d12)) };
        // SAFETY: as `set_u32`; NGX holds no reference to the resource.
        unsafe { f(self.params, name.as_ptr().cast(), value) };
    }

    /// A pointer the feature reads at its evaluation (a matrix): it must stay
    /// valid until then.
    pub(crate) fn set_pointer(&self, name: &std::ffi::CStr, value: *const c_void) {
        // SAFETY: as `set_u32`.
        let f: unsafe extern "C" fn(*mut Params, *const u8, *const c_void) =
            unsafe { std::mem::transmute(self.slot(self.layout.set_pointer)) };
        // SAFETY: as `set_u32`.
        unsafe { f(self.params, name.as_ptr().cast(), value) };
    }

    /// A `Get` overload into eight bytes (wider than any of the kinds read).
    fn get(&self, index: usize, name: &std::ffi::CStr) -> Option<u64> {
        let mut out = 0u64;
        // SAFETY: the table's entry; every overload takes a pointer to at
        // most eight bytes.
        let f: unsafe extern "C" fn(*const Params, *const u8, *mut u64) -> u32 =
            unsafe { std::mem::transmute(self.slot(index)) };
        // SAFETY: a live map, a terminated name and eight writable bytes.
        let result = unsafe { f(self.params, name.as_ptr().cast(), &mut out) };
        succeeded(result).then_some(out)
    }

    pub(crate) fn get_i32(&self, name: &std::ffi::CStr) -> Option<i32> {
        self.get(self.layout.get_i32, name).map(|v| v as u32 as i32)
    }

    pub(crate) fn get_u32(&self, name: &std::ffi::CStr) -> Option<u32> {
        self.get(self.layout.get_u32, name).map(|v| v as u32)
    }
}

/// The core's functions and what init gave.
pub(crate) struct Ngx {
    pub(crate) capability: GetParams,
    pub(crate) allocate: GetParams,
    pub(crate) destroy: DestroyParams,
    pub(crate) create: CreateFeature,
    pub(crate) evaluate: EvaluateFeature,
    pub(crate) release: ReleaseFeature,
    pub(crate) layout: Layout,
    preset: u32,
    negate_jitter: bool,
}

// SAFETY: function pointers into the core, and plain values.
unsafe impl Send for Ngx {}
// SAFETY: as above; calls into NGX go under [`LOCK`].
unsafe impl Sync for Ngx {}

static NGX: OnceLock<Ngx> = OnceLock::new();

/// NGX, once [`prepare`] made it ready.
pub(crate) fn ngx() -> Option<&'static Ngx> {
    NGX.get()
}

/// NGX's calls are not thread-safe: every one goes under this.
static LOCK: Mutex<()> = Mutex::new(());

pub(crate) fn lock() -> std::sync::MutexGuard<'static, ()> {
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
pub(crate) fn init_ngx_for_test(
    device: &windows::Win32::Graphics::Direct3D12::ID3D12Device,
    search_dir: &str,
) -> Result<Ngx, String> {
    let (module, core) = load_core()?;
    let init: InitProjectId = unsafe { std::mem::transmute(export(module, c"NVSDK_NGX_D3D12_Init_ProjectID")?) };
    let capability: GetParams = unsafe { std::mem::transmute(export(module, c"NVSDK_NGX_D3D12_GetCapabilityParameters")?) };
    let allocate: GetParams = unsafe { std::mem::transmute(export(module, c"NVSDK_NGX_D3D12_AllocateParameters")?) };
    let destroy: DestroyParams = unsafe { std::mem::transmute(export(module, c"NVSDK_NGX_D3D12_DestroyParameters")?) };
    let create: CreateFeature = unsafe { std::mem::transmute(export(module, c"NVSDK_NGX_D3D12_CreateFeature")?) };
    let evaluate: EvaluateFeature = unsafe { std::mem::transmute(export(module, c"NVSDK_NGX_D3D12_EvaluateFeature")?) };
    let release: ReleaseFeature = unsafe { std::mem::transmute(export(module, c"NVSDK_NGX_D3D12_ReleaseFeature")?) };
    let wdir: &'static [u16] = Box::leak(wide(search_dir).into_boxed_slice());
    let paths: &'static [*const u16] = Box::leak(Box::new([wdir.as_ptr()]));
    unsafe extern "C" fn test_log(message: *const u8, _level: u32, _feature: i32) {
        if !message.is_null() {
            let s = unsafe { std::ffi::CStr::from_ptr(message.cast()) }.to_string_lossy();
            eprintln!("[NGX] {}", s.trim_end());
        }
    }
    let info: &'static CommonInfo = Box::leak(Box::new(CommonInfo {
        paths: paths.as_ptr(),
        path_count: 1,
        internal: std::ptr::null_mut(),
        log: Some(test_log),
        log_level: 1,
        other_sinks_off: false,
    }));
    let data = wide(&std::env::temp_dir().to_string_lossy());
    const PROJECT: &std::ffi::CStr = c"6e0c1f52-5b0a-4c1e-9d63-2f1a7c9b4d10";
    let rc = unsafe {
        init(
            PROJECT.as_ptr().cast(),
            NGX_ENGINE_CUSTOM,
            c"1.0".as_ptr().cast(),
            data.as_ptr(),
            device.as_raw(),
            NGX_VERSION_API,
            info,
        )
    };
    if !succeeded(rc) {
        return Err(format!("NGX init failed ({}; core {core})", result_text(rc)));
    }
    let layout = probe(allocate, destroy).ok_or("NGX parameter layout probe failed")?;
    Ok(Ngx { capability, allocate, destroy, create, evaluate, release, layout, preset: PRESET_M, negate_jitter: false })
}

/// A UTF-16 string, terminated.
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// The folders the registry names for NGX's core, in the order NVIDIA's
/// own loader reads them (`nvsdk_ngx_loader.h`): the driver's keys (a
/// driver installed into the driver store), then the older location, which
/// is the one Wine and Proton set. The loader's first source, a query of
/// the adapter for the same path, is not made.
fn core_folders() -> Vec<String> {
    [
        (r"SYSTEM\CurrentControlSet\Services\nvlddmkm\Parameters\NGXCore", "NGXPath"),
        (r"SYSTEM\CurrentControlSet\Services\nvlddmkm\NGXCore", "NGXPath"),
        (r"SOFTWARE\NVIDIA Corporation\Global\NGXCore", "FullPath"),
    ]
    .into_iter()
    .filter_map(|(key, value)| registry_text(key, value))
    .collect()
}

/// A text value under `HKEY_LOCAL_MACHINE`.
fn registry_text(key: &str, value: &str) -> Option<String> {
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
    let key = wide(key);
    let value = wide(value);
    let mut buffer = vec![0u16; 1024];
    let mut bytes = (buffer.len() * 2) as u32;
    // SAFETY: terminated strings and a buffer of `bytes` bytes.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    if status != 0 {
        return None;
    }
    let len = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    Some(String::from_utf16_lossy(&buffer[..len]))
}

/// Loads NGX's core: from the registry's folders, else by name.
fn load_core() -> Result<(usize, String), String> {
    use windows_sys::Win32::System::LibraryLoader::LoadLibraryW;
    let mut tried = Vec::new();
    let named = core_folders().into_iter().map(|folder| format!(r"{}\_nvngx.dll", folder.trim_end_matches('\\')));
    for path in named.chain(["_nvngx.dll".to_owned(), "nvngx.dll".to_owned()]) {
        let w = wide(&path);
        // SAFETY: a terminated path.
        let module = unsafe { LoadLibraryW(w.as_ptr()) };
        if !module.is_null() {
            return Ok((module as usize, path));
        }
        tried.push(path);
    }
    Err(format!("no NGX core ({})", tried.join(", ")))
}

fn export(module: usize, name: &std::ffi::CStr) -> Result<usize, String> {
    use windows_sys::Win32::System::LibraryLoader::GetProcAddress;
    // SAFETY: a loaded module and a terminated name.
    match unsafe { GetProcAddress(module as _, name.as_ptr().cast()) } {
        Some(f) => Ok(f as usize),
        None => Err(format!("the NGX core has no {}", name.to_string_lossy())),
    }
}

/// The model folder (`MOTHERCORE_DLSS_PATH`), or `dlss\` beside `mothercore.exe` if present:
/// NGX looks for its models there after the program's own folder.
pub(crate) fn model_folder() -> Option<String> {
    folder_of(std::env::var("MOTHERCORE_DLSS_PATH").ok()).or_else(|| {
        std::env::current_exe()
            .ok()
            .and_then(|e| e.parent().map(|d| d.join("dlss")))
            .filter(|d| d.is_dir())
            .map(|d| d.display().to_string())
    })
}

/// The folder a variable of the value `value` names: none where it is not
/// set, empty or blank.
fn folder_of(value: Option<String>) -> Option<String> {
    value.filter(|folder| !folder.trim().is_empty())
}

#[cfg(test)]
#[test]
fn a_variable_that_is_unset_empty_or_blank_names_no_folder() {
    for value in [None, Some(""), Some("  "), Some("\t")] {
        assert_eq!(folder_of(value.map(str::to_owned)), None, "{value:?}");
    }
    let named = Some(r"C:\Mothercore\bin\dlss".to_owned());
    assert_eq!(folder_of(named.clone()), named);
}

/// NGX's own log lines (`MOTHERCORE_DLSS_LOG=1`).
unsafe extern "C" fn ngx_log(message: *const u8, _level: u32, _feature: i32) {
    if message.is_null() {
        return;
    }
    // SAFETY: NGX passes a terminated string, valid for the call.
    let text = unsafe { std::ffi::CStr::from_ptr(message.cast()) };
    // This callback is registered only when MOTHERCORE_DLSS_LOG=1. Keep it at INFO
    // so an opt-in NGX capture is available in ordinary release builds too;
    // the release logging cap intentionally filters DEBUG events.
    tracing::info!(
        "NGX: the library says: {}",
        text.to_string_lossy().trim_end()
    );
}

/// Which layout the core's parameter maps have: an integer and a float set
/// and read back on a map of its own. None if neither layout reads them.
fn probe(allocate: GetParams, destroy: DestroyParams) -> Option<Layout> {
    for layout in LAYOUTS {
        let mut params = std::ptr::null_mut();
        // SAFETY: the core's export; it writes the map's pointer.
        if !succeeded(unsafe { allocate(&mut params) }) || params.is_null() {
            return None;
        }
        let map = Map { params, layout };
        map.set_u32(c"mothercore.probe.u32", 0x1234_5678);
        map.set_f32(c"mothercore.probe.f32", 2.5);
        let whole = map.get_u32(c"mothercore.probe.u32") == Some(0x1234_5678)
            && map.get(layout.get_f32, c"mothercore.probe.f32").map(|v| v as u32) == Some(2.5f32.to_bits());
        // SAFETY: a map from `allocate`.
        unsafe { destroy(params) };
        if whole {
            return Some(layout);
        }
    }
    None
}

/// The preset asked (`MOTHERCORE_DLSS_PRESET`: a letter or the number), else M.
/// Read once, at NGX's start: a value it does not know is said once.
fn preset() -> u32 {
    let value = std::env::var("MOTHERCORE_DLSS_PRESET").ok();
    parse_preset(value.as_deref()).unwrap_or_else(|v| {
        tracing::warn!(
            "MOTHERCORE_DLSS_PRESET=\"{v}\" is no preset NGX has (A to O, or 0 to 15): preset M is asked"
        );
        PRESET_M
    })
}

/// `MOTHERCORE_DLSS_PRESET`'s value as NGX's preset number: `A`..`O` are 1..15,
/// and a number is taken as it is if NGX has it (0, its default, to 15).
/// Unset or blank is M; anything else is the trimmed value, refused.
fn parse_preset(value: Option<&str>) -> Result<u32, &str> {
    let v = value.unwrap_or("").trim();
    if v.is_empty() {
        return Ok(PRESET_M);
    }
    match v.parse::<u32>() {
        Ok(n @ 0..=15) => Ok(n),
        Ok(_) => Err(v),
        Err(_) => match v.to_ascii_uppercase().as_bytes() {
            [c @ b'A'..=b'O'] => Ok(u32::from(c - b'A') + 1),
            _ => Err(v),
        },
    }
}

fn preset_name(preset: u32) -> String {
    match preset {
        1..=15 => char::from(b'A' + (preset - 1) as u8).to_string(),
        n => n.to_string(),
    }
}

/// Makes NGX ready on the host device, before the title runs: loads the
/// core, initialises it with a project identifier, asks whether DLSS is
/// there and checks the parameter maps' layout. Ok: the line to print;
/// Err: why DLSS is not used.
pub fn prepare() -> Result<String, String> {
    let _zone = mothercore_tracy::zone!("upscaler: prepare");
    let host = crate::host::host().ok_or("no host D3D12 device")?;
    let (module, core) = load_core()?;
    let init = export(module, c"NVSDK_NGX_D3D12_Init_ProjectID")?;
    let get_capability = export(module, c"NVSDK_NGX_D3D12_GetCapabilityParameters")?;
    let allocate = export(module, c"NVSDK_NGX_D3D12_AllocateParameters")?;
    let destroy = export(module, c"NVSDK_NGX_D3D12_DestroyParameters")?;
    let create = export(module, c"NVSDK_NGX_D3D12_CreateFeature")?;
    let evaluate = export(module, c"NVSDK_NGX_D3D12_EvaluateFeature")?;
    let release = export(module, c"NVSDK_NGX_D3D12_ReleaseFeature")?;
    // SAFETY: the core's exports, of these signatures (`nvsdk_ngx.h`).
    let (init, get_capability, allocate, destroy, create, evaluate, release): (
        InitProjectId,
        GetParams,
        GetParams,
        DestroyParams,
        CreateFeature,
        EvaluateFeature,
        ReleaseFeature,
    ) = unsafe {
        (
            std::mem::transmute::<usize, InitProjectId>(init),
            std::mem::transmute::<usize, GetParams>(get_capability),
            std::mem::transmute::<usize, GetParams>(allocate),
            std::mem::transmute::<usize, DestroyParams>(destroy),
            std::mem::transmute::<usize, CreateFeature>(create),
            std::mem::transmute::<usize, EvaluateFeature>(evaluate),
            std::mem::transmute::<usize, ReleaseFeature>(release),
        )
    };
    // The model's folder, searched after the program's own (or `dlss\` beside `mothercore.exe`),
    // plus `streamline\` beside `mothercore.exe` if present so locally staged NGX modules such as
    // `nvngx_latewarp.dll` are discovered from either folder.
    let model = model_folder();
    let mut search_dirs: Vec<String> = Vec::new();
    if let Some(m) = &model {
        search_dirs.push(m.clone());
    }
    if let Some(sl_dir) = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|d| d.join("streamline")))
        .filter(|d| d.is_dir())
        .map(|d| d.display().to_string())
        && !search_dirs.iter().any(|existing| existing.eq_ignore_ascii_case(&sl_dir))
    {
        search_dirs.push(sl_dir);
    }
    // Kept for the run: NGX may look in the folders after init returns.
    let paths: &'static [*const u16] = Box::leak(
        search_dirs
            .iter()
            .map(|p| Box::leak(wide(p).into_boxed_slice()).as_ptr())
            .collect(),
    );
    let log = std::env::var_os("MOTHERCORE_DLSS_LOG").is_some_and(|v| v == "1");
    let info: &'static CommonInfo = Box::leak(Box::new(CommonInfo {
        paths: if paths.is_empty() { std::ptr::null() } else { paths.as_ptr() },
        path_count: paths.len() as u32,
        internal: std::ptr::null_mut(),
        log: log.then_some(ngx_log as LogCallback),
        log_level: u32::from(log),
        other_sinks_off: false,
    }));
    // NGX writes its own files (logs) under this folder.
    let data = wide(&std::env::temp_dir().to_string_lossy());
    // A project identifier of ours (GUID form), engine "custom".
    const PROJECT: &std::ffi::CStr = c"6e0c1f52-5b0a-4c1e-9d63-2f1a7c9b4d10";
    // SAFETY: the export, with terminated strings, the live host device and
    // an information block that outlives the call.
    let result = unsafe {
        init(
            PROJECT.as_ptr().cast(),
            NGX_ENGINE_CUSTOM,
            c"1.0".as_ptr().cast(),
            data.as_ptr(),
            host.device.as_raw(),
            NGX_VERSION_API,
            info,
        )
    };
    if !succeeded(result) {
        return Err(format!(
            "NGX init refused ({}; core {core})",
            result_text(result)
        ));
    }
    let layout = probe(allocate, destroy).ok_or("NGX's parameter maps have neither known layout")?;
    let mut caps = std::ptr::null_mut();
    // SAFETY: the export; it writes the map's pointer.
    let result = unsafe { get_capability(&mut caps) };
    if !succeeded(result) || caps.is_null() {
        return Err(format!(
            "NGX gave no capability parameters ({})",
            result_text(result)
        ));
    }
    let map = Map { params: caps, layout };
    let available = map.get_i32(c"SuperSampling.Available");
    let old_driver = map.get_i32(c"SuperSampling.NeedsUpdatedDriver");
    let init_result = map.get_i32(c"SuperSampling.FeatureInitResult");
    // SAFETY: a map from `get_capability`, which the caller destroys.
    unsafe { destroy(caps) };
    if old_driver.is_some_and(|v| v != 0) {
        return Err("DLSS needs a newer driver".to_owned());
    }
    if available != Some(1) {
        return Err(format!(
            "DLSS is not available (SuperSampling.Available {available:?}, FeatureInitResult {}; \
             model folder {})",
            init_result_text(init_result),
            model.as_deref().unwrap_or("none: MOTHERCORE_DLSS_PATH unset")
        ));
    }
    let preset = preset();
    let negate_jitter = parse_negate_jitter(std::env::var("MOTHERCORE_DLSS_JITTER").ok().as_deref());
    let _ = NGX.set(Ngx {
        capability: get_capability,
        allocate,
        destroy,
        create,
        evaluate,
        release,
        layout,
        preset,
        negate_jitter,
    });
    let _ = crate::dlssd::prepare();
    Ok(format!(
        "NGX core {core}, model folder {}, preset {}, parameter maps with {}{}",
        model.as_deref().unwrap_or("none (the program's own)"),
        preset_name(preset),
        layout.name,
        if negate_jitter { ", jitter negated (MOTHERCORE_DLSS_JITTER=negate)" } else { "" }
    ))
}

/// `MOTHERCORE_DLSS_JITTER=negate`, as [`mothercore_core::switch::word`] reads it.
fn parse_negate_jitter(value: Option<&str>) -> bool {
    let value = value.map(std::ffi::OsStr::new);
    mothercore_core::switch::word_in("MOTHERCORE_DLSS_JITTER", value, &["negate"]).is_some()
}

/// The title's mode pick went through the detour: `picked` is what the
/// title's function gave, `answered` what the title is told.
pub fn mode_picked(picked: u32, answered: u32) {
    // Said once at info level, picked and answered alike: a release log then
    // shows whether the title's own temporal pass was replaced by the PC
    // upscaler's dispatch (picked 6, answered 7) or ran as picked. Whether
    // the title additionally accumulates its own pass into the colour the
    // upscaler reads cannot be seen from here; this line is the evidence a
    // log carries for that question.
    static SAID_FIRST: AtomicBool = AtomicBool::new(false);
    if !SAID_FIRST.swap(true, Relaxed) {
        tracing::info!(picked, answered, "upscaler: the title's mode pick, and what it was answered (7 is FidelityFX, answered here)");
    }
    static SAID: AtomicBool = AtomicBool::new(false);
    if picked != answered && !SAID.swap(true, Relaxed) {
        tracing::debug!(picked, answered, "upscaler: the title's mode pick answered with FidelityFX in place of its own, run by DLSS or FSR");
    }
    FORCED.fetch_add(u64::from(picked != answered), Relaxed);
}

/// A DLSS feature and the parameter map it is evaluated with. Released
/// when the last share goes: the context's, and each host list's that
/// evaluated it ([`crate::host::HostList::hold`]), let go once it has run.
struct Feature {
    handle: usize,
    params: usize,
    history: History,
    /// Render and output size it was made for.
    render: [u32; 2],
    output: [u32; 2],
    /// Made to find the exposure itself (the context's flag, or a dispatch
    /// without an exposure texture).
    auto_exposure: bool,
    /// NGX `PerfQualityValue` this feature was created with (strict 1:1 DLAA gating).
    quality: i32,
}

/// Only the dispatch following a successful evaluation can reproject from
/// this feature's history. The title's motion vectors span one frame.
#[derive(Default)]
struct History {
    /// Context dispatches start at one. Zero means the feature has no history.
    next_dispatch: AtomicU64,
}

impl History {
    /// Called under the NGX lock, together with the evaluation.
    fn needs_reset(&self, dispatch: u64, title_reset: bool) -> bool {
        title_reset || self.next_dispatch.load(Relaxed) != dispatch
    }

    /// Whether the feature has a history that `dispatch` does not follow:
    /// one or more dispatches since its last evaluation never reached NGX.
    fn skipped(&self, dispatch: u64) -> bool {
        let next = self.next_dispatch.load(Relaxed);
        next != 0 && next != dispatch
    }

    fn evaluated(&self, dispatch: u64, result: u32) {
        self.next_dispatch.store(if succeeded(result) { dispatch.wrapping_add(1) } else { 0 }, Relaxed);
    }
}

impl Drop for Feature {
    fn drop(&mut self) {
        let Some(ngx) = NGX.get() else { return };
        // Guard NGX release with `GetDeviceRemovedReason()` (ported from Beer
        // `369235953275e4ca2d8cfc7c4b67c37031d09c15`, `crates/beer-gpu/src/dlss.rs`, GPL-3.0-or-later).
        let device_healthy = crate::host::host()
            .is_none_or(|h| unsafe { h.device.GetDeviceRemovedReason() }.is_ok());
        if !device_healthy {
            self.handle = 0;
            self.params = 0;
            return;
        }
        let _held = lock();
        // SAFETY: a handle and a map from the core, used by nothing that is
        // still to run (every list that evaluated it held a share).
        unsafe {
            let result = (ngx.release)(self.handle as *mut c_void);
            if !succeeded(result) {
                tracing::warn!(result = %result_text(result), "DLSS: a feature could not be released");
            }
            (ngx.destroy)(self.params as *mut Params);
        }
        RELEASED.fetch_add(1, Relaxed);
    }
}

/// SR -> RR VRAM handoff helpers so SR and RR scratch VRAM never overlap on `<= 16 GiB` cards.
/// Ported from Beer (`369235953275e4ca2d8cfc7c4b67c37031d09c15`,
/// `crates/beer-gpu/src/dlss.rs`, GPL-3.0-or-later).
const SR_DRAIN_MOST_DISPATCHES: u64 = 8;
const TIGHT_VRAM_MIB: u64 = 17_408;

enum SrHandoff<T> {
    Clear(Option<Arc<T>>),
    Draining(Option<Arc<T>>),
}

fn sr_still_draining<T>(draining: &Option<(std::sync::Weak<T>, u64)>, dispatch: u64) -> bool {
    draining
        .as_ref()
        .is_some_and(|(sr, since)| sr.strong_count() > 0 && dispatch.saturating_sub(*since) < SR_DRAIN_MOST_DISPATCHES)
}

fn hand_off_sr<T>(
    feature: &mut Option<Arc<T>>,
    draining: &mut Option<(std::sync::Weak<T>, u64)>,
    dispatch: u64,
) -> SrHandoff<T> {
    if sr_still_draining(draining, dispatch) {
        return SrHandoff::Draining(None);
    }
    *draining = None;
    let Some(sr) = feature.take() else { return SrHandoff::Clear(None) };
    if Arc::strong_count(&sr) == 1 {
        return SrHandoff::Clear(Some(sr));
    }
    *draining = Some((Arc::downgrade(&sr), dispatch));
    SrHandoff::Draining(Some(sr))
}

fn sr_drain_notice() {
    static SAID: AtomicBool = AtomicBool::new(false);
    if !SAID.swap(true, Relaxed) {
        tracing::info!(
            "DLSS: Ray Reconstruction waits for in-flight Super Resolution submissions to finish on <= 16 GiB cards so SR and RR scratch VRAM never overlap (said once)"
        );
    }
}

fn vram_is_tight() -> bool {
    let mib = crate::host::host().map_or(0, |h| h.adapter_memory() >> 20);
    mib > 0 && mib <= TIGHT_VRAM_MIB
}

/// Official Streamline / DLSS-RR §5.0 exposure contract: returns
/// `(set_dlss_auto_exposure_flag, bind_exposure_texture)`.
/// For DLSS-RR (`rr == true`), never sets `DLSS_AUTO_EXPOSURE`; binds `ExposureTexture`
/// when provided and passes `NULL` when absent so RR2 internal auto-exposure operates
/// without conflicting flags. Keeps SR behavior intact.
/// Ported from Beer (`369235953275e4ca2d8cfc7c4b67c37031d09c15`,
/// `crates/beer-gpu/src/dlss.rs`, GPL-3.0-or-later).
fn resolve_exposure_contract(
    rr: bool,
    ctx_auto_exposure: bool,
    exposure_given: bool,
) -> (bool, bool) {
    if rr {
        (false, exposure_given)
    } else {
        (ctx_auto_exposure || !exposure_given, exposure_given)
    }
}

/// Records a compute-to-compute UAV global barrier on `list` before retrying SR
/// after an RR evaluation failure so any partial RR UAV writes are ordered.
/// Ported from Beer (`369235953275e4ca2d8cfc7c4b67c37031d09c15`,
/// `crates/beer-gpu/src/barriers.rs` & `dlss.rs`, GPL-3.0-or-later).
fn compute_uav_barrier(list: &crate::host::HostList) {
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_BARRIER_ACCESS_UNORDERED_ACCESS, D3D12_BARRIER_GROUP, D3D12_BARRIER_GROUP_0,
        D3D12_BARRIER_SYNC_COMPUTE_SHADING, D3D12_BARRIER_TYPE_GLOBAL, D3D12_GLOBAL_BARRIER,
    };
    list.noted_barrier();
    let global = D3D12_GLOBAL_BARRIER {
        SyncBefore: D3D12_BARRIER_SYNC_COMPUTE_SHADING,
        SyncAfter: D3D12_BARRIER_SYNC_COMPUTE_SHADING,
        AccessBefore: D3D12_BARRIER_ACCESS_UNORDERED_ACCESS,
        AccessAfter: D3D12_BARRIER_ACCESS_UNORDERED_ACCESS,
    };
    let group = D3D12_BARRIER_GROUP {
        Type: D3D12_BARRIER_TYPE_GLOBAL,
        NumBarriers: 1,
        Anonymous: D3D12_BARRIER_GROUP_0 { pGlobalBarriers: &raw const global },
    };
    // SAFETY: open enhanced-barrier command list; `global` outlives the call.
    unsafe { list.list7.Barrier(&[group]) };
}

/// A context the title made.
struct Context {
    flags: u32,
    max_render: [u32; 2],
    max_upscale: [u32; 2],
    feature: Mutex<Option<Arc<Feature>>>,
    /// In-flight SR feature being drained before RR creation on `<= 16 GiB` cards.
    sr_draining: Mutex<Option<(std::sync::Weak<Feature>, u64)>>,
    /// Includes dispatches for which the title's list or inputs were unavailable.
    dispatches: AtomicU64,
    /// What the last feature that could not be made was asked for (render
    /// and output size, auto exposure, quality): not tried again as long as the
    /// title asks the same.
    refused: Mutex<Option<([u32; 2], [u32; 2], bool, i32)>>,
    /// Made for FSR: the runtime's side ([`crate::fsr`]); none, for DLSS.
    fsr: Option<crate::fsr::Context>,
    /// Optional DLSS Ray Reconstruction feature (`MOTHERCORE_DLSS_RR=1`).
    rr_feature: Mutex<Option<Arc<crate::dlssd::Feature>>>,
    /// Last refused RR create request `(render, output, auto_exposure, quality)`.
    rr_refused: Mutex<Option<([u32; 2], [u32; 2], bool, i32)>>,
    /// Temporal history tracker for DLSS Ray Reconstruction evaluations.
    rr_history: History,
    /// True if the previous successful dispatch ran DLSS-RR (forces reset on SR<->RR switch).
    last_was_rr: AtomicBool,
    /// True if `rr_feature` or `rr_refused` holds state to release when RR is disabled.
    rr_has_state: AtomicBool,
    /// True if `feature` (SR) holds a cached NGX feature to release while RR is active.
    sr_has_feature: AtomicBool,
    /// Consecutive successful DLSS-RR evaluations (hysteresis before releasing idle SR).
    rr_streak: AtomicU32,
}

/// Since the start: features made and released, the detour's answers that
/// were not the title's.
static CREATED: AtomicU64 = AtomicU64::new(0);
static RELEASED: AtomicU64 = AtomicU64::new(0);
static FORCED: AtomicU64 = AtomicU64::new(0);
/// Since the last report: evaluations, failed evaluations or creations,
/// resets asked, dispatches with nothing recorded (no host list or
/// resource), dispatches without an exposure texture, queries by type
/// (phase count, jitter, memory, other), and descriptions not known.
static EVALUATED: AtomicU64 = AtomicU64::new(0);
static FAILED: AtomicU64 = AtomicU64::new(0);
static RESETS: AtomicU64 = AtomicU64::new(0);
static SKIPPED: AtomicU64 = AtomicU64::new(0);
static NO_EXPOSURE: AtomicU64 = AtomicU64::new(0);
static QUERIES: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
/// The last dispatch's render and output size.
static SIZES: [AtomicU32; 4] = [const { AtomicU32::new(0) }; 4];

/// Returns the last dispatched `(render, upscale)` dimensions when non-zero.
pub(crate) fn live_sizes() -> Option<([u32; 2], [u32; 2])> {
    let rw = SIZES[0].load(Relaxed);
    let rh = SIZES[1].load(Relaxed);
    let ow = SIZES[2].load(Relaxed);
    let oh = SIZES[3].load(Relaxed);
    (rw > 0 && rh > 0 && ow > 0 && oh > 0).then_some(([rw, rh], [ow, oh]))
}
/// The jitter passed since the last report: x and y, least and most.
static JITTER: Mutex<Option<[f32; 4]>> = Mutex::new(None);
/// Diagnostics: the pre-exposure passed since the last report, least and
/// most, and how many were not finite.
#[cfg(feature = "diagnostics")]
static PRE_EXPOSURE: Mutex<Option<([f32; 2], u64)>> = Mutex::new(None);

/// Diagnostics: what a dispatch asks, as far as it stays the same from
/// frame to frame: the five resources (colour, depth, motion vectors,
/// exposure, output), the render and output sizes, a reset, and whether
/// the pre-exposure and the frame's time are finite and above 0.
#[cfg(feature = "diagnostics")]
#[derive(Clone, Copy, PartialEq, Eq)]
struct Asked {
    resources: [usize; 5],
    sizes: [u32; 4],
    reset: bool,
    sound: [bool; 2],
}

/// Diagnostics: a line at each dispatch that asks something other than the
/// one before it ([`Asked`]), the first 200: the log then has the frame at
/// which the title changed a resource, asked a reset or passed a value no
/// evaluation can use (a picture that goes black and stays so after a
/// change of scene is one of these, or is not the upscaler's).
#[cfg(feature = "diagnostics")]
fn asked(now: Asked, pre_exposure: f32, frame_ms: f32) {
    static LAST: Mutex<Option<Asked>> = Mutex::new(None);
    static SAID: AtomicU64 = AtomicU64::new(0);
    {
        let mut p = PRE_EXPOSURE.lock().unwrap_or_else(|e| e.into_inner());
        let p = p.get_or_insert(([f32::MAX, f32::MIN], 0));
        if pre_exposure.is_finite() {
            p.0 = [p.0[0].min(pre_exposure), p.0[1].max(pre_exposure)];
        } else {
            p.1 += 1;
        }
    }
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if *last == Some(now) {
        return;
    }
    let first = last.is_none();
    *last = Some(now);
    drop(last);
    if first || SAID.fetch_add(1, Relaxed) >= 200 {
        return;
    }
    let [colour, depth, vectors, exposure, output] = now.resources;
    tracing::debug!(
        frame = crate::frame::current(),
        colour = format_args!("{colour:#x}"),
        depth = format_args!("{depth:#x}"),
        motion_vectors = format_args!("{vectors:#x}"),
        exposure = format_args!("{exposure:#x}"),
        output = format_args!("{output:#x}"),
        render = format_args!("{}x{}", now.sizes[0], now.sizes[1]),
        upscale = format_args!("{}x{}", now.sizes[2], now.sizes[3]),
        reset = now.reset,
        pre_exposure,
        frame_ms,
        "upscaler: a dispatch asks other than the one before it"
    );
}

fn header_type(desc: *const u8) -> u64 {
    // SAFETY: the title passes a description, its type first.
    unsafe { desc.cast::<u64>().read_unaligned() }
}

fn read<T: Copy>(desc: *const u8, offset: usize) -> T {
    // SAFETY: a field of the description the title passed, by the layout
    // of `ffx_upscale.h`.
    unsafe { desc.add(offset).cast::<T>().read_unaligned() }
}

/// `ffxCreateContext(context, description, allocator)`: a context for the
/// upscaler taken ([`upscaler_of`]), fixed for its life; with the title's
/// own taken (the title took the FidelityFX path itself), for the default.
/// A context is written whatever the runtime answered: the title does not
/// test the result (`gctx_ffx_fsr_create_context_q`).
///
/// # Safety
/// Called by the title: `context` is null or its writable slot, `desc` null
/// or its description.
pub unsafe extern "system" fn create_context(context: *mut *mut c_void, desc: *const u8, _alloc: *const c_void) -> u32 {
    let _zone = mothercore_tracy::zone!("upscaler: create context");
    if context.is_null() || desc.is_null() {
        return FFX_PARAMETER;
    }
    if header_type(desc) != CREATE_UPSCALE {
        once_unknown("create", header_type(desc));
        return FFX_UNKNOWN_DESCTYPE;
    }
    let upscaler = match upscaler_of(taken()) {
        OWN => [DLSS, FSR, DITTO].into_iter().find(|&u| ready(u)).unwrap_or(DLSS),
        u => u,
    };
    let (fsr, code) = match upscaler {
        FSR | DITTO => {
            let library = if upscaler == DITTO { crate::ffx::Library::Ditto } else { crate::ffx::Library::Amd };
            let (fsr, code) = crate::fsr::create(library, desc);
            (Some(fsr), code)
        }
        _ => (None, FFX_OK),
    };
    let ctx = Context {
        flags: read(desc, 0x10),
        max_render: [read(desc, 0x14), read(desc, 0x18)],
        max_upscale: [read(desc, 0x1C), read(desc, 0x20)],
        feature: Mutex::new(None),
        sr_draining: Mutex::new(None),
        dispatches: AtomicU64::new(0),
        refused: Mutex::new(None),
        fsr,
        rr_feature: Mutex::new(None),
        rr_refused: Mutex::new(None),
        rr_history: History::default(),
        last_was_rr: AtomicBool::new(false),
        rr_has_state: AtomicBool::new(false),
        sr_has_feature: AtomicBool::new(false),
        rr_streak: AtomicU32::new(0),
    };
    tracing::info!(
        upscaler = name(upscaler),
        flags = format_args!("{:#x}", ctx.flags),
        hdr = ctx.flags & FFX_HDR != 0,
        depth_inverted = ctx.flags & FFX_DEPTH_INVERTED != 0,
        auto_exposure = ctx.flags & FFX_AUTO_EXPOSURE != 0,
        max_render = format_args!("{}x{}", ctx.max_render[0], ctx.max_render[1]),
        max_upscale = format_args!("{}x{}", ctx.max_upscale[0], ctx.max_upscale[1]),
        "upscaler: the title made its FidelityFX context"
    );
    // SAFETY: the title's slot for the context.
    unsafe { context.write(Box::into_raw(Box::new(ctx)).cast()) };
    code
}

/// `ffxDestroyContext(context, allocator)`.
///
/// # Safety
/// Called by the title: `context` is null or its slot, holding null or what
/// [`create_context`] wrote.
pub unsafe extern "system" fn destroy_context(context: *mut *mut c_void, _alloc: *const c_void) -> u32 {
    if context.is_null() {
        return FFX_PARAMETER;
    }
    // SAFETY: the title's slot, holding what `create_context` wrote.
    let ctx = unsafe { context.read() };
    if ctx.is_null() {
        return FFX_PARAMETER;
    }
    // SAFETY: made by `create_context`; the title destroys it once.
    drop(unsafe { Box::from_raw(ctx.cast::<Context>()) });
    crate::mask_combine::clear();
    crate::rrhit::clear();
    // SAFETY: the title's slot.
    unsafe { context.write(std::ptr::null_mut()) };
    tracing::debug!("upscaler: the title destroyed its FidelityFX context");
    FFX_OK
}

/// DLSS takes `ceil(8 * area ratio)` phases with a floor of 16 for SR and 32 for RR
/// (DLSS-RR guide §3.6); `MOTHERCORE_DLSS_JITTER_32=0|1` pins the 32-phase floor off or on.
/// Other upscalers keep the truncated count with a floor of 8.
/// Ported from Beer (`369235953275e4ca2d8cfc7c4b67c37031d09c15`,
/// `crates/beer-gpu/src/dlss.rs`, GPL-3.0-or-later).
const SR_MIN_PHASES: i32 = 16;
const RR_MIN_PHASES: i32 = 32;

fn jitter_phase_count_for(render: u32, display: u32, dlss_active: bool, rr: bool) -> i32 {
    jitter_phase_count_with(render, display, dlss_active, jitter_32_override().unwrap_or(rr))
}

fn jitter_phase_count_with(render: u32, display: u32, dlss: bool, floor_32: bool) -> i32 {
    let ratio = display as f32 / render.max(1) as f32;
    let area = 8.0f32 * ratio * ratio;
    if !dlss {
        return (area as i32).max(8);
    }
    (area.ceil() as i32).max(if floor_32 { RR_MIN_PHASES } else { SR_MIN_PHASES })
}

fn jitter_32_override() -> Option<bool> {
    static ASKED: OnceLock<Option<bool>> = OnceLock::new();
    *ASKED.get_or_init(|| parse_jitter_32(std::env::var("MOTHERCORE_DLSS_JITTER_32").ok().as_deref()))
}

fn parse_jitter_32(value: Option<&str>) -> Option<bool> {
    match value?.trim().to_ascii_lowercase().as_str() {
        "1" | "on" | "true" => Some(true),
        "0" | "off" | "false" => Some(false),
        _ => None,
    }
}

/// FSR's Halton number (`ffx_fsr3upscaler.cpp` `halton`).
fn halton(index: i32, base: i32) -> f32 {
    let (mut f, mut result) = (1.0f32, 0.0f32);
    let mut current = index;
    while current > 0 {
        f /= base as f32;
        result += f * (current % base) as f32;
        current = (current as f32 / base as f32).floor() as i32;
    }
    result
}

/// `ffxQuery(context, description)`: on an FSR context the runtime's
/// answer ([`crate::fsr::query`]), else answered here.
///
/// # Safety
/// Called by the title: `context` is null or its slot, holding null or what
/// [`create_context`] wrote; `desc` null or its description.
pub unsafe extern "system" fn query(context: *mut *mut c_void, desc: *mut u8) -> u32 {
    if desc.is_null() {
        return FFX_PARAMETER;
    }
    // SAFETY: the title's slot, holding what `create_context` wrote.
    let ctx = if context.is_null() { std::ptr::null_mut() } else { unsafe { context.read() } };
    if !ctx.is_null() {
        // SAFETY: made by `create_context`, alive until the title destroys
        // it.
        let ctx = unsafe { &*ctx.cast::<Context>() };
        if let Some(fsr) = &ctx.fsr
            && let Some(code) = crate::fsr::query(fsr, desc)
        {
            let i = match header_type(desc) {
                QUERY_PHASE_COUNT => 0,
                QUERY_JITTER_OFFSET => 1,
                _ => 2,
            };
            QUERIES[i].fetch_add(1, Relaxed);
            return code;
        }
    }
    let desc = desc.cast_const();
    match header_type(desc) {
        QUERY_PHASE_COUNT => {
            QUERIES[0].fetch_add(1, Relaxed);
            let render: u32 = read(desc, 0x10);
            let display: u32 = read(desc, 0x14);
            let out: *mut i32 = read(desc, 0x18);
            if render == 0 || out.is_null() {
                return FFX_PARAMETER;
            }
            let (dlss_active, rr) = if !ctx.is_null() {
                // SAFETY: made by `create_context`, alive until destroyed.
                let c = unsafe { &*ctx.cast::<Context>() };
                let is_dlss = c.fsr.is_none();
                (is_dlss, is_dlss && crate::dlssd::active())
            } else {
                let is_dlss = upscaler() == DLSS;
                (is_dlss, is_dlss && crate::dlssd::active())
            };
            let count = jitter_phase_count_for(render, display, dlss_active, rr);
            // SAFETY: the title's out pointer.
            unsafe { out.write(count) };
            FFX_OK
        }
        QUERY_JITTER_OFFSET => {
            QUERIES[1].fetch_add(1, Relaxed);
            let index: i32 = read(desc, 0x10);
            let count: i32 = read(desc, 0x14);
            let (x, y): (*mut f32, *mut f32) = (read(desc, 0x18), read(desc, 0x20));
            if count <= 0 || x.is_null() || y.is_null() {
                return FFX_PARAMETER;
            }
            let i = index.rem_euclid(count) + 1;
            // SAFETY: the title's out pointers.
            unsafe {
                x.write(halton(i, 2) - 0.5);
                y.write(halton(i, 3) - 0.5);
            }
            FFX_OK
        }
        QUERY_GPU_MEMORY => {
            QUERIES[2].fetch_add(1, Relaxed);
            let out: *mut u64 = read(desc, 0x10);
            if out.is_null() {
                return FFX_PARAMETER;
            }
            // SAFETY: `FfxApiEffectMemoryUsage`: total, aliasable.
            unsafe {
                out.write_unaligned(0);
                out.add(1).write_unaligned(0);
            }
            FFX_OK
        }
        other => {
            QUERIES[3].fetch_add(1, Relaxed);
            once_unknown("query", other);
            FFX_UNKNOWN_DESCTYPE
        }
    }
}

fn once_unknown(call: &str, kind: u64) {
    static SAID: AtomicBool = AtomicBool::new(false);
    if !SAID.swap(true, Relaxed) {
        tracing::warn!(call, kind = format_args!("{kind:#x}"), "DLSS: a FidelityFX description of a kind not answered (said once)");
    }
}

fn once_failed(what: &str, result: u32) {
    FAILED.fetch_add(1, Relaxed);
    static SAID: AtomicBool = AtomicBool::new(false);
    if !SAID.swap(true, Relaxed) {
        tracing::error!(
            what,
            result = %result_text(result),
            "DLSS: a call failed; the title's upscaled picture is not written (said once; counted)"
        );
    }
}

/// `NVSDK_NGX_PerfQuality_Value_MaxQuality`: highest upscaling quality mode (non-1:1).
const DLSS_PERF_QUALITY_MAX_QUALITY: i32 = 2;
/// `NVSDK_NGX_PerfQuality_Value_DLAA`: strictly 1:1 native anti-aliasing (`render == output`).
const DLSS_PERF_QUALITY_DLAA: i32 = 5;

/// The perf-quality value for a render-to-output ratio. A size on the
/// title's grid ([`GRID`]) lies a little to either side of its mode's
/// ratio.
fn perf_quality(ratio: f32) -> i32 {
    match ratio {
        r if r >= 0.98 => DLSS_PERF_QUALITY_DLAA,         // DLAA
        r if r >= 0.65 => DLSS_PERF_QUALITY_MAX_QUALITY,  // MaxQuality (0.667)
        r if r >= 0.57 => 1,                              // Balanced (0.58)
        r if r >= 0.49 => 0,                              // MaxPerf (0.5)
        _ => 3,                                           // UltraPerformance (0.333)
    }
}

/// Resolves the NGX `PerfQualityValue` for `(render, output)`: strictly 1:1 `DLAA` (`5`)
/// when `render == output`, otherwise uses `min(rx, ry)` and caps at `MaxQuality` (`2`).
/// Ported from Beer (`369235953275e4ca2d8cfc7c4b67c37031d09c15`,
/// `crates/beer-gpu/src/dlss.rs`, GPL-3.0-or-later).
fn sr_quality(render: [u32; 2], output: [u32; 2]) -> i32 {
    if output[0] > 0 && output[1] > 0 && render == output {
        return DLSS_PERF_QUALITY_DLAA;
    }
    let rx = render[0] as f32 / output[0].max(1) as f32;
    let ry = render[1] as f32 / output[1].max(1) as f32;
    let q = perf_quality(rx.min(ry));
    if q == DLSS_PERF_QUALITY_DLAA { DLSS_PERF_QUALITY_MAX_QUALITY } else { q }
}

/// Whether a cached NGX feature created with `made_quality` may evaluate a dispatch needing
/// `wanted_quality`: `DLAA` (`5`) features are strictly 1:1 and never reused for smaller subrects.
fn feature_quality_compatible(made_quality: i32, wanted_quality: i32) -> bool {
    if made_quality == DLSS_PERF_QUALITY_DLAA || wanted_quality == DLSS_PERF_QUALITY_DLAA {
        made_quality == wanted_quality
    } else {
        true
    }
}

fn dlss_create_flags(ctx_flags: u32, auto_exposure: bool) -> i32 {
    let mut flags = 0;
    if ctx_flags & FFX_HDR != 0 {
        flags |= DLSS_IS_HDR;
    }
    if ctx_flags & FFX_DISPLAY_RESOLUTION_MV == 0 {
        flags |= DLSS_MV_LOW_RES;
    }
    if ctx_flags & FFX_MV_JITTERED != 0 {
        flags |= DLSS_MV_JITTERED;
    }
    if ctx_flags & FFX_DEPTH_INVERTED != 0 {
        flags |= DLSS_DEPTH_INVERTED;
    }
    if auto_exposure {
        flags |= DLSS_AUTO_EXPOSURE;
    }
    flags
}

/// Makes a feature on `list` for a render size up to `render` and an output
/// of `output`.
fn make_feature(
    ngx: &Ngx,
    ctx: &Context,
    list: *mut c_void,
    render: [u32; 2],
    output: [u32; 2],
    quality: i32,
    auto_exposure: bool,
) -> Option<Feature> {
    let _zone = mothercore_tracy::zone!("upscaler: make the feature");
    let mut params = std::ptr::null_mut();
    // SAFETY: the export; it writes the map's pointer.
    let result = unsafe { (ngx.allocate)(&mut params) };
    if !succeeded(result) || params.is_null() {
        once_failed("allocating a parameter map", result);
        return None;
    }
    let map = Map { params, layout: ngx.layout };
    let flags = dlss_create_flags(ctx.flags, auto_exposure);
    map.set_u32(c"CreationNodeMask", 1);
    map.set_u32(c"VisibilityNodeMask", 1);
    map.set_u32(c"Width", render[0]);
    map.set_u32(c"Height", render[1]);
    map.set_u32(c"OutWidth", output[0]);
    map.set_u32(c"OutHeight", output[1]);
    map.set_i32(c"PerfQualityValue", quality);
    map.set_i32(c"DLSS.Feature.Create.Flags", flags);
    map.set_i32(c"DLSS.Enable.Output.Subrects", 0);
    map.set_i32(c"FreeMemOnReleaseFeature", 1);
    for hint in [
        c"DLSS.Hint.Render.Preset.DLAA",
        c"DLSS.Hint.Render.Preset.Quality",
        c"DLSS.Hint.Render.Preset.Balanced",
        c"DLSS.Hint.Render.Preset.Performance",
        c"DLSS.Hint.Render.Preset.UltraPerformance",
        c"DLSS.Hint.Render.Preset.UltraQuality",
    ] {
        map.set_u32(hint, ngx.preset);
    }
    let mut handle = std::ptr::null_mut();
    // (What the feature takes of the card is in no pool of the account:
    // the system's figures around its making say it.)
    let memory = |when| {
        if let Some(host) = crate::host::host() {
            host.log_video_memory(when);
        }
    };
    memory("right before the DLSS feature is made");
    // SAFETY: an open host list, a map of the core's and its out pointer.
    let result = unsafe { (ngx.create)(list, NGX_FEATURE_SUPER_SAMPLING, params, &mut handle) };
    memory("right after the DLSS feature is made");
    if !succeeded(result) || handle.is_null() {
        // SAFETY: a map from `allocate`.
        unsafe { (ngx.destroy)(params) };
        once_failed("creating the feature", result);
        return None;
    }
    CREATED.fetch_add(1, Relaxed);
    tracing::info!(
        render = format_args!("{}x{}", render[0], render[1]),
        output = format_args!("{}x{}", output[0], output[1]),
        perf_quality = quality,
        preset = preset_name(ngx.preset),
        flags = format_args!("{flags:#x}"),
        "DLSS: feature made"
    );
    Some(Feature {
        handle: handle as usize,
        params: params as usize,
        history: History::default(),
        render,
        output,
        auto_exposure,
        quality,
    })
}

/// A title resource's host copy, made readable as a draw's shader view is
/// (`draw.rs` `readable`): the title hands its upscaler inputs in a layout
/// shaders read them in.
pub(crate) fn input_resource<'a>(list: &crate::host::HostList, resource: This) -> Option<&'a ID3D12Resource> {
    const NON_PIXEL_SHADER_RESOURCE: u32 = 0x40;
    if resource.is_null() {
        return None;
    }
    let aliased = crate::resource::alias_of(resource).is_some_and(|source| crate::texture::alias(list, resource, source));
    #[cfg(feature = "diagnostics")]
    if !aliased
        && let Some(t) = crate::resource::host_resource(resource)
        && crate::texture::title_written(t)
    {
        crate::texture::used(resource);
    }
    #[cfg(not(feature = "diagnostics"))]
    let _ = aliased;
    crate::list::uses(list, resource, NON_PIXEL_SHADER_RESOURCE);
    crate::resource::host_resource(resource)
}

/// The output's host copy: the title hands its upscaler an output in the
/// unordered access layout.
pub(crate) fn output_resource<'a>(list: &crate::host::HostList, resource: This) -> Option<&'a ID3D12Resource> {
    const UNORDERED_ACCESS: u32 = 0x8;
    if resource.is_null() {
        return None;
    }
    crate::list::uses(list, resource, UNORDERED_ACCESS);
    crate::resource::host_resource(resource)
}

/// The title's two upscaler masks (reactive, then transparency), each moved
/// to the compute-read state the evaluation needs when the title handed it
/// over in another (its mask pass writes them in the unordered-access state),
/// and put back by [`masks_back`] after the evaluation, as
/// [`crate::fsr::dispatch`] does. Their stated states are the resource
/// entries' `state` fields at description offsets `0x100` (reactive) and
/// `0x130` (transparency). Returns what was moved: the resource and its
/// legacy states before and after.
fn masks_to_read(
    list: &crate::host::HostList,
    reactive: This,
    transparency: This,
    desc: *const u8,
) -> Vec<(usize, u32, u32)> {
    let needed = crate::ffx::STATE_COMPUTE_READ;
    let mut moved = Vec::new();
    for (resource, state) in [
        (reactive, read::<u32>(desc, 0x100)),
        (transparency, read::<u32>(desc, 0x130)),
    ] {
        if resource.is_null() || state & needed != 0 || crate::resource::host_side(resource).is_none() {
            continue;
        }
        let (from, to) = (crate::fsr::legacy_state(state), crate::fsr::legacy_state(needed));
        crate::barriers::title_transition(list, resource as usize, u32::MAX, from, to);
        moved.push((resource as usize, from, to));
    }
    moved
}

/// Puts back the masks [`masks_to_read`] moved to the readable state.
fn masks_back(list: &crate::host::HostList, moved: &[(usize, u32, u32)]) {
    for &(resource, from, to) in moved {
        crate::barriers::title_transition(list, resource, u32::MAX, to, from);
    }
}

fn clear_rr_feature(ctx: &Context) {
    let old = ctx.rr_feature.lock().unwrap_or_else(|e| e.into_inner()).take();
    // Drop outside the mutex: `Feature::drop` acquires `crate::dlss::lock()`.
    drop(old);
}

#[allow(clippy::too_many_arguments)]
fn try_eval_rr(
    ctx: &Context,
    list: &crate::host::HostList,
    state: &mut crate::draw::State,
    gb_targets: Option<crate::gbuffer::FrameTargets>,
    color: &ID3D12Resource,
    depth: &ID3D12Resource,
    vectors: &ID3D12Resource,
    exposure: Option<&ID3D12Resource>,
    title_reactive: Option<&ID3D12Resource>,
    title_transparency: Option<&ID3D12Resource>,
    out: &ID3D12Resource,
    render: [u32; 2],
    upscale: [u32; 2],
    jitter: [f32; 2],
    scale: [f32; 2],
    pre_exposure: f32,
    frame_ms: f32,
    planes: [f32; 2],
    fov: f32,
    reset: bool,
    dispatch: u64,
    auto_exposure: bool,
) -> Option<bool> {
    let Some(targets) = gb_targets else {
        ctx.rr_streak.store(0, Relaxed);
        crate::dlssd::note_fallback("no matching G-buffer MRT pass this frame");
        return None;
    };

    let wanted_render = [ctx.max_render[0].max(render[0]), ctx.max_render[1].max(render[1])];
    let wanted_quality = crate::dlssd::strict_perf_quality(render, upscale);
    // Exposure contract (Beer `369235953275e4ca2d8cfc7c4b67c37031d09c15`, `dlss.rs:4820`):
    // never set `DLSS_AUTO_EXPOSURE` on RR feature creation; bind `ExposureTexture` when given.
    let (rr_auto_exposure, rr_bind_exposure) =
        resolve_exposure_contract(true, auto_exposure, exposure.is_some());
    let rr_exposure = exposure.filter(|_| rr_bind_exposure);
    let asked = (wanted_render, upscale, rr_auto_exposure, wanted_quality);
    // Avoid running the G-buffer unpack compute pass when creation was already refused
    // for these exact parameters.
    if ctx.rr_has_state.load(Relaxed)
        && *ctx.rr_refused.lock().unwrap_or_else(|e| e.into_inner()) == Some(asked)
    {
        ctx.rr_streak.store(0, Relaxed);
        crate::dlssd::note_fallback("CreateFeature(13) previously refused");
        return None;
    }

    // Fused RR `InColor` NaN/Inf/negative sanitization (`<= 65000.0`) + 3x3 spatial-contrast
    // firefly guard & mask combiner (`mask_combine::record_rr`).
    let sanitize_color = crate::mask_combine::sanitize_color_enabled();
    let rr_prep = crate::mask_combine::record_rr(
        list,
        state,
        title_reactive,
        title_transparency,
        color,
        Some(crate::mask_combine::RrMaskFormat::BiasR8Unorm),
        sanitize_color,
        render,
        wanted_render,
    );

    let depth_inverted = ctx.flags & FFX_DEPTH_INVERTED != 0;
    let aspect = render[0] as f32 / render[1].max(1) as f32;
    let camera = crate::dlssfg::current_camera_for_rr(planes, fov, depth_inverted)
        .or_else(|| crate::gbuffer::fallback_camera_for_rr(planes, fov, aspect, depth_inverted));
    let reactive_color_src = (rr_prep.mask.is_none() && title_reactive.is_none()).then_some(color);
    let hit_snapshot = crate::rrhit::take_for_decode();
    let hit_held = if hit_snapshot.is_none() {
        crate::gbuffer::take_hit_distance()
    } else {
        None
    };
    let Some(unpacked) = crate::gbuffer::unpack_frame(
        list,
        state,
        render,
        targets,
        camera.map(|(_, _, basis)| basis),
        Some(depth),
        planes,
        depth_inverted,
        reactive_color_src,
        hit_snapshot,
        hit_held,
    ) else {
        ctx.rr_streak.store(0, Relaxed);
        crate::dlssd::note_fallback("G-buffer unpack pass failed");
        return None;
    };

    let mut made_here = false;
    let mut create_err: Option<String> = None;

    // Never hold `crate::dlss::lock()` across `dlssd::Feature::create`: it locks internally.
    let (rr_feature, old) = {
        let mut slot = ctx.rr_feature.lock().unwrap_or_else(|e| e.into_inner());
        let fits = slot
            .as_ref()
            .is_some_and(|f| f.fits(render, upscale, rr_auto_exposure, crate::dlssd::RoughnessMode::PackedInNormalsW));
        let mut refused = ctx.rr_refused.lock().unwrap_or_else(|e| e.into_inner());
        if fits {
            (slot.clone(), None)
        } else if *refused == Some(asked) {
            (None, slot.take())
        } else {
            // Drain in-flight SR submissions before creating RR on `<= 16 GiB` cards so
            // SR and RR scratch VRAM never overlap (Beer `hand_off_sr`).
            if vram_is_tight() {
                let (taken, waiting) = {
                    let mut sr_slot = ctx.feature.lock().unwrap_or_else(|e| e.into_inner());
                    let mut draining = ctx.sr_draining.lock().unwrap_or_else(|e| e.into_inner());
                    match hand_off_sr(&mut sr_slot, &mut draining, dispatch) {
                        SrHandoff::Clear(taken) => (taken, false),
                        SrHandoff::Draining(taken) => (taken, true),
                    }
                };
                if let Some(old_sr) = taken {
                    ctx.sr_has_feature.store(false, Relaxed);
                    crate::host::retire(old_sr);
                }
                if waiting {
                    sr_drain_notice();
                    drop(refused);
                    drop(slot);
                    crate::gbuffer::finish_unpack_barriers(list, &unpacked);
                    ctx.rr_streak.store(0, Relaxed);
                    return None;
                }
            }
            made_here = true;
            crate::cardzones::own(list, CARD_UPSCALING);
            let mut cdesc = crate::dlssd::CreateDesc::new(
                wanted_render,
                upscale,
                dlss_create_flags(ctx.flags, rr_auto_exposure),
            );
            cdesc.perf_quality = Some(wanted_quality);
            ctx.rr_has_state.store(true, Relaxed);
            match crate::dlssd::Feature::create(&list.list, &cdesc) {
                Ok(made) => {
                    *refused = None;
                    let feat = Some(Arc::new(made));
                    let old = std::mem::replace(&mut *slot, feat.clone());
                    (feat, old)
                }
                Err(err) => {
                    *refused = Some(asked);
                    create_err = Some(err);
                    (None, slot.take())
                }
            }
        }
    };
    drop(old);

    let Some(rr_feature) = rr_feature else {
        crate::gbuffer::finish_unpack_barriers(list, &unpacked);
        if made_here {
            state.after_foreign(list);
        }
        ctx.rr_streak.store(0, Relaxed);
        let reason = create_err.as_deref().unwrap_or("CreateFeature(13) previously refused");
        crate::dlssd::note_fallback(reason);
        return None;
    };

    let was_rr = ctx.last_was_rr.load(Relaxed);
    let rr_reset = ctx.rr_history.needs_reset(dispatch, reset) || !was_rr;

    crate::cardzones::own(list, "layer: upscaler (DLSS-RR)");
    crate::cardzones::own(list, CARD_UPSCALING);
    let eval_color = rr_prep.color.as_ref().unwrap_or(color);
    let eval_reactive = rr_prep
        .mask
        .as_ref()
        .or(title_reactive)
        .or(unpacked.reactive_mask.as_ref());
    let inputs = crate::dlssd::EvalInputs {
        color: eval_color,
        output: out,
        depth,
        motion_vectors: vectors,
        exposure: rr_exposure,
        diffuse_albedo: &unpacked.diffuse_albedo,
        specular_albedo: &unpacked.specular_albedo,
        normals: &unpacked.normals,
        roughness: None,
        specular_hit_distance: unpacked.specular_hit_distance.as_ref(),
        diffuse_hit_distance: None,
        specular_mvec: None,
        reactive_mask: eval_reactive,
        transparency_mask: title_transparency,
        world_to_view: camera.map(|(v, _, _)| v),
        view_to_clip: camera.map(|(_, p, _)| p),
        render,
        jitter,
        mv_scale: scale,
        pre_exposure,
        exposure_scale: 1.0,
        frame_time_ms: frame_ms,
        reset: rr_reset,
    };
    // Never hold `crate::dlss::lock()` across `evaluate`: it locks internally.
    let eval_result = rr_feature.evaluate(&list.list, &inputs);
    crate::gbuffer::finish_unpack_barriers(list, &unpacked);
    state.after_foreign(list);
    list.hold(Box::new(rr_feature));

    match eval_result {
        Ok(()) => {
            ctx.rr_history.evaluated(dispatch, NGX_SUCCESS);
            ctx.last_was_rr.store(true, Relaxed);
            // VRAM hygiene with hysteresis: release any idle DLSS-SR feature only after
            // `SR_RELEASE_HYSTERESIS` consecutive RR successes so transient G-buffer misses
            // never thrash SR/RR creation.
            let streak = ctx.rr_streak.fetch_add(1, Relaxed).saturating_add(1);
            if streak >= SR_RELEASE_HYSTERESIS && ctx.sr_has_feature.swap(false, Relaxed) {
                let idle_sr = ctx.feature.lock().unwrap_or_else(|e| e.into_inner()).take();
                if let Some(old_sr) = idle_sr {
                    crate::host::retire(old_sr);
                }
            }
            let reactive_src = if rr_prep.mask.is_some() {
                "combined+firefly"
            } else if title_reactive.is_some() {
                "title"
            } else if unpacked.reactive_mask.is_some() {
                "hdr-luma"
            } else {
                "none"
            };
            crate::dlssd::note_evaluated(
                camera.is_some(),
                unpacked.specular_hit_distance.is_some(),
                reactive_src,
            );
            crate::overlay::perf::note_upscale(render, upscale);
            Some(rr_reset)
        }
        Err(rc) => {
            ctx.rr_history.evaluated(dispatch, rc);
            ctx.rr_streak.store(0, Relaxed);
            clear_rr_feature(ctx);
            crate::dlssd::note_fallback(&format!("EvaluateFeature failed ({})", result_text(rc)));
            None
        }
    }
}

/// What the card's time in the feature's making and evaluation goes under
/// (`crate::cardzones`).
pub(crate) const CARD_UPSCALING: &str = "layer: DLSS upscaling";

/// `ffxDispatch(context, description)`: on an FSR context the runtime's
/// dispatch ([`crate::fsr::dispatch`]), else DLSS evaluated where the
/// title's list stands.
///
/// # Safety
/// Called by the title: `context` is null or its slot, holding null or what
/// [`create_context`] wrote; `desc` null or its description.
pub unsafe extern "system" fn dispatch(context: *mut *mut c_void, desc: *const u8) -> u32 {
    let _zone = mothercore_tracy::zone!("upscaler: evaluate");
    if context.is_null() || desc.is_null() {
        return FFX_PARAMETER;
    }
    if header_type(desc) != DISPATCH_UPSCALE {
        once_unknown("dispatch", header_type(desc));
        return FFX_UNKNOWN_DESCTYPE;
    }
    // SAFETY: the title's slot, holding what `create_context` wrote.
    let ctx = unsafe { context.read() };
    if ctx.is_null() {
        return FFX_PARAMETER;
    }
    // SAFETY: made by `create_context`, alive until the title destroys it.
    let ctx = unsafe { &*ctx.cast::<Context>() };
    let title_list = read::<usize>(desc, 0x10) as This;
    // `FfxApiResource`: the resource first, 0x30 bytes each.
    let resource = |offset: usize| read::<usize>(desc, offset) as This;
    let (color, depth, vectors, exposure, reactive, transparency, out) = (
        resource(0x18),
        resource(0x48),
        resource(0x78),
        resource(0xA8),
        resource(0xD8),
        resource(0x108),
        resource(0x138),
    );
    let mut jitter: [f32; 2] = [read(desc, 0x168), read(desc, 0x16C)];
    // Sanitize non-finite inputs before DLSS evaluation so a single NaN/Inf
    // cannot poison temporal history (ported from Beer `369235953275e4ca2d8cfc7c4b67c37031d09c15`,
    // `crates/beer-gpu/src/dlss.rs`, GPL-3.0-or-later).
    for j in &mut jitter {
        if !j.is_finite() {
            *j = 0.0;
        }
    }
    if ctx.fsr.is_none() && NGX.get().is_some_and(|ngx| ngx.negate_jitter) {
        jitter = [-jitter[0], -jitter[1]];
    }
    let mut scale: [f32; 2] = [read(desc, 0x170), read(desc, 0x174)];
    for s in &mut scale {
        if !s.is_finite() || *s == 0.0 {
            *s = 1.0;
        }
    }
    let render: [u32; 2] = [read(desc, 0x178), read(desc, 0x17C)];
    let upscale: [u32; 2] = [read(desc, 0x180), read(desc, 0x184)];
    let raw_frame_ms: f32 = read(desc, 0x190);
    let frame_ms: f32 = if raw_frame_ms.is_finite() && raw_frame_ms >= 0.0 {
        raw_frame_ms
    } else {
        16.667
    };
    let raw_pre_exposure: f32 = read(desc, 0x194);
    let pre_exposure: f32 = if raw_pre_exposure.is_finite() && raw_pre_exposure > 0.0 {
        raw_pre_exposure
    } else {
        1.0
    };
    let reset = read::<u8>(desc, 0x198) != 0;
    let dispatch_flags: u32 = read(desc, 0x1AC);
    if dispatch_flags != 0 && ctx.fsr.is_none() {
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Relaxed) {
            tracing::warn!(flags = format_args!("{dispatch_flags:#x}"), "DLSS: a dispatch has FidelityFX flags DLSS has no input for (said once)");
        }
    }
    for (i, v) in render.iter().chain(&upscale).enumerate() {
        SIZES[i].store(*v, Relaxed);
    }
    {
        let mut j = JITTER.lock().unwrap_or_else(|e| e.into_inner());
        let j = j.get_or_insert([f32::MAX, f32::MIN, f32::MAX, f32::MIN]);
        *j = [j[0].min(jitter[0]), j[1].max(jitter[0]), j[2].min(jitter[1]), j[3].max(jitter[1])];
    }
    {
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Relaxed) {
            tracing::debug!(
                render = format_args!("{}x{}", render[0], render[1]),
                upscale = format_args!("{}x{}", upscale[0], upscale[1]),
                jitter = format_args!("{} {}", jitter[0], jitter[1]),
                motion_scale = format_args!("{} {}", scale[0], scale[1]),
                frame_ms,
                pre_exposure,
                reset,
                exposure_given = !exposure.is_null(),
                upscaler = if ctx.fsr.is_some() { "FSR" } else { "DLSS" },
                "upscaler: the title's first upscaler dispatch"
            );
        }
    }
    #[cfg(feature = "diagnostics")]
    asked(
        Asked {
            resources: [color, depth, vectors, exposure, out].map(|r| r as usize),
            sizes: [render[0], render[1], upscale[0], upscale[1]],
            reset,
            sound: [raw_pre_exposure.is_finite() && raw_pre_exposure > 0.0, raw_frame_ms.is_finite() && raw_frame_ms > 0.0],
        },
        raw_pre_exposure,
        raw_frame_ms,
    );
    if let Some(fsr) = &ctx.fsr {
        return crate::fsr::dispatch(fsr, ctx.flags, desc, title_list);
    }
    let Some(ngx) = NGX.get() else { return FFX_ERROR };
    let dispatch = ctx.dispatches.fetch_add(1, Relaxed).wrapping_add(1);
    let mut code = FFX_ERROR;
    let mut ran = false;
    let (title_color, title_depth, title_vectors, title_out) = (color, depth, vectors, out);
    crate::list::with_state(title_list, |list, state| {
        ran = true;
        // Resolve title inputs first so any alias refresh runs before a G-buffer dump copies them,
        // then always drain tracked G-buffer MRT passes once per upscale dispatch so `FRAME.passes`
        // never leaks across frames (zero overhead when off).
        let found = (
            input_resource(list, color),
            input_resource(list, depth),
            input_resource(list, vectors),
            output_resource(list, out),
        );
        let gb_targets = if crate::gbuffer::should_track() {
            crate::gbuffer::finish_frame(list, render, title_color, title_depth, title_vectors)
        } else {
            None
        };
        let (Some(color_res), Some(depth_res), Some(vectors_res), Some(out_res)) = found else {
            SKIPPED.fetch_add(1, Relaxed);
            static SAID: AtomicBool = AtomicBool::new(false);
            if !SAID.swap(true, Relaxed) {
                tracing::warn!(
                    colour = found.0.is_some(),
                    depth = found.1.is_some(),
                    motion_vectors = found.2.is_some(),
                    output = found.3.is_some(),
                    "DLSS: a dispatch recorded nothing; a resource the title named has no host copy (false), and the \
                     output keeps what it had (said once; counted)"
                );
            }
            return;
        };
        let exposure_res = input_resource(list, exposure);
        if exposure_res.is_none() {
            NO_EXPOSURE.fetch_add(1, Relaxed);
        }
        let (auto_exposure, sr_bind_exposure) =
            resolve_exposure_contract(false, ctx.flags & FFX_AUTO_EXPOSURE != 0, exposure_res.is_some());
        // Both masks are read by the evaluation: moved to the readable state
        // first when the title left them in its write state, and put back on
        // every exit from here on ([`masks_back`]).
        let masks_moved = masks_to_read(list, reactive, transparency, desc);
        // The title's reactive mask: the super-resolution evaluation takes
        // it as its current-colour bias, so history is rejected where the
        // mask says the picture is reactive (UI, transparency, particles)
        // instead of smeared from the last frame. None when the title
        // gives no mask.
        let reactive_res = input_resource(list, reactive);
        // The title's transparency mask (the slot after the reactive one):
        // where the picture is see-through (foliage, glass, particles)
        // history must be rejected too, or transparent texels smear across
        // frames. None when the title gives none.
        let transparency_res = input_resource(list, transparency);
        let planes = [read(desc, 0x19C), read(desc, 0x1A0)];
        let fov = read(desc, 0x1A4);
        // `MOTHERCORE_GBUFFER_DUMP`: this frame's inputs, before anything runs on them.
        let mut kept = crate::gbuffer::sequence::begin(
            list,
            &crate::gbuffer::sequence::Inputs {
                color: title_color,
                depth: title_depth,
                vectors: title_vectors,
                exposure,
                reactive,
                transparency,
            },
            crate::gbuffer::sequence::Numbers {
                context_flags: ctx.flags,
                render,
                upscale,
                jitter,
                vectors_scale: scale,
                pre_exposure,
                frame_ms,
                planes,
                fov,
                reset_asked: reset,
            },
        );

        if crate::dlssd::active() {
            let title_reactive_res = input_resource(list, reactive);
            let title_transparency_res = input_resource(list, transparency);
            if let Some(rr_reset) = try_eval_rr(
                ctx,
                list,
                state,
                gb_targets,
                color_res,
                depth_res,
                vectors_res,
                exposure_res,
                title_reactive_res,
                title_transparency_res,
                out_res,
                render,
                upscale,
                jitter,
                scale,
                pre_exposure,
                frame_ms,
                planes,
                fov,
                reset,
                dispatch,
                auto_exposure,
            ) {
                EVALUATED.fetch_add(1, Relaxed);
                RESETS.fetch_add(u64::from(rr_reset), Relaxed);
                code = FFX_OK;
                if let Some(kept) = kept.take() {
                    kept.finish(list, title_out, "DLSS-RR", rr_reset);
                }
                crate::sharpen::record(list, state, out_res.as_raw(), ctx.flags & FFX_HDR != 0);
                crate::dlssfg::dispatched(
                    list,
                    title_list,
                    &crate::dlssfg::Dispatched {
                        depth: title_depth,
                        vectors: title_vectors,
                        render,
                        upscale,
                        vectors_scale: scale,
                        jitter,
                        reset: rr_reset,
                        planes,
                        fov,
                        depth_inverted: ctx.flags & FFX_DEPTH_INVERTED != 0,
                        vectors_jittered: ctx.flags & FFX_MV_JITTERED != 0,
                        vectors_at_output: ctx.flags & FFX_DISPLAY_RESOLUTION_MV != 0,
                    },
                );
                crate::cardzones::own(list, crate::cardzones::AFTER_UPSCALER);
                masks_back(list, &masks_moved);
                return;
            }
            // Guard SR fallback with `GetDeviceRemovedReason()` + compute UAV barrier
            // so partial RR UAV writes are ordered before SR retry (ported from Beer
            // `369235953275e4ca2d8cfc7c4b67c37031d09c15`, `crates/beer-gpu/src/dlss.rs`, GPL-3.0-or-later).
            let device_healthy = crate::host::host()
                .is_some_and(|h| unsafe { h.device.GetDeviceRemovedReason() }.is_ok());
            if !device_healthy {
                masks_back(list, &masks_moved);
                return;
            }
            compute_uav_barrier(list);
        } else if ctx.rr_has_state.swap(false, Relaxed) {
            ctx.rr_streak.store(0, Relaxed);
            clear_rr_feature(ctx);
            *ctx.rr_refused.lock().unwrap_or_else(|e| e.into_inner()) = None;
            crate::mask_combine::clear();
            crate::rrhit::clear();
        }

        ctx.rr_streak.store(0, Relaxed);
        let switched_from_rr = ctx.last_was_rr.swap(false, Relaxed);
        let color = color_res.as_raw();
        let depth = depth_res.as_raw();
        let vectors = vectors_res.as_raw();
        let out = out_res.as_raw();
        let exposure = exposure_res.filter(|_| sr_bind_exposure).map(ID3D12Resource::as_raw);
        let raw = list.list.as_raw();
        let wanted_render = [ctx.max_render[0].max(render[0]), ctx.max_render[1].max(render[1])];
        let wanted_quality = sr_quality(render, upscale);
        let matches_sr = |f: &Feature| {
            f.output == upscale
                && render[0] <= f.render[0]
                && render[1] <= f.render[1]
                && (f.auto_exposure || !auto_exposure)
                && feature_quality_compatible(f.quality, wanted_quality)
        };
        // The feature for these sizes, made on this list if it is not yet.
        // NGX's creation records into the list (`make_feature`), failed or
        // not: the list's state is NGX's from then on.
        let mut made_here = false;
        let (feature, old) = {
            let mut slot = ctx.feature.lock().unwrap_or_else(|e| e.into_inner());
            let fits = slot.as_ref().is_some_and(|f| matches_sr(f));
            let asked = (wanted_render, upscale, auto_exposure, wanted_quality);
            let mut refused = ctx.refused.lock().unwrap_or_else(|e| e.into_inner());
            if fits {
                (slot.clone(), None)
            } else if *refused == Some(asked) {
                (None, slot.take())
            } else {
                // If an SR feature is draining for RR handoff on a `<= 16 GiB` card,
                // keep evaluating that draining feature rather than allocating a new SR
                // feature while its prior GPU submissions finish.
                let draining_sr = {
                    let draining = ctx.sr_draining.lock().unwrap_or_else(|e| e.into_inner());
                    if sr_still_draining(&draining, dispatch) {
                        draining
                            .as_ref()
                            .and_then(|(weak, _)| weak.upgrade())
                            .filter(|f| matches_sr(f))
                    } else {
                        None
                    }
                };
                if let Some(draining_feat) = draining_sr {
                    (Some(draining_feat), None)
                } else {
                    made_here = true;
                    crate::cardzones::own(list, CARD_UPSCALING);
                    let made = {
                        let _held = lock();
                        make_feature(ngx, ctx, raw, wanted_render, upscale, wanted_quality, auto_exposure)
                    };
                    *refused = made.is_none().then_some(asked);
                    let feature = made.map(Arc::new);
                    ctx.sr_has_feature.store(feature.is_some(), Relaxed);
                    let old = std::mem::replace(&mut *slot, feature.clone());
                    (feature, old)
                }
            }
        };
        // The context's share of a feature replaced goes outside the lock.
        drop(old);
        let Some(feature) = feature else {
            masks_back(list, &masks_moved);
            if made_here {
                // A failed creation may have set heaps, a root signature or
                // a pipeline of NGX's: the title's next draw sets its own.
                state.after_foreign(list);
                crate::cardzones::own(list, crate::cardzones::AFTER_UPSCALER);
            }
            return;
        };
        crate::cardzones::own(list, "layer: upscaler (DLSS)");
        let map = Map { params: feature.params as *mut Params, layout: ngx.layout };
        crate::cardzones::own(list, CARD_UPSCALING);
        let steadied = crate::mask_combine::steady::record(list, color_res, exposure_res, render, wanted_render);
        let color = steadied.as_ref().map_or(color, ID3D12Resource::as_raw);
        let (result, reset) = {
            let _held = lock();
            if feature.history.skipped(dispatch) && !reset && !switched_from_rr {
                // Said for the first few: a release build counts resets nowhere else.
                static SAID: AtomicU64 = AtomicU64::new(0);
                if SAID.fetch_add(1, Relaxed) < 3 {
                    tracing::info!(
                        dispatch,
                        "DLSS: history restarted, the upscaler did not get the dispatch before this one (said 3 times at most)"
                    );
                }
            }
            let reset = feature.history.needs_reset(dispatch, reset || switched_from_rr);
            map.set_resource(c"Color", color);
            map.set_resource(c"Output", out);
            map.set_resource(c"Depth", depth);
            map.set_resource(c"MotionVectors", vectors);
            map.set_resource(c"ExposureTexture", exposure.unwrap_or(std::ptr::null_mut()));
            // Set every evaluation, the feature's map being reused: null
            // when the title gave no mask, so none of an earlier mask stays.
            map.set_resource(
                c"DLSS.Input.Bias.Current.Color.Mask",
                reactive_res.map_or(std::ptr::null_mut(), |r| r.as_raw()),
            );
            // The transparency mask, set every evaluation like the reactive
            // one: null when the title gave none, so none of an earlier
            // frame's mask stays. The key is the SDK's
            // (`NVSDK_NGX_Parameter_TransparencyMask`), which does not say
            // how much the model makes of it.
            map.set_resource(
                c"TransparencyMask",
                transparency_res.map_or(std::ptr::null_mut(), |r| r.as_raw()),
            );
            map.set_f32(c"Jitter.Offset.X", jitter[0]);
            map.set_f32(c"Jitter.Offset.Y", jitter[1]);
            map.set_f32(c"MV.Scale.X", if scale[0] == 0.0 { 1.0 } else { scale[0] });
            map.set_f32(c"MV.Scale.Y", if scale[1] == 0.0 { 1.0 } else { scale[1] });
            map.set_i32(c"Reset", i32::from(reset));
            map.set_f32(c"Sharpness", 0.0);
            map.set_u32(c"DLSS.Render.Subrect.Dimensions.Width", render[0]);
            map.set_u32(c"DLSS.Render.Subrect.Dimensions.Height", render[1]);
            crate::overlay::perf::note_upscale(render, upscale);
            let sr_pre_exposure = if pre_exposure.is_finite() && pre_exposure > 0.0 {
                pre_exposure
            } else {
                1.0
            };
            map.set_f32(c"DLSS.Pre.Exposure", sr_pre_exposure);
            map.set_f32(c"DLSS.Exposure.Scale", 1.0);
            map.set_f32(c"FrameTimeDeltaInMsec", frame_ms);
            // SAFETY: an open host list, a live feature and its map.
            let result = unsafe { (ngx.evaluate)(raw, feature.handle as *const c_void, map.params, std::ptr::null()) };
            feature.history.evaluated(dispatch, result);
            (result, reset)
        };
        // The masks go back to the state the title left them in.
        masks_back(list, &masks_moved);
        // NGX left the list in a state of its own.
        state.after_foreign(list);
        // The list's run needs the feature: released only after it.
        list.hold(Box::new(feature));
        if succeeded(result) {
            EVALUATED.fetch_add(1, Relaxed);
            RESETS.fetch_add(u64::from(reset), Relaxed);
            code = FFX_OK;
            if let Some(kept) = kept.take() {
                kept.finish(list, title_out, "DLSS", reset);
            }
            crate::sharpen::record(list, state, out, ctx.flags & FFX_HDR != 0);
            // The frame's depth, motion vectors and camera, for the frame
            // generated at its present.
            crate::dlssfg::dispatched(
                list,
                title_list,
                &crate::dlssfg::Dispatched {
                    depth: title_depth,
                    vectors: title_vectors,
                    render,
                    upscale,
                    vectors_scale: scale,
                    jitter,
                    reset,
                    planes,
                    fov,
                    depth_inverted: ctx.flags & FFX_DEPTH_INVERTED != 0,
                    vectors_jittered: ctx.flags & FFX_MV_JITTERED != 0,
                    vectors_at_output: ctx.flags & FFX_DISPLAY_RESOLUTION_MV != 0,
                },
            );
        } else {
            once_failed("evaluating", result);
        }
        crate::cardzones::own(list, crate::cardzones::AFTER_UPSCALER);
    });
    if !ran {
        SKIPPED.fetch_add(1, Relaxed);
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Relaxed) {
            tracing::warn!(
                list = format_args!("{:#x}", title_list as usize),
                "DLSS: a dispatch recorded nothing; the list the title named has no host list, and the output keeps \
                 what it had (said once; counted)"
            );
        }
    }
    code
}

#[cfg(test)]
mod tests {
    use super::{History, parse_negate_jitter, parse_preset};

    const NGX_SUCCESS: u32 = 1;
    const NGX_FAIL: u32 = 0xBAD0_0000;

    #[test]
    fn negate_jitter_flag_trims_environment_whitespace() {
        assert!(parse_negate_jitter(Some("negate")));
        assert!(parse_negate_jitter(Some(" negate \r\n")));
        assert!(!parse_negate_jitter(None));
        assert!(!parse_negate_jitter(Some("")));
        assert!(!parse_negate_jitter(Some("on")));
        assert!(!parse_negate_jitter(Some("negated")));
    }

    #[test]
    fn negate_jitter_word_ignores_case() {
        assert!(parse_negate_jitter(Some("NEGATE")));
        assert!(parse_negate_jitter(Some(" Negate\r")));
    }

    #[test]
    fn a_missed_dispatch_resets_history_once() {
        let history = History::default();
        assert!(history.needs_reset(1, false));
        history.evaluated(1, NGX_SUCCESS);
        assert!(!history.needs_reset(2, false));
        // Dispatch 2 has no host list or input, so NGX never sees it.
        assert!(history.needs_reset(3, false));
        history.evaluated(3, NGX_SUCCESS);
        assert!(!history.needs_reset(4, false));
    }

    #[test]
    fn a_failed_camera_cut_is_retried_on_the_next_evaluation() {
        let history = History::default();
        history.evaluated(1, NGX_SUCCESS);
        assert!(history.needs_reset(2, true));
        history.evaluated(2, NGX_FAIL);
        assert!(history.needs_reset(3, false));
        history.evaluated(3, NGX_FAIL);
        assert!(history.needs_reset(4, false));
        history.evaluated(4, NGX_SUCCESS);
        assert!(!history.needs_reset(5, false));
        assert!(History::default().needs_reset(5, false));
    }

    #[test]
    fn only_a_history_a_dispatch_does_not_follow_counts_as_skipped() {
        let history = History::default();
        // A new feature and one whose evaluation failed have no history to skip from.
        assert!(!history.skipped(1));
        history.evaluated(1, NGX_SUCCESS);
        assert!(!history.skipped(2));
        assert!(history.skipped(3));
        history.evaluated(3, NGX_FAIL);
        assert!(!history.skipped(4));
    }

    #[test]
    fn the_dlss_preset_is_a_letter_or_a_number_ngx_knows_else_refused() {
        // Unset or blank: M, nothing to say.
        for value in [None, Some(""), Some("  "), Some("\t")] {
            assert_eq!(parse_preset(value), Ok(13), "{value:?}");
        }
        assert_eq!(parse_preset(Some("L")), Ok(12));
        assert_eq!(parse_preset(Some(" k ")), Ok(11));
        assert_eq!(parse_preset(Some("13")), Ok(13));
        assert_eq!(parse_preset(Some("0")), Ok(0));
        assert_eq!(parse_preset(Some("15")), Ok(15));
        // Refused, with the trimmed value for the warning: the caller asks M.
        assert_eq!(parse_preset(Some("Z")), Err("Z"));
        assert_eq!(parse_preset(Some(" z ")), Err("z"));
        assert_eq!(parse_preset(Some("KL")), Err("KL"));
        assert_eq!(parse_preset(Some("16")), Err("16"));
        assert_eq!(parse_preset(Some("99")), Err("99"));
        assert_eq!(parse_preset(Some("-1")), Err("-1"));
        assert_eq!(parse_preset(Some("1.5")), Err("1.5"));
    }
}

/// The report's line (diagnostics builds): what was counted since the last.
#[cfg(feature = "diagnostics")]
pub(crate) fn report(frames: f64) {
    if NGX.get().is_none() && !crate::fsr::ready(crate::ffx::Library::Amd) && !crate::fsr::ready(crate::ffx::Library::Ditto) {
        return;
    }
    let per = |v: &AtomicU64| v.swap(0, Relaxed) as f64 / frames;
    let jitter = JITTER.lock().unwrap_or_else(|e| e.into_inner()).take();
    let jitter = jitter.map_or("none".to_owned(), |j| format!("x {:.3}..{:.3}, y {:.3}..{:.3}", j[0], j[1], j[2], j[3]));
    let s: Vec<u32> = SIZES.iter().map(|v| v.load(Relaxed)).collect();
    let pre = PRE_EXPOSURE.lock().unwrap_or_else(|e| e.into_inner()).take();
    let pre = pre.map_or("none".to_owned(), |(p, bad)| format!("{}..{}, {bad} not finite", p[0], p[1]));
    let fsr = crate::fsr::report(frames);
    tracing::debug!(
        "  upscaler (MOTHERCORE_UPSCALER) per frame: DLSS {:.2} evaluated, {:.2} failed, {:.2} resets, {:.2} dispatches \
         with nothing recorded (no host list or resource), {:.2} without an exposure texture; {fsr}; queries {:.2} \
         phase counts, {:.2} jitters, {:.2} memory, {:.2} other; jitter passed {jitter}; pre-exposure passed {pre}; \
         last render {}x{}, output {}x{}; since the start {} DLSS features made, {} released, {} mode picks answered \
         with FidelityFX",
        per(&EVALUATED),
        per(&FAILED),
        per(&RESETS),
        per(&SKIPPED),
        per(&NO_EXPOSURE),
        per(&QUERIES[0]),
        per(&QUERIES[1]),
        per(&QUERIES[2]),
        per(&QUERIES[3]),
        s[0],
        s[1],
        s[2],
        s[3],
        CREATED.load(Relaxed),
        RELEASED.load(Relaxed),
        FORCED.load(Relaxed),
    );
}
