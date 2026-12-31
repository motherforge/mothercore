//! Asks the processor for the lines a draw is about to read.
//!
//! What a draw or dispatch reads of its pipeline and of the views in its
//! tables lies behind chains of pointers, in memory another thread or an
//! earlier frame used last: a sampled Series S run (2026-12-29) had nearly
//! every one of the hottest instructions of the lighting phase's draw set-up
//! right behind such a load, and none of them in write-combined memory. The
//! title names the pipeline, then the tables, then asks for the draw, so the
//! chain is known a few calls before it is walked: each of those calls asks
//! for the next link ([`Ahead`]), and a table's build asks for the entry of a
//! view a few before it takes it (`crate::descriptor::stage::warm`).
//!
//! A prefetch reads nothing the program sees and cannot fault: whatever is
//! asked for, what is recorded is the same. `MOTHERCORE_WARM_AHEAD=0` asks
//! for nothing.

use std::sync::OnceLock;

/// Bytes of a cache line.
const LINE: usize = 64;

/// Whether lines are asked for ahead (`MOTHERCORE_WARM_AHEAD`, on unless
/// `0` / `off`).
#[inline]
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::perf_flags::env_bool(&ON, "MOTHERCORE_WARM_AHEAD", "a draw's pipeline and views are asked for ahead of use")
}

/// Asks for the line at `at`.
#[inline(always)]
pub(crate) fn line<T>(at: *const T) {
    #[cfg(target_arch = "x86_64")]
    // SAFETY: a hint: it faults at no address and changes nothing.
    unsafe {
        core::arch::x86_64::_mm_prefetch::<{ core::arch::x86_64::_MM_HINT_T0 }>(at.cast::<i8>());
    }
    #[cfg(not(target_arch = "x86_64"))]
    let _ = at;
}

/// Asks for the lines of the first `most` bytes of `of`.
#[inline]
pub(crate) fn slice<T>(of: &[T], most: usize) {
    let bytes = std::mem::size_of_val(of).min(most);
    let mut at = 0;
    while at < bytes {
        line(of.as_ptr().cast::<u8>().wrapping_add(at));
        at += LINE;
    }
}

/// Asks for the lines of `of` itself, not of what it points at.
#[inline]
pub(crate) fn whole<T>(of: &T) {
    slice(std::slice::from_ref(of), usize::MAX);
}

/// The pipeline a list has set and how far its chain has been asked for: a
/// link at each call, so that the next one finds the last at hand.
#[derive(Default)]
pub(crate) struct Ahead {
    pipeline: Option<&'static crate::pipeline::Pending>,
    next: u8,
}

impl Ahead {
    /// The title set `pipeline` (None: one whose chain is not followed).
    #[inline]
    pub(crate) fn set(&mut self, pipeline: Option<&'static crate::pipeline::Pending>) {
        *self = Ahead { pipeline, next: 1 };
        if let Some(p) = pipeline {
            whole(p);
        }
    }

    /// Asks for the next link, if one is left.
    #[inline]
    pub(crate) fn step(&mut self) {
        if let Some(p) = self.pipeline {
            self.next = p.warm(self.next);
            if self.next == 0 {
                self.pipeline = None;
            }
        }
    }

    /// Asks for what is left, at the draw itself: the links still wait for
    /// one another, but what lies side by side comes together.
    #[inline]
    pub(crate) fn finish(&mut self) {
        while self.pipeline.is_some() {
            self.step();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asking_for_any_address_is_harmless() {
        line(std::ptr::null::<u8>());
        line(usize::MAX as *const u8);
        slice::<u64>(&[], 4096);
        slice(&[1u8; 200], 100);
        whole(&[0u64; 40]);
    }

    #[test]
    fn a_list_with_no_pipeline_has_nothing_to_ask_for() {
        let mut ahead = Ahead::default();
        ahead.step();
        ahead.finish();
        ahead.set(None);
        ahead.finish();
        assert!(ahead.pipeline.is_none());
    }
}
