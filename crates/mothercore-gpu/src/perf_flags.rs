//! Environment-variable feature flags for GPU CPU-overhead optimizations.
//! Every optimization defaults to ON; set `<FLAG>=0` or `<FLAG>=off` to
//! disable it for A/B testing without rebuilding.

use std::sync::OnceLock;

#[inline]
pub(crate) fn env_bool(cell: &OnceLock<bool>, var: &str, label: &str) -> bool {
    *cell.get_or_init(|| {
        let on = flag_on(std::env::var_os(var).as_deref());
        tracing::info!(on, "perf: {label} ({var})");
        on
    })
}

/// Whether a flag's value leaves its optimization on: unset, or anything but
/// `0` / `off`. The value is trimmed first: `set MOTHERCORE_OPT_COPY_BATCH=0 ` in a
/// `.cmd` keeps the space, and the switch must still turn the path off.
fn flag_on(value: Option<&std::ffi::OsStr>) -> bool {
    value
        .and_then(|v| v.to_str())
        .map(str::trim)
        .is_none_or(|v| v != "0" && !v.eq_ignore_ascii_case("off"))
}

/// A switch that is off unless asked for: on only for `1` / `on`.
fn env_asked(cell: &OnceLock<bool>, var: &str, label: &str) -> bool {
    *cell.get_or_init(|| {
        let on = std::env::var(var).is_ok_and(|v| {
            let v = v.trim();
            v == "1" || v.eq_ignore_ascii_case("on")
        });
        tracing::info!(on, "perf: {label} ({var})");
        on
    })
}

/// The pages of a freed allocation of the title's write-combined heap stay
/// committed (`MOTHERCORE_WC_KEEP=1`, off by default; `crate::wcdemand`
/// `freeing`). Given back at each free, the next allocation handed the
/// range commits them again and its first write of every page faults for a
/// zeroed one, on the title thread that fills the buffer. Kept, the heap
/// holds the most the title has had allocated at once, as it does on the
/// console, where it is committed whole. An experiment until measured.
#[inline]
pub(crate) fn wc_keep() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_asked(&ON, "MOTHERCORE_WC_KEEP", "freed write-combined heap pages stay committed")
}

/// The transient buffers of streamed mip reads are kept and used again
/// (`MOTHERCORE_MIP_READ_POOL=1`, off by default; `crate::mips` `Memory`).
/// Each read took new zeroed memory and freed it once detiled, so every
/// read's bytes landed in pages the system had to hand out first. Kept
/// buffers are zeroed where they are given back, so a read still starts
/// from zeros. An experiment until measured.
#[inline]
pub(crate) fn mip_read_pool() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_asked(&ON, "MOTHERCORE_MIP_READ_POOL", "streamed mip read buffers are kept and used again")
}

/// The indirect-argument clamp (`crate::indirect`) is compiled on a thread
/// of its own once the host device exists (`MOTHERCORE_CLAMP_AHEAD`), so no
/// recording thread compiles it at its first indirect call.
#[inline]
pub(crate) fn clamp_ahead() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "MOTHERCORE_CLAMP_AHEAD", "indirect clamp program compiled before its first use")
}

/// A large pass over the view heap's buffer slots looks at them on several
/// threads (`MOTHERCORE_HEAP_PASS_PARALLEL`; `crate::draw`'s `heap_looks`).
#[inline]
pub(crate) fn heap_pass_parallel() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "MOTHERCORE_HEAP_PASS_PARALLEL", "large heap buffer view passes look at their slots on several threads")
}

/// A list that comes to the frame's pass over the view heap's buffer slots
/// while another thread is at it goes on recording, and waits for the pass
/// where it is submitted (`MOTHERCORE_HEAP_PASS_WAIT_LATE`, on unless `0` /
/// `off`; `crate::draw`'s `heap_buffers`). The pass makes the heap's host
/// views, which the card reads when a list runs. Sampled (2026-12-27, Ryzen
/// 7 5800X3D, RTX 5080, a walk in the city at 2560x1440): 0.12 of the
/// recording threads stood waiting behind the pass at any instant. `0`:
/// they wait where they record, as before.
#[inline]
pub(crate) fn heap_pass_wait_late() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(
        &ON,
        "MOTHERCORE_HEAP_PASS_WAIT_LATE",
        "lists wait for the frame's heap buffer view pass where they are submitted, not where they record",
    )
}

/// A title thread's fence wait with no event, for a value one of its queue
/// signals already covers, waits for that signal and does not settle every
/// submission in the air (`MOTHERCORE_FENCE_COVERED_WAIT`; `crate::fence`).
#[inline]
pub(crate) fn fence_covered_wait() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "MOTHERCORE_FENCE_COVERED_WAIT", "null-event fence waits a queue signal covers do not settle the card")
}

/// The title's threads that record command lists run at least at the
/// priority of its highest job threads (`MOTHERCORE_RECORD_PRIORITY`, on by
/// default, `0` turns it off; `crate::list` `raise_recording_thread`). On the console the
/// title keeps them on cores of their own; here they share the host's
/// cores with the job threads, which the title runs a step higher and
/// which then take the processor from them while a frame's recording
/// waits. Never lowers a priority.
#[inline]
pub(crate) fn record_priority() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "MOTHERCORE_RECORD_PRIORITY", "the title's recording threads run as high as its job threads")
}

#[inline]
pub(crate) fn fast_heap_tables() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "MOTHERCORE_FAST_HEAP_TABLES", "fast heap table cache")
}

#[inline]
pub(crate) fn opt_copy_batch() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "MOTHERCORE_OPT_COPY_BATCH", "copy-upload batching & coalescing")
}

#[inline]
pub(crate) fn opt_view_mirror() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "MOTHERCORE_OPT_VIEW_MIRROR", "descriptor view mirror fast path")
}

#[inline]
pub(crate) fn opt_list_reuse() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "MOTHERCORE_OPT_LIST_REUSE", "command-list reset/recycle fast path")
}

#[inline]
pub(crate) fn opt_release_held() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(
        &ON,
        "MOTHERCORE_OPT_RELEASE_HELD",
        "non-blocking release_held + bounded COM reaper",
    )
}

/// The title's graphics heap fed straight into card memory the CPU maps
/// (`MOTHERCORE_FED_MAPPED`, on unless `0` / `off`): where the host has
/// CPU-visible card heaps (`GPUUploadHeapSupported`, a large BAR), the fed
/// heap's card buffer lies in one, and an announcement's bytes go from
/// title memory into it at once (`crate::heapfeed`), with no copy on the
/// copy queue and no host queue waiting for one. Elsewhere the copies stay.
/// Measured on an RX 7800 XT, the first two minutes in the world, three
/// runs without and two with, same scene: median the same (29.7-29.95 ms
/// against 29.55-29.77), P95 37.3-39.2 against 36.6 ms, P99 45.7-53.6
/// against 43.3-44.4 ms, frames over 50 ms 15-23 against 14; preparing
/// 2.4 against 1.4 ms a frame; working set 0.4 GB less, card memory
/// 70 MB more; captures the same.
#[inline]
pub(crate) fn fed_mapped() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = flag_on(std::env::var_os("MOTHERCORE_FED_MAPPED").as_deref());
        tracing::info!(on, "perf: the fed graphics heap in card memory the CPU maps (MOTHERCORE_FED_MAPPED)");
        on
    })
}

/// A landing of flights the card has run ends at the first fence signal in
/// the line (`MOTHERCORE_LAND_EACH`, on unless `0` / `off`; `crate::host`
/// `signal_cut`): the title thread that waits for that signal goes on when
/// the work before it is done, not after the flights queued behind it have
/// landed too. Nothing is signalled earlier than its own work, and the order
/// of landings is unchanged. `0`: one landing takes all that can land.
#[inline]
pub(crate) fn land_each() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "MOTHERCORE_LAND_EACH", "a landing ends at the first fence signal, with the flights behind it landed next")
}

/// A pipeline or root signature the driver refuses with
/// `DXGI_ERROR_INVALID_CALL` is asked for again (`MOTHERCORE_PIPELINE_RETRY`,
/// on unless `0` / `off`; `crate::pipeline::blobs` `asked_again`). RTX 50
/// drivers can give that answer to every such creation for 2 to 3 seconds
/// after the first present of a new swap chain, with the device not lost
/// and the same call good afterwards; kept, the pipeline is missing until
/// the game is closed. `0`: the first answer is kept, as before.
#[inline]
pub(crate) fn pipeline_retry() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(
        &ON,
        "MOTHERCORE_PIPELINE_RETRY",
        "a pipeline the driver refuses for a moment (DXGI_ERROR_INVALID_CALL) is asked for again",
    )
}

/// An announcement of the fed graphics heap that goes straight into card
/// memory the CPU maps copies under a lock per 16 KiB of the heap, with the
/// feed's one lock not taken (`MOTHERCORE_FED_STRIPED`, on unless `0` /
/// `off`; `crate::heapfeed` `written_mapped`). The title announces some
/// 7,400 ranges a frame from all its recording threads, and each took the
/// one lock for its copy. Sampled (2026-12-27, Ryzen 7 5800X3D, RTX 5080, a
/// walk in the city at 2560x1440): of the recording threads, 0.28 stood
/// waiting for that lock at any instant, more than for any other lock of
/// the layer's. What goes up, and the order of two copies of the same
/// bytes, stay as they were. `0` restores the one lock.
#[inline]
pub(crate) fn fed_striped() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(
        &ON,
        "MOTHERCORE_FED_STRIPED",
        "announcements of the mapped fed graphics heap copy under a lock per 16 KiB, not the feed's one lock",
    )
}

/// Pipelines nothing asked for yet are made on the last four processors in play
/// (`MOTHERCORE_PIPELINE_LAST_CORES=1`, off by default; `crate::pipeline::make`
/// `last_cores`). An experiment until measured.
#[inline]
pub(crate) fn pipeline_last_cores() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_asked(&ON, "MOTHERCORE_PIPELINE_LAST_CORES", "background pipeline work keeps to the last four processors in play")
}

/// The title's write-back of a range's cache lines is left out
/// (`MOTHERCORE_CACHE_WRITEBACK_SKIP`, on unless `0` / `off`; the runtime's
/// `heap_events` detour, which still hears of every range). The console's
/// card does not see the processor's caches; a PC's card reads system memory
/// through them, and memory it cannot see that way is mapped write-combined,
/// which no cache holds. So the lines go back to memory for no reader here.
pub fn cache_writeback_skip() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "MOTHERCORE_CACHE_WRITEBACK_SKIP", "the title's cache write-backs are left out")
}

/// Whether to install the title's native fence wait detour on supported builds.
pub fn opt_fence_wait() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "MOTHERCORE_OPT_FENCE_WAIT", "title fence wait")
}

/// Buffer objects' and taken buffers' copies in card memory the CPU maps,
/// written at the title's events (`MOTHERCORE_BUFOBJ_MAPPED`, on unless `0` /
/// `off`; `crate::shadow` `upload_mapped_for`): no upload memory, no copy
/// on the copy queue, no host queue waiting for one. Where the host has no
/// such memory the copies stay. Measured on an RX 7800 XT, the first two
/// minutes in the world (10/12): the card idle behind the copy queue 0.33
/// -> 0.003 ms a frame, preparing 1.65 -> 1.22 ms a frame; at 1280x720 fps
/// 37.70-38.22 against 38.66-39.83, P99 41.6-42.3 against 37.9-39.9; at
/// 2560x1440 median 34.1-34.9 against 33.5-33.6 ms; debug layer clean,
/// captures the same; ~700 MB of card memory.
#[inline]
pub(crate) fn bufobj_mapped() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = flag_on(std::env::var_os("MOTHERCORE_BUFOBJ_MAPPED").as_deref());
        tracing::info!(
            on,
            "perf: buffer objects' and taken buffers' copies in card memory the CPU maps (MOTHERCORE_BUFOBJ_MAPPED)"
        );
        on
    })
}

/// Off by default (`MOTHERCORE_OPT_SKIP_UNTOUCHED_LISTS=1` turns it on): on the
/// standard script on an RX 7800 XT, the first two minutes in the world ran at
/// 39.1 to 40.6 ms a frame with it and 35.5 to 36.4 ms without, in the same
/// scene (6,200 to 6,900 draws a frame); 1.3.2 ran at 36.0 to 38.4 ms there.
#[inline]
pub(crate) fn opt_skip_untouched_lists() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = skip_untouched_asked(std::env::var_os("MOTHERCORE_OPT_SKIP_UNTOUCHED_LISTS").as_deref());
        tracing::info!(on, "perf: skip submitting untouched title command lists (MOTHERCORE_OPT_SKIP_UNTOUCHED_LISTS)");
        on
    })
}

/// `MOTHERCORE_OPT_SKIP_UNTOUCHED_LISTS`: on only with `1` or `on`.
fn skip_untouched_asked(value: Option<&std::ffi::OsStr>) -> bool {
    value.and_then(|v| v.to_str()).map(str::trim).is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("on"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn skipping_untouched_lists_is_off_unless_asked() {
        use super::skip_untouched_asked;
        use std::ffi::OsStr;
        assert!(!skip_untouched_asked(None));
        for v in ["", "0", "off", "yes", "2"] {
            assert!(!skip_untouched_asked(Some(OsStr::new(v))), "{v:?}");
        }
        for v in ["1", " on ", "ON"] {
            assert!(skip_untouched_asked(Some(OsStr::new(v))), "{v:?}");
        }
    }

    use super::flag_on;
    use std::ffi::OsStr;

    #[test]
    fn unset_or_other_values_leave_the_optimization_on() {
        assert!(flag_on(None));
        assert!(flag_on(Some(OsStr::new("1"))));
        assert!(flag_on(Some(OsStr::new("on"))));
        assert!(flag_on(Some(OsStr::new(""))));
    }

    #[test]
    fn zero_or_off_turn_it_off_even_with_spaces() {
        for v in ["0", "off", "OFF", "Off", "0 ", " 0", "off ", "\t0\r\n"] {
            assert!(
                !flag_on(Some(OsStr::new(v))),
                "{v:?} should turn the flag off"
            );
        }
    }
}
