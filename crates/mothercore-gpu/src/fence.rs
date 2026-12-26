//! Fences: a 64-bit value and the events waiting for it. Nothing runs on a
//! GPU yet, so only signals (the title's, later our queues') move one.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::ffi::c_void;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use crate::object::{self, FENCE, HRESULT, Iid, Object, S_OK, Table, This, guid};
use crate::resource::PAGEABLE_IIDS;

pub(crate) const FENCE_IIDS: [Iid; 4] = [
    guid(
        0x0a753dcf,
        0xc4d8,
        0x4b91,
        [0xad, 0xf6, 0xbe, 0x5a, 0x60, 0xd9, 0x5a, 0x76],
    ),
    PAGEABLE_IIDS[0],
    PAGEABLE_IIDS[1],
    PAGEABLE_IIDS[2],
];

// Unlocked `SetEvent` via per-thread 64-byte-aligned `ThreadSlot`,
// `with_signal_guard`, and `drain_active_signals` ported from CoinTosser
// (`3d31dabeb2aaff032fe1d8b49998526d51326f27`, `crates/larp-gpu/src/fence.rs`,
// GPL-3.0).

/// Per-thread 64-byte-aligned slot recording the `Fence` address currently in
/// an unlocked Win32 `SetEvent` section (`0` when idle). Each thread writes
/// only its own slot, avoiding cross-core cache-line contention on the fast
/// path while letting rare rewinds (`set(new < prev)`) drain in-flight signals
/// targeting the same fence.
#[repr(align(64))]
struct ThreadSlot {
    active_fence: AtomicUsize,
}

/// Global registry of live thread slots. Strict leaf lock (`waiters -> SIGNAL_SLOTS`).
static SIGNAL_SLOTS: Mutex<Vec<Arc<ThreadSlot>>> = Mutex::new(Vec::new());

struct ThreadSlotHandle(Arc<ThreadSlot>);

impl ThreadSlotHandle {
    fn new() -> Self {
        let slot = Arc::new(ThreadSlot {
            active_fence: AtomicUsize::new(0),
        });
        SIGNAL_SLOTS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(Arc::clone(&slot));
        Self(slot)
    }
}

impl Drop for ThreadSlotHandle {
    fn drop(&mut self) {
        self.0.active_fence.store(0, Ordering::Release);
        let mut slots = SIGNAL_SLOTS.lock().unwrap_or_else(|e| e.into_inner());
        slots.retain(|s| !Arc::ptr_eq(s, &self.0));
    }
}

thread_local! {
    static SIGNAL_SLOT: ThreadSlotHandle = ThreadSlotHandle::new();
}

/// Runs `f` while this thread's private `ThreadSlot` pins `fence`.
/// Returns `None` if thread-local storage is already tearing down, in which
/// case callers fall back to signaling under `Fence::waiters`.
#[inline]
fn with_signal_guard<R>(fence: &Fence, f: impl FnOnce() -> R) -> Option<R> {
    struct Reset<'a> {
        slot: &'a ThreadSlot,
        prev: usize,
    }
    impl Drop for Reset<'_> {
        #[inline]
        fn drop(&mut self) {
            self.slot.active_fence.store(self.prev, Ordering::Release);
        }
    }

    let fence_addr = std::ptr::from_ref(fence) as usize;
    SIGNAL_SLOT
        .try_with(|handle| {
            let slot: &ThreadSlot = &handle.0;
            let prev = slot.active_fence.swap(fence_addr, Ordering::SeqCst);
            let _reset = Reset { slot, prev };
            f()
        })
        .ok()
}

/// Panic-safe guard advancing `Fence::rewind_seq` from odd back to even before
/// `Fence::waiters` is unlocked.
struct RewindClearGuard<'a>(&'a AtomicU64);

impl Drop for RewindClearGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::Release);
    }
}

/// Waits for every thread currently executing an unlocked `SetEvent` section
/// for `fence` to finish before a rewind lowers `Fence::value`.
#[cold]
#[inline(never)]
fn drain_active_signals(fence: &Fence) {
    let fence_addr = std::ptr::from_ref(fence) as usize;
    let slots: Vec<Arc<ThreadSlot>> = {
        let guard = SIGNAL_SLOTS.lock().unwrap_or_else(|e| e.into_inner());
        guard.clone()
    };
    for slot in &slots {
        let mut spins = 0u32;
        while slot.active_fence.load(Ordering::SeqCst) == fence_addr {
            if spins < 64 {
                std::hint::spin_loop();
                spins += 1;
            } else {
                std::thread::yield_now();
            }
        }
    }
}

#[repr(C)]
struct Fence {
    object: Object,
    /// Titles also read it straight from memory, at the fence's GPU
    /// address.
    value: AtomicU64,
    flags: u32,
    /// Even during normal monotonic operation; odd while a rare D3D12 fence
    /// rewind (`set(new < prev)`) is draining in-flight signals under
    /// `waiters`. Monotonic `set()` calls never write to this field.
    rewind_seq: AtomicU64,
    /// Events to set once the value reaches theirs (handles as integers).
    /// Also serializes value publication with waiter selection so D3D12
    /// fence rewinds cannot wake a waiter registered after a rewind.
    /// Strict leaf lock with respect to Win32 `SetEvent` (which runs unlocked
    /// unless TLS is already tearing down).
    waiters: Mutex<Vec<(u64, usize)>>,
    /// Signalled whenever [`set`] publishes a new fence value so null-event
    /// blocking callers of `SetEventOnCompletion` wake without lost signals.
    changed: Condvar,
    /// The value the title's latest queue `Signal` asked this fence for
    /// ([`asked`]). A null-event wait for a value at or below it is met by
    /// that signal's [`set`], which the host makes once the submissions
    /// sent before the signal have finished (`crate::host::late_signal`).
    asked: AtomicU64,
    /// Null-event callers inside the wait on `changed`, so tests can tell
    /// when a waiter has blocked. Changed only while holding `waiters`.
    #[cfg(test)]
    blocked: AtomicUsize,
}

fn fence<'a>(this: This) -> &'a Fence {
    // SAFETY: called from fence methods only.
    unsafe { &*this.cast::<Fence>() }
}

pub(crate) extern "system" fn create(
    _: This,
    initial: u64,
    flags: u32,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    tracing::debug!(initial, flags, "fence: made");
    let fence = Box::new(Fence {
        object: Object::new(&FUNCTIONS),
        value: AtomicU64::new(initial),
        flags,
        rewind_seq: AtomicU64::new(0),
        waiters: Mutex::new(Vec::new()),
        changed: Condvar::new(),
        asked: AtomicU64::new(0),
        #[cfg(test)]
        blocked: AtomicUsize::new(0),
    });
    object::hand_out(FENCE, fence, iid, &FENCE_IIDS, out)
}

fn set_event(event: usize) {
    // SAFETY: the title passed an event handle.
    unsafe { windows_sys::Win32::System::Threading::SetEvent(event as *mut c_void) };
}

type WakeAddress = unsafe extern "system" fn(*const c_void);
type WaitAddress = unsafe extern "system" fn(*const c_void, *const c_void, usize, u32) -> i32;

struct AddressWait {
    wake: Option<WakeAddress>,
    wait: Option<WaitAddress>,
}

fn address_wait() -> &'static AddressWait {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};

    static API: OnceLock<AddressWait> = OnceLock::new();
    API.get_or_init(|| {
        let name = windows::core::w!("api-ms-win-core-synch-l1-2-0.dll");
        // SAFETY: NUL-terminated library and procedure names. A loaded
        // API set remains available for the life of the process.
        unsafe {
            let mut module = GetModuleHandleW(name.as_ptr());
            if module.is_null() {
                module = LoadLibraryW(name.as_ptr());
            }
            if module.is_null() {
                return AddressWait { wake: None, wait: None };
            }
            type Procedure = unsafe extern "system" fn() -> isize;
            AddressWait {
                wake: GetProcAddress(module, c"WakeByAddressAll".as_ptr().cast())
                    .map(|proc| std::mem::transmute::<Procedure, WakeAddress>(proc)),
                wait: GetProcAddress(module, c"WaitOnAddress".as_ptr().cast())
                    .map(|proc| std::mem::transmute::<Procedure, WaitAddress>(proc)),
            }
        }
    })
}

pub(crate) fn wake_address(addr: *const c_void) {
    if let Some(wake) = address_wait().wake {
        // SAFETY: the live address is a key for waking blocked threads.
        unsafe { wake(addr) };
    }
}

/// Wait for a value change, or the timeout if address waits are unavailable.
///
/// # Safety
///
/// `addr` and `cmp` must be valid, readable, and properly aligned for `size`
/// bytes for the full duration of the call, and `size` must be one of the
/// widths accepted by `WaitOnAddress` (1, 2, 4, or 8 bytes).
pub unsafe fn wait_on_address(addr: *const c_void, cmp: *const c_void, size: usize, timeout_ms: u32) -> bool {
    if let Some(wait) = address_wait().wait {
        // SAFETY: the caller passes live equally sized values.
        unsafe { wait(addr, cmp, size, timeout_ms) != 0 }
    } else {
        std::thread::sleep(std::time::Duration::from_millis(u64::from(timeout_ms)));
        false
    }
}

extern "system" fn query(this: This, iid: *const Iid, out: *mut This) -> HRESULT {
    object::answer(
        FENCE,
        iid,
        object::is(iid, &FENCE_IIDS).then_some(this),
        out,
    )
}
extern "system" fn release(this: This) -> u32 {
    object::release_boxed::<Fence>(this)
}

/// An owned COM reference to a [`Fence`], keeping it alive while a queue holds
/// a wait or signal (or a deferred late signal) against it even if the title
/// releases its own reference first.
pub(crate) struct FenceRef(usize);

impl FenceRef {
    /// Retains an additional COM reference to `this` (a live [`Fence`]).
    pub(crate) fn retain(this: This) -> Self {
        object::add_ref(this);
        Self(this as usize)
    }

    pub(crate) fn as_this(&self) -> This {
        self.0 as This
    }

    pub(crate) fn addr(&self) -> usize {
        self.0
    }
}

impl Drop for FenceRef {
    fn drop(&mut self) {
        release(self.as_this());
    }
}
/// The title's call: the value.
extern "system" fn completed(this: This) -> u64 {
    let _zone = mothercore_tracy::zone_fine!("fence: completed value");
    fence(this).value.load(Ordering::Acquire)
}
/// The value, for the layer's own looks.
pub(crate) fn value(this: This) -> u64 {
    fence(this).value.load(Ordering::Acquire)
}
/// A queue of the title's was asked to signal `this` to `value`
/// (`crate::queue`'s `Signal`, before the call can be held, sent ahead or
/// put behind submissions in the air): whatever becomes of it, it ends in
/// [`set`]. The latest call's value is kept, not the highest: a title that
/// winds a fence back leaves waits for the values above uncovered, and an
/// uncovered wait settles as it always did.
pub(crate) fn asked(this: This, value: u64) {
    fence(this).asked.store(value, Ordering::Release);
}

/// How long a null-event wait that a queue signal covers
/// ([`Fence::wait_null_event_covered`]) waits for that signal's [`set`]
/// before it settles everything after all: longer than the card takes for
/// what was sent before a signal in any frame worth having, short enough
/// that a signal which cannot come without the settle (held behind a wait
/// only the settle meets) costs little.
const COVERED_WAIT: std::time::Duration = std::time::Duration::from_millis(6);

impl Fence {
    /// [`Fence::wait_null_event_with`] for the title's call. `drain` runs
    /// first when the value has not been reached (calls still queued ahead
    /// go to their queues). Then, where a queue signal of the title's
    /// already covers `value` ([`asked`]; `MOTHERCORE_FENCE_COVERED_WAIT`,
    /// on by default), the wait is for that signal's [`set`] alone and not
    /// for `settle`, which waits until every submission in the air has
    /// finished, those sent after the signal too, and goes on waiting while
    /// other threads keep submitting: a title thread reading something back
    /// stood behind all the work sent since. After [`COVERED_WAIT`] with
    /// the value still short, it settles as before.
    fn wait_null_event_covered(&self, value: u64, drain: impl FnOnce(), settle: impl FnOnce()) -> HRESULT {
        if self.value.load(Ordering::Acquire) >= value {
            return S_OK;
        }
        drain();
        if self.asked.load(Ordering::Acquire) >= value && crate::perf_flags::fence_covered_wait() {
            let waiters = self.waiters.lock().unwrap_or_else(|e| e.into_inner());
            let (waiters, slept) = self
                .changed
                .wait_timeout_while(waiters, COVERED_WAIT, |_| self.value.load(Ordering::Acquire) < value)
                .unwrap_or_else(|e| e.into_inner());
            drop(waiters);
            if !slept.timed_out() {
                return S_OK;
            }
        }
        self.wait_null_event_with(value, settle)
    }

    /// Blocks until `self.value` reaches at least `value` (`SetEventOnCompletion`
    /// with a null event handle). Uses the lock-free `rewind_seq` + `value` fast
    /// path when already reached and quiescent; otherwise invokes `settle` once
    /// without holding `self.waiters`, then waits on `self.changed` under
    /// `self.waiters` so signals from [`set`] cannot be lost.
    fn wait_null_event_with(&self, value: u64, settle: impl FnOnce()) -> HRESULT {
        let seq0 = self.rewind_seq.load(Ordering::Acquire);
        if (seq0 & 1) == 0 && self.value.load(Ordering::Acquire) >= value {
            if self.rewind_seq.load(Ordering::Acquire) == seq0
                && self.value.load(Ordering::Acquire) >= value
            {
                return S_OK;
            }
        }
        // If a rewind was observed (odd `seq0` or `rewind_seq` changed across
        // the fast-path check), re-check under `waiters` before calling
        // `settle` so a rewind that still leaves `value` reached returns `S_OK`
        // without needlessly settling.
        if (seq0 & 1) != 0 || self.rewind_seq.load(Ordering::Acquire) != seq0 {
            let waiters = self.waiters.lock().unwrap_or_else(|e| e.into_inner());
            if self.value.load(Ordering::Acquire) >= value {
                return S_OK;
            }
            drop(waiters);
        }
        settle();
        let waiters = self.waiters.lock().unwrap_or_else(|e| e.into_inner());
        #[cfg(test)]
        self.blocked.fetch_add(1, Ordering::Relaxed);
        let _waiters = self
            .changed
            .wait_while(waiters, |_| self.value.load(Ordering::Acquire) < value)
            .unwrap_or_else(|e| e.into_inner());
        #[cfg(test)]
        self.blocked.fetch_sub(1, Ordering::Relaxed);
        S_OK
    }
}

extern "system" fn set_event_on_completion(this: This, value: u64, event: *mut c_void) -> HRESULT {
    let _zone = mothercore_tracy::zone!("fence: SetEventOnCompletion");
    let fence = fence(this);
    if event.is_null() {
        // With submissions sent to the card and not waited for
        // (`crate::host::late`) the signal may be behind them: they are
        // settled, without holding `fence.waiters`, before blocking, unless
        // a queue signal covers the value ([`Fence::wait_null_event_covered`]).
        let late = crate::host::late();
        return fence.wait_null_event_covered(
            value,
            || {
                if late {
                    crate::submitahead::drain(crate::submitahead::Drain::Fence);
                }
            },
            || {
                if late {
                    crate::host::settle_for_fence();
                }
            },
        );
    }
    // Lock-free fast path when no rewind is in progress and `fence.value` has
    // already reached `value`. Read-only pre-screen avoids touching TLS when
    // unreached; non-null events pin this thread's private `ThreadSlot` and
    // re-validate `rewind_seq` (`SeqCst`) + `value` (`Acquire`) before calling
    // `SetEvent`, so a concurrent rewind either drains our in-flight `SetEvent`
    // before lowering `value` or forces us onto the mutex slow path.
    let seq0 = fence.rewind_seq.load(Ordering::Acquire);
    if (seq0 & 1) == 0 && fence.value.load(Ordering::Acquire) >= value {
        let signaled = with_signal_guard(fence, || {
            let seq1 = fence.rewind_seq.load(Ordering::SeqCst);
            if (seq1 & 1) == 0 && fence.value.load(Ordering::Acquire) >= value {
                set_event(event as usize);
                true
            } else {
                false
            }
        });
        if signaled == Some(true) {
            return S_OK;
        }
    }
    let mut waiters = Some(fence.waiters.lock().unwrap_or_else(|e| e.into_inner()));
    if fence.value.load(Ordering::Acquire) >= value {
        let signaled_unlocked = with_signal_guard(fence, || {
            drop(waiters.take());
            set_event(event as usize);
        })
        .is_some();
        if !signaled_unlocked {
            // Thread-local storage is tearing down; `waiters` is still held.
            set_event(event as usize);
        }
        return S_OK;
    }
    waiters.as_mut().unwrap().push((value, event as usize));
    #[cfg(feature = "diagnostics")]
    crate::copystat::fence_asked(event as usize);
    S_OK
}
/// Moves the fence to `value` and sets the events that waited for it.
pub(crate) fn set(this: This, value: u64) {
    let fence = fence(this);
    let mut inline = [0usize; 8];
    let mut inline_len = 0usize;
    let mut overflow: Vec<usize> = Vec::new();
    {
        let mut waiters = Some(fence.waiters.lock().unwrap_or_else(|e| e.into_inner()));
        let prev = fence.value.load(Ordering::Relaxed);
        let clear_rewind = if value < prev {
            // Rewind (`new < prev`): bump `rewind_seq` to odd and drain every
            // in-flight unlocked `SetEvent` targeting this fence before
            // lowering `value`.
            fence.rewind_seq.fetch_add(1, Ordering::SeqCst);
            let guard = RewindClearGuard(&fence.rewind_seq);
            drain_active_signals(fence);
            Some(guard)
        } else {
            None
        };
        // Publish `value` and select reached waiters under the same lock so a
        // concurrent D3D12 fence rewind can never let an older signal wake a
        // waiter registered after the rewind.
        fence.value.store(value, Ordering::Release);
        wake_address((&raw const fence.value).cast());
        {
            let list = waiters.as_mut().unwrap();
            if !list.is_empty() {
                list.retain(|&(wanted, event)| {
                    let reached = wanted <= value;
                    if reached {
                        if inline_len < inline.len() {
                            inline[inline_len] = event;
                            inline_len += 1;
                        } else {
                            overflow.push(event);
                        }
                    }
                    !reached
                });
            }
        }
        // Advance `rewind_seq` back to even while `waiters` is still held.
        drop(clear_rewind);
        if inline_len > 0 {
            let signaled_unlocked = with_signal_guard(fence, || {
                drop(waiters.take());
                for &event in inline[..inline_len].iter().chain(overflow.iter()) {
                    set_event(event);
                }
            })
            .is_some();
            if !signaled_unlocked {
                // Thread-local storage is tearing down; `waiters` is still held.
                for &event in inline[..inline_len].iter().chain(overflow.iter()) {
                    set_event(event);
                }
            }
        }
        drop(waiters);
    }
    // Wake blocking null-event waiters and run post-signal hooks strictly after
    // `with_signal_guard` and `waiters` have both been released so no lock is
    // acquired while pinned.
    fence.changed.notify_all();
    crate::framewaits::reached(this as usize, value);
    #[cfg(feature = "diagnostics")]
    for &event in inline[..inline_len].iter().chain(overflow.iter()) {
        crate::copystat::fence_set(event);
    }
}
pub(crate) extern "system" fn signal(this: This, value: u64) -> HRESULT {
    set(this, value);
    // A queue may have waited for it: what it held runs now.
    crate::queue::release_held(crate::queue::Releaser::Fence);
    S_OK
}

extern "system" fn creation_flags(this: This) -> u32 {
    fence(this).flags
}
/// Where the value lives (GPU addresses are CPU addresses).
extern "system" fn gpu_address(this: This) -> u64 {
    (&raw const fence(this).value) as u64
}

/// IUnknown 3, object 4, device child 1, fence 3, fence 1 (2, a console
/// one among them).
static FUNCTIONS: Table<24> = {
    let mut f = object::d3d12_object(object::missing_table::<FENCE, 24>());
    f[0] = query as *const ();
    f[2] = release as *const ();
    f[7] = object::parent_device as *const (); // 0x38
    f[8] = completed as *const (); // 0x40
    f[9] = set_event_on_completion as *const (); // 0x48
    f[10] = signal as *const (); // 0x50
    f[11] = creation_flags as *const (); // 0x58
    f[12] = gpu_address as *const (); // 0x60
    Table(f)
};

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use std::sync::{Arc, mpsc};
    use std::time::Duration;

    struct TestFence(This);
    // SAFETY: `Fence` synchronizes all mutable fields via atomics, `Mutex`, and `Condvar`.
    unsafe impl Send for TestFence {}
    unsafe impl Sync for TestFence {}

    impl TestFence {
        fn new(initial: u64) -> Self {
            let mut out: This = std::ptr::null();
            let hr = create(std::ptr::null(), initial, 0, &FENCE_IIDS[0], &mut out);
            assert_eq!(hr, S_OK);
            assert!(!out.is_null());
            Self(out)
        }

        fn ptr(&self) -> This {
            self.0
        }

        /// Waits until exactly `count` null-event callers are blocked in the
        /// fence's wait. Read under `waiters`, which a caller holds from
        /// counting itself until the wait releases it, so each one counted
        /// is waiting on `changed`. The first such call makes the host
        /// device first (see [`HANG_GUARD`]).
        fn wait_until_blocked(&self, count: usize) {
            let fence = fence(self.0);
            let start = std::time::Instant::now();
            loop {
                let waiters = fence.waiters.lock().unwrap_or_else(|e| e.into_inner());
                let blocked = fence.blocked.load(Ordering::Relaxed);
                drop(waiters);
                if blocked == count {
                    return;
                }
                assert!(
                    start.elapsed() < HANG_GUARD,
                    "{blocked} waiters blocked after {HANG_GUARD:?}, wanted {count}"
                );
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }

    impl Drop for TestFence {
        fn drop(&mut self) {
            release(self.0);
        }
    }

    /// How long a waiter may take to return once its value is reached
    /// before the test calls it hung. Only a guard against a hang: the
    /// first null-event wait in the process makes the host device
    /// (`crate::host::settle_for_fence`), which a loaded runner has taken
    /// seconds for, so no test asserts how soon a waiter returns.
    const HANG_GUARD: Duration = Duration::from_secs(120);

    /// A thread blocked in `SetEventOnCompletion(target, NULL)`.
    struct Waiter {
        target: u64,
        returned: mpsc::Receiver<HRESULT>,
    }

    impl Waiter {
        fn spawn(f: &Arc<TestFence>, target: u64) -> Self {
            let f = Arc::clone(f);
            let (send, returned) = mpsc::channel();
            std::thread::spawn(move || {
                let hr = set_event_on_completion(f.ptr(), target, std::ptr::null_mut());
                let _ = send.send(hr);
            });
            Self { target, returned }
        }

        /// The call has not returned. Only meaningful once the waiter has
        /// blocked ([`TestFence::wait_until_blocked`]): before that it
        /// passes whatever the fence does. A fence that woke it early may
        /// not have returned yet; [`Self::short_while`] gives it the chance.
        fn assert_blocked(&self) {
            assert!(
                matches!(self.returned.try_recv(), Err(mpsc::TryRecvError::Empty)),
                "the waiter for {} returned before the fence reached it",
                self.target
            );
        }

        /// The call returns S_OK; waits for it.
        fn assert_returns_ok(&self) {
            match self.returned.recv_timeout(HANG_GUARD) {
                Ok(hr) => assert_eq!(hr, S_OK),
                Err(mpsc::RecvTimeoutError::Timeout) => panic!(
                    "the waiter for {} still blocked {HANG_GUARD:?} after the fence reached it",
                    self.target
                ),
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    panic!("the waiter for {} panicked", self.target)
                }
            }
        }

        /// Time for a waiter woken too early to return, before
        /// [`Self::assert_blocked`]. A fence that wakes no one early never
        /// fails on it, however long a thread is held up.
        fn short_while() {
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn null_event_returns_immediately_when_value_already_reached() {
        let f = TestFence::new(5);
        assert_eq!(set_event_on_completion(f.ptr(), 5, std::ptr::null_mut()), S_OK);
        assert_eq!(set_event_on_completion(f.ptr(), 3, std::ptr::null_mut()), S_OK);
    }

    #[test]
    fn null_event_blocks_until_set_reaches_target_value() {
        let f = Arc::new(TestFence::new(0));
        let waiter = Waiter::spawn(&f, 5);
        f.wait_until_blocked(1);

        // Intermediate value below target must not unblock the waiter.
        set(f.ptr(), 3);
        Waiter::short_while();
        waiter.assert_blocked();

        set(f.ptr(), 5);
        waiter.assert_returns_ok();
    }

    #[test]
    fn null_event_wakes_multiple_waiters_at_their_respective_thresholds() {
        let f = Arc::new(TestFence::new(0));
        let w3 = Waiter::spawn(&f, 3);
        let w5a = Waiter::spawn(&f, 5);
        let w5b = Waiter::spawn(&f, 5);
        f.wait_until_blocked(3);

        set(f.ptr(), 3);
        w3.assert_returns_ok();
        Waiter::short_while();
        w5a.assert_blocked();
        w5b.assert_blocked();

        set(f.ptr(), 5);
        w5a.assert_returns_ok();
        w5b.assert_returns_ok();
    }

    #[test]
    fn null_event_does_not_lose_signal_between_initial_check_and_wait() {
        // Exercises the window between the initial unlocked check and entering
        // `Condvar::wait` (including confirming `settle` runs without holding
        // `waiters`, so calling `set` inside or concurrently with `settle`
        // cannot deadlock or lose the wakeup).
        let f = Arc::new(TestFence::new(0));
        let settle_calls = AtomicUsize::new(0);
        let ptr = f.ptr();
        let hr = fence(ptr).wait_null_event_with(7, || {
            settle_calls.fetch_add(1, Ordering::Relaxed);
            set(ptr, 7);
        });
        assert_eq!(hr, S_OK);
        assert_eq!(settle_calls.load(Ordering::Relaxed), 1);

        // Repeated concurrent check-to-wait stress rounds: signaller races
        // directly against the waiter entering `wait_null_event_with`.
        for round in 1..=64u64 {
            let target = 10 + round;
            let f_s = Arc::clone(&f);
            let signaller = std::thread::spawn(move || {
                set(f_s.ptr(), target);
            });
            let hr = fence(f.ptr()).wait_null_event_with(target, || {
                std::thread::yield_now();
            });
            assert_eq!(hr, S_OK);
            signaller.join().unwrap();
        }
    }

    #[test]
    fn a_wait_a_queue_signal_covers_does_not_settle() {
        let f = Arc::new(TestFence::new(0));
        asked(f.ptr(), 9);
        let f_s = Arc::clone(&f);
        let signaller = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(1));
            set(f_s.ptr(), 9);
        });
        let (drained, settled) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let hr = fence(f.ptr()).wait_null_event_covered(
            9,
            || {
                drained.fetch_add(1, Ordering::Relaxed);
            },
            || {
                settled.fetch_add(1, Ordering::Relaxed);
            },
        );
        signaller.join().unwrap();
        assert_eq!(hr, S_OK);
        assert_eq!(drained.load(Ordering::Relaxed), 1);
        assert_eq!(settled.load(Ordering::Relaxed), 0, "the signal's set met the wait");
    }

    #[test]
    fn an_uncovered_wait_and_a_covered_one_whose_signal_stays_away_settle_once() {
        // Uncovered: no queue signal asked for the value (a CPU signal or a
        // write moves it), so the card is settled at once, as before.
        // Covered, but the signal does not come within `COVERED_WAIT`: settled then.
        for covered in [false, true] {
            let f = Arc::new(TestFence::new(0));
            if covered {
                asked(f.ptr(), 4);
            }
            let settled = AtomicUsize::new(0);
            let hr = fence(f.ptr()).wait_null_event_covered(
                4,
                || {},
                || {
                    settled.fetch_add(1, Ordering::Relaxed);
                    // What the settle brings about in the layer.
                    set(f.ptr(), 4);
                },
            );
            assert_eq!(hr, S_OK);
            assert_eq!(settled.load(Ordering::Relaxed), 1, "covered: {covered}");
        }
        // A fence wound back: the latest signal's value is what covers.
        let f = TestFence::new(0);
        asked(f.ptr(), 100);
        asked(f.ptr(), 5);
        assert_eq!(fence(f.ptr()).asked.load(Ordering::Acquire), 5);
    }

    #[test]
    fn non_null_event_registration_and_signal_behavior_unchanged() {
        use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0, WAIT_TIMEOUT};
        use windows_sys::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

        let f = TestFence::new(1);
        // SAFETY: creating an unnamed manual-reset Win32 event.
        let ev_already = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
        let ev_later = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
        assert!(!ev_already.is_null() && !ev_later.is_null());

        assert_eq!(set_event_on_completion(f.ptr(), 1, ev_already), S_OK);
        assert_eq!(unsafe { WaitForSingleObject(ev_already, 0) }, WAIT_OBJECT_0);

        assert_eq!(set_event_on_completion(f.ptr(), 4, ev_later), S_OK);
        assert_eq!(unsafe { WaitForSingleObject(ev_later, 0) }, WAIT_TIMEOUT);

        set(f.ptr(), 4);
        assert_eq!(unsafe { WaitForSingleObject(ev_later, 1000) }, WAIT_OBJECT_0);

        unsafe {
            CloseHandle(ev_already);
            CloseHandle(ev_later);
        }
    }
}
