//! Experimental switches that break the verification gates
//! (`docs/pre-benchmark-verification.md`). Every one is off unless its
//! variable is set, is read once, and says so in the log at warning level
//! when it is on, so a run's log shows at a glance that its numbers are
//! not parity numbers. They exist to measure what each shortcut is worth
//! on a given machine, one at a time; a build with none of them set runs
//! exactly as one without this module.
//!
//! The names start with `MOTHERCORE_X_`: the plain names the gates retired
//! (`MOTHERCORE_PIPELINE_WAIT_MS`, `MOTHERCORE_QUAD_VARIANT_WAIT=0`) stay
//! ignored, so an old launcher profile or script cannot turn a shortcut on
//! by accident.
//!
//! - **G1, draws left out while pipelines compile.**
//!   `MOTHERCORE_X_PIPELINE_WAIT_MS=<ms>`: all the waiting a frame's draws
//!   may do, over all threads, for pipelines that are being made; a draw
//!   past it is left out of that frame ([`pipeline_wait`]). Only draws
//!   whose loss does not last (`Pending::lasting` waits as before), and
//!   only for `MOTHERCORE_X_PIPELINE_DROP_FRAMES` frames after a
//!   pipeline's first use (180 by default), after which the draw waits in
//!   full again: nothing stays missing for good.
//!   `MOTHERCORE_X_QUAD_FALLBACK=1`: a quad mask variant is not waited
//!   for; its draw runs with the base pipeline, whole, until the variant
//!   is made ([`quad_fallback`]).
//! - **G2, ray tracing builds.** `MOTHERCORE_X_RT_TLAS_FAST_BUILD=1`: top
//!   levels are built with `PREFER_FAST_BUILD` in place of the flag the
//!   title asked for ([`tlas_fast_build`]): the same instances, a tree
//!   that is quicker to build and slower to trace.
//!   `MOTHERCORE_X_RT_BLAS_TRIANGLES=<n>`: a frame builds at most that
//!   many triangles of rehydrated bottom levels; the rest are built on
//!   later frames and are missing from the top level until then
//!   ([`blas_triangles_a_frame`]).
//! - **G3, present.** `MOTHERCORE_X_PRESENT_FORCE=1`: a present releases
//!   the submissions held for a memory value that has not come, instead
//!   of settling the card's work until it has ([`present_forces`]).
//!
//! - **Not a gate, not parity.** `MOTHERCORE_X_SMALL_OBJECT_TEXTURES=1`:
//!   small textures of the title's own objects are pieces of heaps that
//!   stay, with whatever bytes were there, in place of committed textures
//!   that start zeroed ([`small_object_textures`]).
//!
//! What already has a switch of its own is not repeated here: passes left
//! out by hash (`MOTHERCORE_LEAVE_OUT` with `MOTHERCORE_ALLOW_NON_PARITY=1`,
//! G1).
//!
//! **Nothing here is in the translator.** The shader cache keys a
//! translation on the release's checked manifest only while the
//! translator's sources are the ones the manifest was made with
//! (`mothercore_shader::emit::key`); one edited line there, switch off or
//! on, and every program is translated again under keys of its own. So
//! the two experiments that change translations (a loop limit in release
//! builds, G4, `MOTHERCORE_X_SHADER_LOOP_LIMIT`; fast-math flags on float
//! operations, `MOTHERCORE_X_SHADER_FAST_MATH`) are a patch kept outside
//! the tree, for a build of its own. [`announce`] says the loop limit
//! where such a build runs with it.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Duration;

fn text(var: &str) -> Option<String> {
    std::env::var(var).ok().map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
}

fn on(cell: &OnceLock<bool>, var: &str, what: &str) -> bool {
    *cell.get_or_init(|| {
        let on = text(var).is_some_and(|v| v == "1");
        if on {
            tracing::warn!("GATE-BREAKING experiment on ({var}=1): {what}");
        }
        on
    })
}

fn number(cell: &OnceLock<Option<u64>>, var: &str, what: &str) -> Option<u64> {
    *cell.get_or_init(|| {
        let value = text(var).and_then(|v| v.parse::<u64>().ok()).filter(|&v| v != 0);
        if let Some(v) = value {
            tracing::warn!("GATE-BREAKING experiment on ({var}={v}): {what}");
        }
        value
    })
}

/// `MOTHERCORE_X_PIPELINE_WAIT_MS`: what a frame's draws may wait in all
/// for pipelines being made, or `None` (every draw waits until its
/// pipeline is made).
pub(crate) fn pipeline_wait() -> Option<Duration> {
    static MS: OnceLock<Option<u64>> = OnceLock::new();
    number(
        &MS,
        "MOTHERCORE_X_PIPELINE_WAIT_MS",
        "a draw is left out of its frame once the frame's waits for pipelines being made pass this many milliseconds",
    )
    .map(Duration::from_millis)
}

/// `MOTHERCORE_X_PIPELINE_DROP_FRAMES`: for how many frames after a
/// pipeline's first use [`pipeline_wait`] may leave its draws out.
pub(crate) fn pipeline_drop_frames() -> u64 {
    static FRAMES: OnceLock<u64> = OnceLock::new();
    *FRAMES.get_or_init(|| {
        text("MOTHERCORE_X_PIPELINE_DROP_FRAMES").and_then(|v| v.parse().ok()).filter(|&v| v != 0).unwrap_or(180)
    })
}

/// `MOTHERCORE_X_QUAD_FALLBACK=1`: quad mask variants are not waited for.
pub(crate) fn quad_fallback() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    on(
        &ON,
        "MOTHERCORE_X_QUAD_FALLBACK",
        "a quad-masked draw runs with its base pipeline, unmasked, until its variant is made",
    )
}

/// `MOTHERCORE_X_RT_TLAS_FAST_BUILD=1`: top-level structures are built for
/// build speed.
pub(crate) fn tlas_fast_build() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    on(&ON, "MOTHERCORE_X_RT_TLAS_FAST_BUILD", "top-level ray tracing structures are built with PREFER_FAST_BUILD")
}

/// `MOTHERCORE_X_PRESENT_FORCE=1`: a present runs held submissions whose
/// waits are unmet.
pub(crate) fn present_forces() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    on(
        &ON,
        "MOTHERCORE_X_PRESENT_FORCE",
        "a present releases submissions held for a memory value that has not come, without settling the card",
    )
}

/// `MOTHERCORE_X_RT_BLAS_TRIANGLES=<n>`: the triangles of rehydrated bottom
/// levels a frame builds at most (G2), or `None` (every one is built in the
/// frame the title rehydrates it). The builds past it are made on later
/// frames, and what names them is missing from the top level until then
/// (`crate::rt`'s `paced`).
pub(crate) fn blas_triangles_a_frame() -> Option<u64> {
    static MOST: OnceLock<Option<u64>> = OnceLock::new();
    number(
        &MOST,
        "MOTHERCORE_X_RT_BLAS_TRIANGLES",
        "a frame builds at most this many triangles of rehydrated bottom levels; the rest wait, missing from ray \
         tracing until built",
    )
}

/// `MOTHERCORE_X_SMALL_OBJECT_TEXTURES=1`: a small texture of a title's own
/// object that nothing but copies and uploads write is placed in the small
/// textures' heaps, not committed (`crate::texheap::small_in_layout`). None
/// of the five gates, and not parity either: such a texture starts with
/// the bytes of the one before it in its piece, where a committed one
/// starts zeroed.
pub(crate) fn small_object_textures() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    on(
        &ON,
        "MOTHERCORE_X_SMALL_OBJECT_TEXTURES",
        "small textures of the title's own objects are placed in heaps and start with stale bytes, not zeroed",
    )
}

/// Says every experiment that is on, once, when the title makes its device
/// (`crate::device::create`): each switch's own line, and the shader loop
/// limit's, which the translator reads (`mothercore_shader::emit::loop_limit`).
pub(crate) fn announce() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let _ = (pipeline_wait(), quad_fallback(), tlas_fast_build(), present_forces(), blas_triangles_a_frame());
        let _ = small_object_textures();
        if text("MOTHERCORE_X_SHADER_LOOP_LIMIT").is_some() {
            let limit = mothercore_shader::emit::loop_limit();
            if limit != 0 {
                tracing::warn!(
                    "GATE-BREAKING experiment on (MOTHERCORE_X_SHADER_LOOP_LIMIT={limit}): a translated loop stops \
                     at this many iterations a lane"
                );
            }
        }
    });
}

/// Draws left out by [`pipeline_wait`] and quad draws run whole by
/// [`quad_fallback`], since the start.
static LEFT_OUT: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Counts a draw left out for its pipeline (`quad`: run with the base
/// pipeline instead), and says the totals at the first and at each power
/// of two.
pub(crate) fn note_left_out(quad: bool) {
    let n = LEFT_OUT[usize::from(quad)].fetch_add(1, Relaxed) + 1;
    if n.is_power_of_two() {
        tracing::warn!(
            draws_left_out = LEFT_OUT[0].load(Relaxed),
            quads_run_whole = LEFT_OUT[1].load(Relaxed),
            "GATE-BREAKING experiment: draws that did not wait for their pipeline (said at each doubling)"
        );
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_experiment_is_off_unless_asked_for() {
        // The test process sets none of the variables.
        assert!(super::pipeline_wait().is_none());
        assert!(!super::quad_fallback());
        assert!(!super::tlas_fast_build());
        assert!(!super::present_forces());
        assert_eq!(super::pipeline_drop_frames(), 180);
    }
}
