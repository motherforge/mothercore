//! Job workers woken when the title's main thread starts to wait for its
//! task graph (`MOTHERCORE_JOIN_WAKE`: on unless `0` or `off`; `all` asks
//! for every worker of a pool).
//!
//! The title's main thread ends each step of its update by waiting for a
//! task graph. The jobs of that graph are in the queues of its job pools by
//! then. A job that sits in a queue while the workers that could take it are
//! asleep is time the main thread waits for nothing: on a processor whose
//! cores are all taken, a worker the title signalled when the job was pushed
//! can be a long way from running, and the title does not look again.
//!
//! At the entry of that wait this module looks at the two pools the update
//! uses: how many workers each has, how many are awake, and how many jobs
//! its queues hold. Where jobs are queued and workers sleep, it calls the
//! title's own function that wakes a pool's workers, with the number that
//! should be awake. What pool 0 holds past its last worker counts for the
//! pool it hands work on to, as in the title. The same look is taken where
//! the main thread waits for one of its descriptors
//! (`MOTHERCORE_JOIN_WAKE_DESCRIPTOR=0` leaves that wait alone).
//!
//! Only the main thread acts. It is known by its first wait from the
//! world's update. Nothing changes what a job does, which worker may take
//! it, or the order a queue hands jobs out: a sleeping worker is told sooner
//! that there is work, with the call the title makes itself.
//!
//! The places are those of the one build known. Every function this reads the
//! layout of, calls or hooks is compared with a checksum of its code first,
//! and the call that is redirected with the bytes it must have; one that
//! differs and nothing is placed. That waiting on stranded jobs costs frame
//! time on six and eight cores is what other layers report of this title;
//! it is not measured here yet.

use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed};

use mothercore_loader::callhook::{self, Regs};

const BUILD_1_0_2_1: &str = "b99f876b74d4a77f";

/// The wait for a task graph and its reset: the graph in `rcx`.
const GRAPH_WAIT: usize = 0x0509_8940;
/// Its first instructions (`push rsi`; `sub rsp, 20h`), which the hook's
/// thunk runs in their place.
const GRAPH_WAIT_ENTRY: [u8; 5] = [0x56, 0x48, 0x83, 0xEC, 0x20];
/// Where the world's update returns to from that wait: the main thread's.
const WORLD_WAIT_RETURN: usize = 0x0067_B779;
/// The count of a graph's jobs still out, and of its nodes: a graph with
/// either at zero has nothing to wait for.
const GRAPH_OUT: usize = 0x48;
const GRAPH_NODES: usize = 0x0B0;

/// The title's four job pools, 0x40 bytes each.
const POOLS: usize = 0x071B_FD00;
const POOL_BYTES: usize = 0x40;
const POOL_COUNT: usize = 4;
/// In a pool: its workers, its queues, its own number, how many workers,
/// the number of its last queue, and the pool it hands work on to.
const POOL_WORKERS: usize = 0x00;
const POOL_QUEUES: usize = 0x08;
const POOL_INDEX: usize = 0x10;
const POOL_WORKER_COUNT: usize = 0x14;
const POOL_LAST_QUEUE: usize = 0x18;
const POOL_NEXT: usize = 0x28;
/// A worker, and where it says it is awake.
const WORKER_BYTES: usize = 0x40;
const WORKER_AWAKE: usize = 0x10;
/// A queue: the count pushed, then the count taken; 2048 places.
const QUEUE_BYTES: usize = 0x6008;
const QUEUE_PLACES: u32 = 2048;
/// What is counted of pool 0's queues past its sleeping workers, for the
/// pool it hands work on to.
const PAST_OWN_WORKERS: u32 = 64;

/// The title's function that wakes workers of a pool until so many are
/// awake: `(pool, how many)`.
const WAKE_WORKERS: usize = 0x04DA_4240;

/// A wait for one of the main thread's descriptors, the call in it that
/// waits, and the wait it calls: `(handle) -> u32`.
const DESCRIPTOR_WAIT: usize = 0x005D_F600;
const DESCRIPTOR_WAIT_CALL: usize = 0x005D_F640;
const WAIT_ONE: usize = 0x0017_84D0;

/// The code this module relies on: where, how many bytes, and their
/// FNV-1a checksum. The pools' maker, the two functions that take a job, the
/// test for an empty queue, the push's wake and the waker itself give the
/// layout read here; the last two are the descriptor wait and what it calls.
const CODE: [(&str, usize, usize, u64); 9] = [
    ("the wait for a task graph", GRAPH_WAIT, 5, 0xFD28_DB75_7896_511C),
    ("the maker of a job pool", 0x0582_CAB0, 21, 0xAF2A_F06A_D9FA_954C),
    ("a pool's take of a job", 0x04D9_D9F0, 33, 0xB19C_7114_DB5C_C2A2),
    ("the test for an empty queue", 0x04D9_DA50, 11, 0x8BE8_BA7F_8422_C8A8),
    ("a queue's take of a job", 0x04D9_DA60, 15, 0x7067_743C_6060_B304),
    ("the wake after a push", 0x04DA_4200, 60, 0x1822_A524_EBBB_52B9),
    ("the waker of a pool's workers", WAKE_WORKERS, 150, 0xCB37_03EC_74E3_F60D),
    ("the wait for a descriptor", DESCRIPTOR_WAIT, 81, 0x121C_6D83_EFA2_0EFB),
    ("the wait it calls", WAIT_ONE, 12, 0xD8C1_DF08_8414_EDDA),
];
/// How many of [`CODE`] the graph wait needs; the rest are the descriptor
/// wait's.
const CODE_OF_THE_GRAPH_WAIT: usize = 7;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Off,
    Queued,
    All,
}

fn asked(value: Option<&str>) -> Mode {
    match value.map(str::trim) {
        None | Some("" | "1" | "on") => Mode::Queued,
        Some("all") => Mode::All,
        Some(_) => Mode::Off,
    }
}

static MODE: AtomicU32 = AtomicU32::new(0);
static BASE: AtomicUsize = AtomicUsize::new(0);
/// The main thread's id; 0 until its first wait from the world's update.
static MAIN: AtomicU32 = AtomicU32::new(0);

fn mode() -> Mode {
    match MODE.load(Relaxed) {
        2 => Mode::Queued,
        3 => Mode::All,
        _ => Mode::Off,
    }
}

fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xCBF2_9CE4_8422_2325, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01B3))
}

/// The five bytes of a `call` at `site` to `target`, both offsets in one
/// image.
fn call_bytes(site: usize, target: usize) -> [u8; 5] {
    let rel = (target as i64 - (site as i64 + 5)) as i32;
    let r = rel.to_le_bytes();
    [0xE8, r[0], r[1], r[2], r[3]]
}

/// A pool as a look finds it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Pool {
    workers: u32,
    awake: u32,
    queued: u32,
}

impl Pool {
    /// How many workers should be awake.
    fn wanted(self, mode: Mode) -> u32 {
        match mode {
            Mode::All => self.workers,
            _ => (self.awake + self.queued).min(self.workers),
        }
    }

    /// The jobs queued past the last worker.
    fn past(self) -> u32 {
        (self.awake + self.queued).saturating_sub(self.workers)
    }
}

/// The jobs in queues whose counts are `counts` (pushed, taken), up to
/// `most`. A queue whose counts are further apart than it has places is
/// being written and is left out.
fn queued(counts: impl Iterator<Item = (u32, u32)>, most: u32) -> u32 {
    let mut total = 0u32;
    if most == 0 {
        return 0;
    }
    for (pushed, taken) in counts {
        let held = pushed.wrapping_sub(taken);
        if held <= QUEUE_PLACES {
            total = total.saturating_add(held);
            if total >= most {
                return most;
            }
        }
    }
    total
}

/// What the pool the title hands work on to is asked for: its awake
/// workers and `past` more, at most all of them. None if that wakes nobody.
fn handed_on(next: Pool, past: u32) -> Option<u32> {
    let wanted = (next.awake + past).min(next.workers);
    (wanted > next.awake).then_some(wanted)
}

fn pool_at(index: usize) -> usize {
    BASE.load(Relaxed) + POOLS + index * POOL_BYTES
}

/// The pool `index`'s arrays and counts, if they are what the layout says.
struct Arrays {
    workers: usize,
    queues: usize,
    count: u32,
    queue_count: usize,
}

fn arrays(index: usize) -> Option<Arrays> {
    let pool = pool_at(index);
    // SAFETY: the pools lie in the image's data, whose layout the checksums
    // of the code that makes and reads them stand for.
    let (workers, queues, own, count, last) = unsafe {
        (
            ((pool + POOL_WORKERS) as *const usize).read_volatile(),
            ((pool + POOL_QUEUES) as *const usize).read_volatile(),
            ((pool + POOL_INDEX) as *const u32).read_volatile(),
            ((pool + POOL_WORKER_COUNT) as *const u32).read_volatile(),
            ((pool + POOL_LAST_QUEUE) as *const i32).read_volatile(),
        )
    };
    let whole = workers != 0 && queues != 0 && own as usize == index && (1..=64).contains(&count) && (0..16).contains(&last);
    whole.then(|| Arrays { workers, queues, count, queue_count: last as usize + 1 })
}

impl Arrays {
    fn awake(&self) -> u32 {
        (0..self.count as usize)
            .map(|k| {
                // SAFETY: a worker of the pool's array, `count` of them.
                let awake = unsafe { ((self.workers + k * WORKER_BYTES + WORKER_AWAKE) as *const u32).read_volatile() };
                awake.min(1)
            })
            .sum()
    }

    /// The pool now; `beyond`: how many queued jobs past the sleeping
    /// workers still count.
    fn look(&self, beyond: u32) -> Pool {
        let awake = self.awake();
        let counts = (0..self.queue_count).map(|q| {
            let queue = self.queues + q * QUEUE_BYTES;
            // SAFETY: a queue of the pool's array, `queue_count` of them.
            unsafe { ((queue as *const u32).read_volatile(), ((queue + 4) as *const u32).read_volatile()) }
        });
        Pool { workers: self.count, awake, queued: queued(counts, (self.count - awake).saturating_add(beyond)) }
    }
}

/// Up to three calls of the title's waker: (pool, how many awake).
type Plan = [(usize, u32); 3];

fn plan(mode: Mode) -> Plan {
    let mut plan: Plan = [(0, 0); 3];
    let mut past = 0;
    for (index, slot) in plan.iter_mut().take(2).enumerate() {
        let Some(arrays) = arrays(index) else {
            continue;
        };
        let pool = arrays.look(if index == 0 { PAST_OWN_WORKERS } else { 0 });
        let wanted = pool.wanted(mode);
        if wanted > pool.awake {
            *slot = (pool_at(index), wanted);
        }
        if index == 0 && mode == Mode::Queued {
            past = pool.past();
        }
    }
    if past == 0 {
        return plan;
    }
    // SAFETY: pool 0, as above.
    let next = unsafe { ((pool_at(0) + POOL_NEXT) as *const usize).read_volatile() };
    if next == 0 {
        return plan;
    }
    let Some(index) = (1..POOL_COUNT).find(|&k| pool_at(k) == next) else {
        return plan;
    };
    let Some(arrays) = arrays(index) else {
        return plan;
    };
    let seen = Pool { workers: arrays.count, awake: arrays.awake(), queued: 0 };
    if let Some(wanted) = handed_on(seen, past) {
        if plan[1].0 == next {
            plan[1].1 = plan[1].1.max(wanted);
        } else {
            plan[2] = (next, wanted);
        }
    }
    plan
}

type Waker = unsafe extern "system" fn(usize, u32);
type WaitOne = unsafe extern "system" fn(usize) -> u32;

/// One look of the main thread, and the wakes it leads to.
fn look() {
    let plan = plan(mode());
    for &(pool, wanted) in plan.iter().filter(|p| p.0 != 0) {
        // SAFETY: the title's waker, whose code was checked, with a pool of
        // its own and a count within its workers.
        unsafe { std::mem::transmute::<usize, Waker>(BASE.load(Relaxed) + WAKE_WORKERS)(pool, wanted) };
    }
}

fn thread() -> u32 {
    // SAFETY: no preconditions.
    unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() }
}

/// Whether the calling thread is the main thread; `from`: where its wait
/// returns to in the image, which tells the main thread's first.
fn is_main(main: &AtomicU32, from: usize, thread: impl Fn() -> u32) -> bool {
    match main.load(Relaxed) {
        0 => from == WORLD_WAIT_RETURN && main.compare_exchange(0, thread(), Relaxed, Relaxed).is_ok(),
        known => known == thread(),
    }
}

/// At the entry of the wait for a task graph.
unsafe extern "C" fn graph_wait_entered(regs: *mut Regs) {
    // SAFETY: the registers the thunk saved.
    let (graph, ret) = unsafe { ((*regs).rcx as usize, (*regs).ret as usize) };
    if graph == 0 {
        return;
    }
    // Before the graph is looked at: an empty wait of the world's update
    // still tells the main thread.
    if !is_main(&MAIN, ret.wrapping_sub(BASE.load(Relaxed)), thread) {
        return;
    }
    // SAFETY: the title's graph, which it passes to its own wait.
    let (out, nodes) =
        unsafe { (((graph + GRAPH_OUT) as *const u32).read_unaligned(), ((graph + GRAPH_NODES) as *const u32).read_unaligned()) };
    if out != 0 && nodes != 0 {
        look();
    }
}

/// In place of the wait the main thread's descriptor wait calls.
unsafe extern "system" fn descriptor_wait(handle: usize) -> u32 {
    let main = MAIN.load(Relaxed);
    if main != 0 && main == thread() {
        look();
    }
    // SAFETY: the wait this call named, with its own argument.
    unsafe { std::mem::transmute::<usize, WaitOne>(BASE.load(Relaxed) + WAIT_ONE)(handle) }
}

/// Whether the first `count` entries of [`CODE`] are what they were in the
/// build; says which is not.
///
/// # Safety
/// `base` is the mapped title image.
unsafe fn code_is_known(base: usize, range: std::ops::Range<usize>) -> bool {
    for &(what, at, len, sum) in &CODE[range] {
        // SAFETY: inside the image, by the build's hash.
        let found = unsafe { std::slice::from_raw_parts((base + at) as *const u8, len) };
        if fnv1a(found) != sum {
            tracing::warn!("join wake: {what} is not the build's code; left out");
            return false;
        }
    }
    true
}

/// Places the wake at the main thread's waits, for the build this knows.
///
/// # Safety
/// `base` is the mapped title image and no title thread runs yet.
pub unsafe fn install(blake3_hex: &str, base: usize) {
    let asked = asked(std::env::var("MOTHERCORE_JOIN_WAKE").ok().as_deref());
    if asked == Mode::Off {
        tracing::info!("join wake: off (MOTHERCORE_JOIN_WAKE)");
        return;
    }
    if !blake3_hex.to_ascii_lowercase().starts_with(BUILD_1_0_2_1) {
        return;
    }
    // SAFETY: the caller's image.
    if !unsafe { code_is_known(base, 0..CODE_OF_THE_GRAPH_WAIT) } {
        return;
    }
    BASE.store(base, Relaxed);
    MODE.store(
        match asked {
            Mode::Queued => 2,
            Mode::All => 3,
            Mode::Off => 0,
        },
        Relaxed,
    );
    // SAFETY: the entry checked above, before the title runs.
    if let Err(error) = unsafe { callhook::hook_entry(base + GRAPH_WAIT, &GRAPH_WAIT_ENTRY, graph_wait_entered) } {
        MODE.store(0, Relaxed);
        tracing::warn!(%error, "join wake: the wait for a task graph was not hooked; nothing placed");
        return;
    }
    let descriptor = std::env::var("MOTHERCORE_JOIN_WAKE_DESCRIPTOR").map_or(true, |v| !matches!(v.trim(), "0" | "off"))
        // SAFETY: the caller's image.
        && unsafe { code_is_known(base, CODE_OF_THE_GRAPH_WAIT..CODE.len()) }
        // SAFETY: a call in the function checked just now, to the wait
        // checked with it; the hook has that wait's signature.
        && match unsafe {
            mothercore_loader::call_site(
                base + DESCRIPTOR_WAIT_CALL,
                &call_bytes(DESCRIPTOR_WAIT_CALL, WAIT_ONE),
                descriptor_wait as *const () as usize,
            )
        } {
            Ok(()) => true,
            Err(error) => {
                tracing::warn!(%error, "join wake: the descriptor wait was not redirected");
                false
            }
        };
    tracing::info!(
        mode = ?asked,
        descriptor_wait = descriptor,
        "join wake: placed at the main thread's wait for its task graph (MOTHERCORE_JOIN_WAKE=0: off, all: every worker; \
         MOTHERCORE_JOIN_WAKE_DESCRIPTOR=0: not at its descriptor wait)"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_is_on_unless_it_names_something_else() {
        for on in [None, Some(""), Some("1"), Some(" on ")] {
            assert_eq!(asked(on), Mode::Queued, "{on:?}");
        }
        assert_eq!(asked(Some("all")), Mode::All);
        for off in ["0", "off", "false", "2", "queued", "report"] {
            assert_eq!(asked(Some(off)), Mode::Off, "{off}");
        }
    }

    #[test]
    fn queued_jobs_are_counted_up_to_the_most_and_torn_counts_left_out() {
        let counts = [(1, u32::MAX), (0, 1), (2049, 0), (2048, 0), (10, 0)];
        // 2 across the wrap, a queue read mid-write (taken past pushed), one
        // past its places, a full one and ten.
        assert_eq!(queued(counts.into_iter(), u32::MAX), 2 + 2048 + 10);
        assert_eq!(queued(counts.into_iter(), 5), 5);
        assert_eq!(queued(std::iter::from_fn(|| panic!("nothing is read for nobody")), 0), 0);
        assert_eq!(queued([].into_iter(), 9), 0);
    }

    #[test]
    fn a_pool_is_asked_for_its_awake_workers_and_one_more_for_each_job() {
        let pool = |awake, queued| Pool { workers: 8, awake, queued };
        assert_eq!(pool(3, 0).wanted(Mode::Queued), 3);
        assert_eq!(pool(3, 2).wanted(Mode::Queued), 5);
        assert_eq!(pool(3, 40).wanted(Mode::Queued), 8);
        assert_eq!(pool(3, 0).wanted(Mode::All), 8);
        assert_eq!((pool(3, 5).past(), pool(3, 40).past(), pool(8, 1).past()), (0, 35, 1));
    }

    #[test]
    fn work_past_a_pools_last_worker_wakes_the_pool_it_hands_on_to() {
        let next = |awake| Pool { workers: 4, awake, queued: 0 };
        assert_eq!(handed_on(next(1), 2), Some(3));
        assert_eq!(handed_on(next(1), 35), Some(4));
        assert_eq!(handed_on(next(4), 35), None);
        assert_eq!(handed_on(next(2), 0), None);
    }

    #[test]
    fn the_main_thread_is_the_first_to_wait_from_the_worlds_update() {
        let main = AtomicU32::new(0);
        assert!(!is_main(&main, 0x1234, || 7));
        assert_eq!(main.load(Relaxed), 0);
        assert!(is_main(&main, WORLD_WAIT_RETURN, || 7));
        assert!(is_main(&main, 0x1234, || 7));
        // Another thread, from the same place or any other.
        assert!(!is_main(&main, WORLD_WAIT_RETURN, || 9) && !is_main(&main, 0x1234, || 9));
        assert_eq!(main.load(Relaxed), 7);
    }

    #[test]
    fn the_redirected_call_is_the_one_from_its_site_to_the_wait() {
        let bytes = call_bytes(DESCRIPTOR_WAIT_CALL, WAIT_ONE);
        assert!(callhook::is_call_to(&bytes, DESCRIPTOR_WAIT_CALL, WAIT_ONE));
        assert!(!callhook::is_call_to(&bytes, DESCRIPTOR_WAIT_CALL, WAIT_ONE + 1));
        assert_eq!(call_bytes(0x1000, 0x1005), [0xE8, 0, 0, 0, 0]);
        // Inside the function the checksum covers.
        assert!((DESCRIPTOR_WAIT..DESCRIPTOR_WAIT + 81 - 4).contains(&DESCRIPTOR_WAIT_CALL));
    }

    #[test]
    fn the_checksum_is_fnv_1a_and_covers_the_entry_the_hook_runs() {
        assert_eq!(fnv1a(b""), 0xCBF2_9CE4_8422_2325);
        assert_eq!(fnv1a(b"a"), 0xAF63_DC4C_8601_EC8C);
        assert_eq!(fnv1a(&GRAPH_WAIT_ENTRY), CODE[0].3);
        assert_eq!((CODE[0].1, CODE[0].2), (GRAPH_WAIT, GRAPH_WAIT_ENTRY.len()));
        assert_eq!(CODE[CODE_OF_THE_GRAPH_WAIT - 1].1, WAKE_WORKERS);
    }
}
