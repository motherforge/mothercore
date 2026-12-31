//! The walk's helper: a thread of ours that looks at blocks of a walk
//! while the walk's thread commits them in order
//! (`mothercore-rt-gather`, `handover`). Parked between walks; woken at
//! a walk's begin; inside a walk only between the board's open and its
//! close. A helper never asks the title what answers by the thread's
//! kind: the strands' fade is worked out for the walk thread's kind,
//! which comes with the job; what is left makes the record's look void,
//! and the walk's thread makes it again at the record's turn. Nothing of
//! a helper's own thread storage is written.
//!
//! It runs at the ordinary priority, below every thread of the title's
//! frame: where no processor is free it does not run, and the walk is the
//! walk alone. Only while the walk's thread sleeps for it at the walk's
//! end does it stand above them, for a few records.

use std::cell::UnsafeCell;
use std::os::windows::io::AsRawHandle;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use mothercore_rt_gather::handover::Board;
use mothercore_rt_gather::head::Head;
use mothercore_rt_gather::mem::Process;
use mothercore_rt_gather::title::Elsewhere;
use mothercore_rt_gather::walk::{Looks, look_block_while};
use mothercore_rt_gather::world::World;
use windows_sys::Win32::System::Threading::{SetThreadPriority, THREAD_PRIORITY_NORMAL, THREAD_PRIORITY_TIME_CRITICAL};

use super::places::Places;
use super::{Asked, BLOCK};

/// The fewest processors with which a walk takes the helper: some sixteen
/// threads of the title's frame want one.
pub(super) const PROCESSORS: usize = 12;
/// Walks that can have the helper at the same time: the title walks its
/// scenes on more than one thread.
const DESKS: usize = 2;
/// The blocks a board holds: scenes of up to this many blocks of
/// records take the helper.
const ROOM: usize = 256;
/// How long the close waits for a helper inside before it says so: a
/// block's look is some tens of microseconds.
const PATIENCE: Duration = Duration::from_secs(2);

/// Whether the walks take the helper on this processor, set by `install`.
static TAKEN: AtomicBool = AtomicBool::new(false);

pub(super) fn take(taken: bool) {
    TAKEN.store(taken, Ordering::Relaxed);
}

pub(super) fn taken() -> bool {
    TAKEN.load(Ordering::Relaxed)
}

/// What a helper needs of the walk it is inside.
#[derive(Clone, Copy)]
struct Job {
    scene: u64,
    world: World,
    head: Head,
    /// The walk's end: no record from here on is read.
    end: u32,
    /// The walk thread's MXCSR.
    mxcsr: u32,
    /// The walk thread's kind in the title's storage.
    kind: u32,
}

/// One walk's board, held by one walk at a time.
struct Desk {
    held: AtomicBool,
    board: Board<Looks>,
    job: UnsafeCell<Option<Job>>,
}

// SAFETY: the job is written by the walk that holds the desk, while its
// board is closed and no helper is inside; helpers read it only inside.
unsafe impl Sync for Desk {}

fn mxcsr() -> u32 {
    let mut value = 0u32;
    // SAFETY: stores the register in the local.
    unsafe { std::arch::asm!("stmxcsr [{}]", in(reg) &raw mut value, options(nostack, preserves_flags)) };
    value
}

fn set_mxcsr(value: u32) {
    // SAFETY: loads the register from the local; the value was read
    // from the same register on the walk's thread.
    unsafe { std::arch::asm!("ldmxcsr [{}]", in(reg) &raw const value, options(nostack, preserves_flags, readonly)) };
}

fn desks() -> &'static [Desk; DESKS] {
    static DESK: OnceLock<[Desk; DESKS]> = OnceLock::new();
    DESK.get_or_init(|| std::array::from_fn(|_| Desk { held: AtomicBool::new(false), board: Board::new(ROOM, 1, Looks::default), job: UnsafeCell::new(None) }))
}

/// The helper, made at the first walk that takes one; it lives as long as
/// the process. `None`: it could not be made, or it has ended (a panic in a
/// look), and the walks go without.
fn helper(places: &'static Places) -> Option<&'static JoinHandle<()>> {
    static HELPER: OnceLock<Option<JoinHandle<()>>> = OnceLock::new();
    HELPER
        .get_or_init(|| {
            let desks = desks();
            std::thread::Builder::new()
                .name("mothercore-rt-gather".into())
                .spawn(move || run(desks, places))
                .inspect_err(|error| tracing::warn!(%error, "ray-tracing instances: no helper; the walks go without"))
                .ok()
        })
        .as_ref()
        .filter(|helper| !helper.is_finished())
}

/// Leaves the board however the helper's look ends.
struct Inside<'a>(&'a Board<Looks>);

impl Drop for Inside<'_> {
    fn drop(&mut self) {
        self.0.leave(0);
    }
}

/// The helper's life.
fn run(desks: &'static [Desk; DESKS], places: &'static Places) {
    // SAFETY: a helper reads the title's memory only inside a walk,
    // where the walk's thread reads the same.
    let m = unsafe { Process::new() };
    let asked = Asked(places);
    loop {
        let mut looked = 0;
        for desk in desks {
            if !desk.board.enter(0) {
                continue;
            }
            let _inside = Inside(&desk.board);
            // SAFETY: inside the walk: the job is the walk's and is not
            // written again until this helper has left.
            if let Some(job) = unsafe { *desk.job.get() } {
                set_mxcsr(job.mxcsr);
                let title = Elsewhere::new(&asked, job.kind);
                looked += desk.board.help(|k, rows, hold| {
                    rows.clear();
                    rows.afar = true;
                    let from = k as u32 * BLOCK;
                    look_block_while(&m, &title, &job.world, &job.head, job.scene, from, job.end.min(from + BLOCK), rows, || hold.on());
                });
            }
        }
        if looked == 0 {
            std::thread::park();
        }
    }
}

/// A walk with the helper, from the board's open to its close.
pub(super) struct Helped {
    helper: &'static JoinHandle<()>,
    desk: &'static Desk,
}

/// Whether a walk of so many blocks has a board and work for a helper.
fn fits(blocks: usize) -> bool {
    (2..=ROOM).contains(&blocks)
}

/// The walk's thread, before its first block: the helper for a walk of
/// `end` records, `None` when it runs without.
pub(super) fn open(places: &'static Places, scene: u64, world: World, head: Head, end: u32) -> Option<Helped> {
    let blocks = end.div_ceil(BLOCK) as usize;
    if !fits(blocks) {
        return None;
    }
    let kind = places.thread_kind()?;
    let helper = helper(places)?;
    let desk = desks().iter().find(|desk| desk.held.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst).is_ok())?;
    // SAFETY: the desk is this walk's and its board is closed: no
    // helper is inside.
    unsafe { *desk.job.get() = Some(Job { scene, world, head, end, mxcsr: mxcsr(), kind }) };
    desk.board.open(blocks);
    helper.thread().unpark();
    Some(Helped { helper, desk })
}

/// The walk's thread sleeps for `helper` (`up`), or has it out again. The
/// title's threads wait for a processor by the dozen, many at the priority
/// of the walk's own thread: behind them the helper would wait for turns
/// of a time slice. So for the few records it still looks at it stands
/// above them all, and then goes back.
fn lift(helper: &JoinHandle<()>, up: bool) {
    let to = if up { THREAD_PRIORITY_TIME_CRITICAL } else { THREAD_PRIORITY_NORMAL };
    // SAFETY: the live handle of a thread of ours.
    unsafe { SetThreadPriority(helper.as_raw_handle(), to) };
}

impl Helped {
    /// The rows of block `k` for the commit, the blocks before it
    /// fetched: `own` when the walk's thread looked into its own.
    pub(super) fn fetch<'a>(&mut self, k: usize, own: &'a mut Looks, look: impl FnMut(usize, &mut Looks)) -> &'a Looks {
        let desk: &'static Desk = self.desk;
        desk.board.fetch(k, own, look).0
    }

    /// The walk's end: no helper is inside when this returns.
    pub(super) fn close(self) {
        // What the helper reads is the title's for the walk's time and no
        // longer: the walk cannot end with it inside, however long it takes.
        while self.desk.board.close_within(PATIENCE, |_, up| lift(self.helper, up)).is_err() {
            tracing::warn!("ray-tracing instances: the helper is still inside a walk that is over");
        }
        self.desk.held.store(false, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_walk_of_one_block_or_of_more_than_the_board_has_goes_without() {
        assert_eq!([0, 1, 2, ROOM, ROOM + 1].map(fits), [false, false, true, true, false]);
    }

    #[test]
    fn a_helper_stands_above_the_title_only_while_it_is_slept_for() {
        use windows_sys::Win32::System::Threading::GetThreadPriority;
        let (send, wait) = std::sync::mpsc::channel::<()>();
        let helper = std::thread::spawn(move || wait.recv().unwrap_or(()));
        // SAFETY: the live handle of the thread just made.
        let of = |helper: &JoinHandle<()>| unsafe { GetThreadPriority(helper.as_raw_handle()) };
        lift(&helper, true);
        assert_eq!(of(&helper), THREAD_PRIORITY_TIME_CRITICAL);
        lift(&helper, false);
        assert_eq!(of(&helper), THREAD_PRIORITY_NORMAL);
        drop(send);
        helper.join().unwrap();
    }
}
