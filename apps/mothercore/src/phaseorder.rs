//! The longest render phases start first on the recording threads
//! (`MOTHERCORE_PHASE_ORDER`: on unless `0` or `off`).
//!
//! The title's render thread puts a frame's render phases in a queue, batch
//! by batch, and its recording threads take them in that order. A frame's
//! recording is done when its longest phase is, so a long phase that stands
//! late in a batch ends the frame late: the threads that took the short ones
//! before it are idle by then. With more recording threads than the title's
//! own five (`crate::subrender`) there is a thread to give it at once.
//!
//! Three things are done, all in the title's own queue:
//!
//! 1. Each phase's time is measured where a recording thread runs it, and
//!    kept as a moving mean by the phase's number and function.
//! 2. When the render thread has queued a batch and takes the queue's lock
//!    to end it, the phases of that batch that wait for no other and took
//!    1.2 ms or more are moved to its front, longest first. At most two
//!    fewer than the threads woken are in front or running at once, so that
//!    two threads always go on with the rest in the title's order: the card
//!    is given the lists in that order, and the first of them must not wait
//!    behind every long phase.
//! 3. The wake of the recording threads, which the title sends when it
//!    queues a batch's first phase, is held until the batch is in order and
//!    the lock is given back: a thread woken sooner would take the first
//!    phase as it stood, or wait for the lock.
//!
//! What is not changed: which phases run, what each records, the lists'
//! order to the card (the title keeps that in an array of its own, which is
//! not touched), and the place of a phase that waits for another. Such a
//! phase is never moved to the front, and since everything not moved keeps
//! its order, none comes before the phase it waits for.
//!
//! The places are those of the one build known, and only with the recording
//! threads added: `crate::subrender` places this once its own hooks are in.
//! Each of the five calls redirected is compared with the call it must be
//! (the same site, the same function called) before it is changed; the
//! queue's counts are checked against each other at every batch, and one
//! that does not add up is left as it stands. That ordering by length
//! shortens the frame is what other layers report of this title on six and
//! eight cores. Measured here (2026-12-26, Ryzen 7 5800X3D, RTX 5080, a
//! walk in the city at 2560x1440 as Series X, one build with the switch on
//! and off, two rounds): 37.2 and 37.0 fps on against 32.7 and 32.1 off.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::time::Instant;

/// `frame_run_render_phases`, as `mothercore_game`'s table has it for the
/// build these places are of.
pub(crate) const RUN_PHASES: usize = 0x043C_38A0;

/// In it: the lock of the queue before a batch is ended, the two places the
/// lock is given back after, and the wake sent with a batch's first phase.
const LOCK_SITE: usize = 0x043C_3B41;
const UNLOCK_SITES: [usize; 2] = [0x043C_3B96, 0x043C_3C08];
const WAKE_SITE: usize = 0x043C_407A;
/// In a recording thread's loop: the call that runs the phase it took,
/// `(task, context, async context)`.
const RUN_SITE: usize = 0x043C_430F;
/// What those calls name: the lock and its release `(mutex)`, the wake
/// `(event)`, and the runner of a task.
const LOCK: usize = 0x04E9_B640;
const UNLOCK: usize = 0x04E9_B630;
const WAKE: usize = 0x0000_5930;
const RUN: usize = 0x043C_4370;

/// The queue: 128 tasks in a ring, then how many were put in, how many
/// taken, and how many it holds.
const RING: usize = 0x09C3_BA30;
const RING_PLACES: usize = 128;
const PUT: usize = 0x09C3_BE48;
const TAKEN: usize = 0x09C3_BE4C;
const HELD: usize = 0x09C3_BE50;
/// A batch longer than this is not one this knows.
const LONGEST_BATCH: usize = 120;
/// In a phase: the semaphore of the phase it waits for (0: none), its
/// function, and its number.
const PHASE_WAITS_FOR: usize = 0x00;
const PHASE_FUNCTION: usize = 0x08;
const PHASE_NUMBER: usize = 0x1C;

/// A phase is long from this many microseconds on.
const LONG_US: u32 = 1_200;
/// The threads left to the title's order.
const KEPT_FOR_THE_REST: u32 = 2;
/// The most wakes held, and the most phases in front at once.
const MOST_WAKES: usize = 16;
const MOST_IN_FRONT: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Off,
    Order,
}

fn asked(value: Option<&str>) -> Mode {
    match value.map(str::trim) {
        None | Some("" | "1" | "on") => Mode::Order,
        Some(_) => Mode::Off,
    }
}

static BASE: AtomicUsize = AtomicUsize::new(0);
/// Whether a long phase that waits at a gate goes in front too
/// (`MOTHERCORE_PHASE_ORDER_GATED`: on unless `0` or `off`). Seen in a batch
/// as the title queues it (2026-12-28): the phases that "wait for another"
/// name one of three gates, each first named by a short phase near the
/// batch's front, and the two longest of them (some 10 ms each) stood so
/// late that they began 11 and 13 ms into a frame queued whole at 1.2 ms.
/// The first phase of a batch to name a gate is never moved, and two
/// threads go on in the title's order, so what opens a gate is reached as
/// before.
static GATED: AtomicBool = AtomicBool::new(false);
/// Whether batches are put in order (and wakes held).
static ORDERS: AtomicBool = AtomicBool::new(false);
/// Whether the wakes go out after the lock is given back.
static WAKES_AFTER_UNLOCK: AtomicBool = AtomicBool::new(false);
static THREADS: AtomicU32 = AtomicU32::new(0);

/// The wakes held: only the render thread writes and sends them.
static WAKES: [AtomicUsize; MOST_WAKES] = [const { AtomicUsize::new(0) }; MOST_WAKES];
static WAKES_HELD: AtomicUsize = AtomicUsize::new(0);

/// The tasks moved to the front that no thread has started yet.
static IN_FRONT: [AtomicUsize; MOST_IN_FRONT] = [const { AtomicUsize::new(0) }; MOST_IN_FRONT];
/// Long phases running now.
static LONG_RUNNING: AtomicU32 = AtomicU32::new(0);

/// The phases' times: a phase's key, and the moving mean of its
/// microseconds. Open addressing; a key is written once.
const TIMES: usize = 256;
const PROBES: usize = 8;
static KEYS: [AtomicU64; TIMES] = [const { AtomicU64::new(0) }; TIMES];
static MICROS: [AtomicU32; TIMES] = [const { AtomicU32::new(0) }; TIMES];

/// A phase's key: its function's place in the image and its number. Never 0.
fn key(function: usize, number: u32) -> u64 {
    ((function as u64) << 32) | u64::from(number) | (1 << 63)
}

fn first_slot(key: u64) -> usize {
    (key.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 56) as usize
}

/// The slot of `key`, made if there is room near its place.
fn slot(key: u64, make: bool) -> Option<usize> {
    for probe in 0..PROBES {
        let at = (first_slot(key) + probe) % TIMES;
        match KEYS[at].load(Relaxed) {
            found if found == key => return Some(at),
            0 if make => match KEYS[at].compare_exchange(0, key, Relaxed, Relaxed) {
                Ok(_) => return Some(at),
                Err(found) if found == key => return Some(at),
                Err(_) => {}
            },
            0 => return None,
            _ => {}
        }
    }
    None
}

/// The mean after a run of `micros`: an eighth of the way to it.
fn mean(old: u32, micros: u32) -> u32 {
    let micros = micros.min(50_000);
    if old == 0 { micros.max(1) } else { ((u64::from(old) * 7 + u64::from(micros)) / 8) as u32 }
}

fn timed(key: u64) -> u32 {
    slot(key, false).map_or(0, |at| MICROS[at].load(Relaxed))
}

fn time(key: u64, micros: u32) {
    if let Some(at) = slot(key, true) {
        MICROS[at].store(mean(MICROS[at].load(Relaxed), micros), Relaxed);
    }
}

/// The order of a batch whose phases weigh `weights` (0: one that is not
/// moved): into `order`, the places of those that go in front, longest
/// first, then every other place as it stood. `kept[i]`: phase `i` was moved
/// to the front before and is still there, which takes none of `room`.
/// Returns how many are in front and how many of them are new there.
fn order(weights: &[u32], kept: &[bool], room: usize, order: &mut [u8]) -> (usize, usize) {
    let count = weights.len();
    let mut long = [0u8; RING_PLACES];
    let mut longs = 0;
    for (i, &weight) in weights.iter().enumerate() {
        if weight >= LONG_US {
            long[longs] = i as u8;
            longs += 1;
        }
    }
    long[..longs].sort_unstable_by(|&a, &b| weights[b as usize].cmp(&weights[a as usize]).then(a.cmp(&b)));
    let mut front = [false; RING_PLACES];
    let (mut filled, mut new) = (0, 0);
    for &i in &long[..longs] {
        if kept[i as usize] || new < room {
            new += usize::from(!kept[i as usize]);
            front[i as usize] = true;
            order[filled] = i;
            filled += 1;
        }
    }
    let in_front = filled;
    for i in 0..count {
        if !front[i] {
            order[filled] = i as u8;
            filled += 1;
        }
    }
    (in_front, new)
}

/// How many more phases may go in front: the threads woken, less those kept
/// for the rest, less the long phases running or in front already.
fn room(woken: usize, threads: u32, busy: u32) -> usize {
    (woken.min(threads as usize).min(MOST_IN_FRONT) as u32).saturating_sub(KEPT_FOR_THE_REST).saturating_sub(busy) as usize
}

type OfOne = unsafe extern "system" fn(usize) -> usize;
type Runner = unsafe extern "system" fn(usize, usize, usize) -> u64;

fn title(at: usize) -> usize {
    BASE.load(Relaxed) + at
}

/// Sends the wakes held.
fn send_wakes() {
    let held = WAKES_HELD.swap(0, Relaxed);
    for wake in &WAKES[..held.min(MOST_WAKES)] {
        let event = wake.swap(0, Relaxed);
        if event != 0 {
            // SAFETY: the title's wake, with the event it passed to it.
            unsafe { std::mem::transmute::<usize, OfOne>(title(WAKE))(event) };
        }
    }
}

/// In place of the wake sent with a batch's first phase: held.
unsafe extern "system" fn wake_held(event: usize) -> usize {
    let held = WAKES_HELD.load(Relaxed);
    if !ORDERS.load(Relaxed) || held >= MOST_WAKES {
        // SAFETY: the call this stands for.
        return unsafe { std::mem::transmute::<usize, OfOne>(title(WAKE))(event) };
    }
    WAKES[held].store(event, Relaxed);
    WAKES_HELD.store(held + 1, Relaxed);
    1
}

/// A phase's weight for the order: its mean time if it waits for no other
/// phase, else 0.
///
/// # Safety
/// `task` is a task in the title's queue, or 0.
unsafe fn weight(task: usize) -> u32 {
    if task == 0 {
        return 0;
    }
    // SAFETY: a queued task names its phase first; a phase is 0x20 bytes
    // and more.
    unsafe {
        let phase = (task as *const usize).read();
        if phase == 0 || ((phase + PHASE_WAITS_FOR) as *const usize).read() != 0 {
            return 0;
        }
        let function = ((phase + PHASE_FUNCTION) as *const usize).read().wrapping_sub(BASE.load(Relaxed));
        timed(key(function, ((phase + PHASE_NUMBER) as *const u32).read()))
    }
}

/// The gate a queued phase waits at (0: none).
///
/// # Safety
/// `task` is a task in the title's queue, or 0.
unsafe fn gate_of(task: usize) -> usize {
    if task == 0 {
        return 0;
    }
    // SAFETY: as `weight`.
    unsafe {
        let phase = (task as *const usize).read();
        if phase == 0 { 0 } else { ((phase + PHASE_WAITS_FOR) as *const usize).read() }
    }
}

/// A queued phase's mean time, whether it waits or not.
///
/// # Safety
/// `task` is a task in the title's queue, not 0, that names a phase.
unsafe fn length(task: usize) -> u32 {
    // SAFETY: as `weight`.
    unsafe {
        let phase = (task as *const usize).read();
        let function = ((phase + PHASE_FUNCTION) as *const usize).read().wrapping_sub(BASE.load(Relaxed));
        timed(key(function, ((phase + PHASE_NUMBER) as *const u32).read()))
    }
}

/// A queued phase's weight for the order, the batch read front to back:
/// `weight`, and where `gated`, a phase that waits at a gate an earlier phase
/// of the batch named has its mean time too. The first to name a gate keeps
/// its place (weight 0), so no phase is put before the one that opens its
/// gate; `gates` and `seen` are the gates named so far.
///
/// # Safety
/// `task` is a task in the title's queue, or 0.
unsafe fn weight_at_gates(task: usize, gated: bool, gates: &mut [usize; 16], seen: &mut usize) -> u32 {
    // SAFETY: the caller's.
    let weight = unsafe { weight(task) };
    if weight != 0 || !gated {
        return weight;
    }
    // SAFETY: the caller's.
    let gate = unsafe { gate_of(task) };
    if gate == 0 {
        return 0;
    }
    if gates[..*seen].contains(&gate) {
        // SAFETY: it names a gate, so it names a phase.
        return unsafe { length(task) };
    }
    if *seen < gates.len() {
        gates[*seen] = gate;
        *seen += 1;
    }
    0
}

/// Puts the batch in the queue in order. With the queue's lock held, before
/// any thread is woken for it.
///
/// # Safety
/// The caller holds the title's queue lock.
unsafe fn put_in_order(woken: usize) {
    let ring = title(RING) as *mut usize;
    // SAFETY: the queue's counts and ring, in the image's data, under its
    // lock.
    let (put, taken, held) = unsafe {
        (
            (title(PUT) as *const u32).read_volatile() as usize,
            (title(TAKEN) as *const u32).read_volatile() as usize,
            (title(HELD) as *const u32).read_volatile() as usize,
        )
    };
    if !(2..=LONGEST_BATCH).contains(&held) || (taken + held) % RING_PLACES != put % RING_PLACES {
        return;
    }
    let place = |i: usize| (taken + 1 + i) % RING_PLACES;
    // Up to the mark that ends a batch.
    // SAFETY: places of the ring, as above.
    let count = (0..held).take_while(|&i| unsafe { ring.add(place(i)).read() } != 0).count();
    let mut tasks = [0usize; RING_PLACES];
    let mut weights = [0u32; RING_PLACES];
    let mut kept = [false; RING_PLACES];
    let mut still = [false; MOST_IN_FRONT];
    // The gates named so far in the batch: the first to name one stays.
    let mut gates = [0usize; 16];
    let mut gates_seen = 0;
    for i in 0..count {
        // SAFETY: as above; the task is one the title queued.
        tasks[i] = unsafe { ring.add(place(i)).read() };
        weights[i] = unsafe { weight_at_gates(tasks[i], GATED.load(Relaxed), &mut gates, &mut gates_seen) };
        if let Some(n) = IN_FRONT.iter().position(|f| f.load(Relaxed) == tasks[i]) {
            (kept[i], still[n]) = (true, true);
        }
    }
    // One no longer queued has been taken: it runs, or has run.
    let mut waiting = 0;
    for (front, still) in IN_FRONT.iter().zip(still) {
        if still {
            waiting += 1;
        } else {
            front.store(0, Relaxed);
        }
    }
    let room = room(woken, THREADS.load(Relaxed), LONG_RUNNING.load(Relaxed) + waiting);
    let mut to = [0u8; RING_PLACES];
    let (in_front, _) = order(&weights[..count], &kept[..count], room, &mut to[..count]);
    for &i in &to[..in_front] {
        if !kept[i as usize]
            && let Some(free) = IN_FRONT.iter().find(|f| f.load(Relaxed) == 0)
        {
            free.store(tasks[i as usize], Relaxed);
        }
    }
    if to[..count].iter().enumerate().any(|(at, &from)| at != from as usize) {
        for (at, &from) in to[..count].iter().enumerate() {
            // SAFETY: the same places, each given a task that was in one.
            unsafe { ring.add(place(at)).write(tasks[from as usize]) };
        }
    }
}

/// The six longest phases, by number and function, with their microseconds.
#[cfg(test)]
fn longest() -> [(u32, u32, u32); 6] {
    let mut longest = [(0, 0, 0); 6];
    for (key, micros) in KEYS.iter().zip(&MICROS) {
        let (key, micros) = (key.load(Relaxed), micros.load(Relaxed));
        if key != 0 && micros > longest[5].2 {
            longest[5] = ((key & 0x7FFF_FFFF) as u32, ((key >> 32) & 0x7FFF_FFFF) as u32, micros);
            longest.sort_unstable_by_key(|p| std::cmp::Reverse(p.2));
        }
    }
    longest
}

/// In place of the queue's lock before a batch is ended.
unsafe extern "system" fn lock_and_order(mutex: usize) -> usize {
    // SAFETY: the call this stands for.
    let locked = unsafe { std::mem::transmute::<usize, OfOne>(title(LOCK))(mutex) };
    let woken = WAKES_HELD.load(Relaxed);
    if woken != 0 {
        // SAFETY: the lock was just taken.
        unsafe { put_in_order(woken) };
        if !WAKES_AFTER_UNLOCK.load(Relaxed) {
            send_wakes();
        }
    }
    locked
}

/// In place of the lock's release after it.
unsafe extern "system" fn unlock_and_wake(mutex: usize) -> usize {
    // SAFETY: the call this stands for.
    let unlocked = unsafe { std::mem::transmute::<usize, OfOne>(title(UNLOCK))(mutex) };
    send_wakes();
    unlocked
}

/// In place of a recording thread's call that runs the task it took.
unsafe extern "system" fn run_timed(task: usize, context: usize, other: usize) -> u64 {
    let mut phase_key = 0;
    if task != 0 {
        if let Some(front) = IN_FRONT.iter().find(|f| f.load(Relaxed) == task) {
            let _ = front.compare_exchange(task, 0, Relaxed, Relaxed);
        }
        // SAFETY: the task this thread took from the queue, as `weight`.
        unsafe {
            let phase = (task as *const usize).read();
            if phase != 0 {
                let function = ((phase + PHASE_FUNCTION) as *const usize).read().wrapping_sub(BASE.load(Relaxed));
                phase_key = key(function, ((phase + PHASE_NUMBER) as *const u32).read());
            }
        }
    }
    let long = phase_key != 0 && timed(phase_key) >= LONG_US;
    if long {
        LONG_RUNNING.fetch_add(1, Relaxed);
    }
    let started = Instant::now();
    // SAFETY: the call this stands for, with its arguments.
    let result = unsafe { std::mem::transmute::<usize, Runner>(title(RUN))(task, context, other) };
    if long {
        LONG_RUNNING.fetch_sub(1, Relaxed);
    }
    if phase_key != 0 {
        time(phase_key, started.elapsed().as_micros().min(u128::from(u32::MAX)) as u32);
    }
    result
}

/// After the title's `frame_run_render_phases`: a wake still held goes out.
pub(crate) fn after_phases() {
    if WAKES_HELD.load(Relaxed) != 0 {
        send_wakes();
    }
}

/// The five bytes of a `call` at `site` to `target`, both offsets in one
/// image.
fn call_bytes(site: usize, target: usize) -> [u8; 5] {
    let rel = (target as i64 - (site as i64 + 5)) as i32;
    let r = rel.to_le_bytes();
    [0xE8, r[0], r[1], r[2], r[3]]
}

/// Places the order of the phases, with `threads` recording threads.
///
/// # Safety
/// `base` is the mapped image of the build these places are of, the
/// detour of `frame_run_render_phases` is in, and no title thread runs.
pub(crate) unsafe fn install(base: usize, threads: usize) {
    let asked = asked(std::env::var("MOTHERCORE_PHASE_ORDER").ok().as_deref());
    if asked == Mode::Off {
        tracing::info!("phase order: off (MOTHERCORE_PHASE_ORDER)");
        return;
    }
    BASE.store(base, Relaxed);
    THREADS.store(threads as u32, Relaxed);
    // SAFETY (every call below): a call in the title's code, compared with
    // the call it must be before it is changed; the hook has the signature
    // of what that call named.
    let place = |site: usize, target: usize, hook: usize| unsafe { mothercore_loader::call_site(base + site, &call_bytes(site, target), hook) };
    if let Err(error) = place(RUN_SITE, RUN, run_timed as *const () as usize) {
        tracing::warn!(%error, "phase order: the phases' run was not found; nothing placed");
        return;
    }
    if let Err(error) = place(LOCK_SITE, LOCK, lock_and_order as *const () as usize) {
        tracing::warn!(%error, "phase order: the queue's lock was not found; the phases are timed, not ordered");
        return;
    }
    // From here a wake may be held: the lock's hook sends it.
    if let Err(error) = place(WAKE_SITE, WAKE, wake_held as *const () as usize) {
        tracing::warn!(%error, "phase order: the batch's wake was not found; the phases are timed, not ordered");
        return;
    }
    let after_unlock = UNLOCK_SITES.map(|site| place(site, UNLOCK, unlock_and_wake as *const () as usize).is_ok());
    // One alone sends what is held too, which is only sooner than needed.
    WAKES_AFTER_UNLOCK.store(after_unlock == [true, true], Relaxed);
    ORDERS.store(true, Relaxed);
    let gated = !std::env::var("MOTHERCORE_PHASE_ORDER_GATED").is_ok_and(|v| matches!(v.trim(), "0" | "off"));
    GATED.store(gated, Relaxed);
    tracing::info!("perf: long render phases that wait at a gate start early too (MOTHERCORE_PHASE_ORDER_GATED) on={gated}");
    tracing::info!(
        threads,
        wakes_after_unlock = after_unlock == [true, true],
        "phase order: the longest render phases start first (MOTHERCORE_PHASE_ORDER=0: the title's order)"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ordered(weights: &[u32], kept: &[bool], room: usize) -> (Vec<u8>, usize, usize) {
        let mut to = vec![0u8; weights.len()];
        let (in_front, new) = order(weights, kept, room, &mut to);
        (to, in_front, new)
    }

    #[test]
    fn the_switch_is_on_unless_it_names_something_else() {
        for on in [None, Some(""), Some("1"), Some(" on ")] {
            assert_eq!(asked(on), Mode::Order, "{on:?}");
        }
        for off in ["0", "off", "false", "all", "report"] {
            assert_eq!(asked(Some(off)), Mode::Off, "{off}");
        }
    }

    #[test]
    fn long_phases_go_in_front_longest_first_and_the_rest_keep_their_order() {
        let weights = [300, 9_000, 0, 23_000, 1_199, 1_200, 9_000];
        let none = [false; 7];
        assert_eq!(ordered(&weights, &none, 8), (vec![3, 1, 6, 5, 0, 2, 4], 4, 4));
        // No more than there is room for; the longest have it.
        assert_eq!(ordered(&weights, &none, 2), (vec![3, 1, 0, 2, 4, 5, 6], 2, 2));
        assert_eq!(ordered(&weights, &none, 0), (vec![0, 1, 2, 3, 4, 5, 6], 0, 0));
        // Nothing long: as it stood.
        assert_eq!(ordered(&[10, 0, 1_199], &[false; 3], 8), (vec![0, 1, 2], 0, 0));
        assert_eq!(ordered(&[], &[], 8), (vec![], 0, 0));
    }

    #[test]
    fn a_phase_already_in_front_stays_there_and_takes_no_room() {
        let weights = [300, 9_000, 23_000, 5_000];
        // The one of 5 ms was moved in an earlier batch and is still queued.
        let kept = [false, false, false, true];
        assert_eq!(ordered(&weights, &kept, 1), (vec![2, 3, 0, 1], 2, 1));
        assert_eq!(ordered(&weights, &kept, 0), (vec![3, 0, 1, 2], 1, 0));
        assert_eq!(ordered(&weights, &kept, 8), (vec![2, 1, 3, 0], 3, 2));
    }

    #[test]
    fn every_place_of_a_batch_is_in_its_order_once() {
        let weights: Vec<u32> = (0..LONGEST_BATCH as u32).map(|i| (i * 7919) % 30_000).collect();
        let kept: Vec<bool> = (0..LONGEST_BATCH).map(|i| i % 11 == 0).collect();
        for room in [0, 1, 6, 200] {
            let (mut to, in_front, new) = ordered(&weights, &kept, room);
            assert!(new <= room && new <= in_front);
            assert!(to[..in_front].windows(2).all(|w| weights[w[0] as usize] >= weights[w[1] as usize]));
            assert!(to[in_front..].windows(2).all(|w| w[0] < w[1]));
            to.sort_unstable();
            assert!(to.iter().enumerate().all(|(i, &p)| i == p as usize));
        }
    }

    #[test]
    fn two_threads_are_left_to_the_titles_order() {
        assert_eq!(room(8, 8, 0), 6);
        assert_eq!(room(8, 8, 4), 2);
        assert_eq!(room(8, 8, 7), 0);
        // No more than the threads woken, or the threads there are.
        assert_eq!((room(3, 8, 0), room(16, 6, 0), room(2, 8, 0), room(1, 8, 0)), (1, 4, 0, 0));
    }

    #[test]
    fn a_phases_time_is_a_moving_mean_found_by_its_function_and_number() {
        assert_eq!((mean(0, 4_000), mean(0, 0), mean(8_000, 0), mean(8_000, 16_000)), (4_000, 1, 7_000, 9_000));
        assert_eq!(mean(8_000, u32::MAX), (8_000 * 7 + 50_000) / 8);
        let (a, b) = (key(0x7F00_1000, 1), key(0x7F00_1000, 2));
        assert!(a != b && a != 0 && key(0, 0) != 0);
        assert_eq!(timed(a), 0);
        time(a, 3_000);
        time(a, 11_000);
        time(b, 500);
        assert_eq!((timed(a), timed(b)), (4_000, 500));
        let longest = longest();
        assert!(longest.contains(&(1, 0x7F00_1000, 4_000)) && longest.contains(&(2, 0x7F00_1000, 500)));
    }

    #[test]
    fn a_long_phase_at_a_gate_is_weighed_once_another_has_named_its_gate() {
        // Records as the title queues them: what the phase waits for, its
        // function, and its number in the high half of the fourth word.
        let phase = |gate: usize, function: usize, number: usize| [gate, function, 0, number << 32];
        let (free, opener, long, short, other) = (
            phase(0, 0x7E00_2000, 1),
            phase(0xA000, 0x7E00_2000, 83),
            phase(0xA000, 0x7E00_2000, 25),
            phase(0xA000, 0x7E00_2000, 26),
            phase(0xB000, 0x7E00_2000, 11),
        );
        for (record, micros) in [(&free, 17_000), (&opener, 40), (&long, 9_000), (&short, 300), (&other, 9_500)] {
            time(key(record[PHASE_FUNCTION / 8], (record[3] >> 32) as u32), micros);
        }
        let tasks = [&free, &opener, &long, &short, &other, &long].map(|record| [record.as_ptr() as usize]);
        let weigh = |gated: bool| {
            let (mut gates, mut seen) = ([0usize; 16], 0);
            // SAFETY: each task names a record above, and 0 is allowed.
            let weights: Vec<u32> = std::iter::once(0)
                .chain(tasks.iter().map(|task| task.as_ptr() as usize))
                .map(|task| unsafe { weight_at_gates(task, gated, &mut gates, &mut seen) })
                .collect();
            (weights, seen)
        };
        // The first to name a gate stays where it is, however long; those
        // after it at the same gate have their time.
        assert_eq!(weigh(true), (vec![0, 17_000, 0, 9_000, 300, 0, 9_000], 2));
        // Off: as before, only a phase that waits for nothing is weighed.
        assert_eq!(weigh(false), (vec![0, 17_000, 0, 0, 0, 0, 0], 0));
    }

    #[test]
    fn the_redirected_calls_are_calls_from_their_sites_to_what_they_name() {
        assert_eq!(call_bytes(0x1000, 0x1005), [0xE8, 0, 0, 0, 0]);
        assert_eq!(call_bytes(RUN_SITE, RUN), [0xE8, 0x5C, 0, 0, 0]);
        // Backwards, to the start of the image.
        let wake = call_bytes(WAKE_SITE, WAKE);
        assert_eq!(i32::from_le_bytes([wake[1], wake[2], wake[3], wake[4]]), WAKE as i32 - (WAKE_SITE as i32 + 5));
        // The lock and its releases lie in `frame_run_render_phases`, after its start.
        assert!([LOCK_SITE, UNLOCK_SITES[0], UNLOCK_SITES[1], WAKE_SITE].iter().all(|&site| site > RUN_PHASES && site < RUN_SITE));
    }
}
