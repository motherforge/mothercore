//! Our walk in the title's place: a block of records is looked at (by this
//! thread or by the helper) and at once committed here, in the title's
//! order.

use std::cell::RefCell;

use mothercore_rt_gather::commit::Walk;
use mothercore_rt_gather::head::head;
use mothercore_rt_gather::mem::Process;
use mothercore_rt_gather::walk::{Looks, end, look, look_block, records};

use super::hand::Hand;
use super::places::Places;
use super::{AT, Asked, BLOCK, WALK, WalkFn, helpers, kept};

thread_local! {
    /// This thread's looks, kept between walks.
    static LOOKS: RefCell<Looks> = RefCell::new(Looks::default());
}

/// In place of the title's walk of the scene at `scene`, which answers
/// nothing.
pub(super) extern "system" fn walk(scene: usize, b: usize, c: usize, d: usize) -> usize {
    let Some(places) = AT.get() else {
        // SAFETY: the title's walk, set by `install`.
        let title: WalkFn = unsafe { kept(&WALK) };
        return title(scene, b, c, d);
    };
    run(places, scene, helpers::taken());
    0
}

/// Our walk of the scene at `scene`, on the thread and at the place of the
/// title's; `help`: with the helper, when it is free and the scene has
/// blocks for it.
fn run(places: &'static Places, scene: usize, help: bool) {
    // SAFETY: the walk reads and writes what the title's walk does, on the
    // thread that was about to run it.
    let (m, mut hand) = unsafe { (Process::new(), Hand::new(places)) };
    let s = scene as u64;
    LOOKS.with_borrow_mut(|looks| {
        let (world, asked) = (places.world(&m), Asked(places));
        let seen = head(&m, &asked, &world, s);
        let again = |hand: &Hand, record: u64, fresh: &mut Looks| look(hand, &asked, &world, &seen, s, record, fresh);
        let size = records(&m, s);
        // With a helper the walk's end is found first, and only the blocks
        // before it are handed out.
        let last = if help { end(&m, s, size) } else { size };
        let mut helper = if help { helpers::open(places, s, world, seen, last) } else { None };
        let mut walk = Walk::begin(&mut hand, &world, s);
        let mut from = 0;
        loop {
            let (k, to) = ((from / BLOCK) as usize, last.min(from + BLOCK));
            let (rows, on): (&Looks, bool) = match &mut helper {
                Some(helper) => {
                    let rows = helper.fetch(k, looks, |k, rows| {
                        rows.clear();
                        let from = k as u32 * BLOCK;
                        look_block(&m, &asked, &world, &seen, s, from, last.min(from + BLOCK), rows);
                    });
                    (rows, true)
                }
                None => {
                    looks.clear();
                    let on = look_block(&m, &asked, &world, &seen, s, from, to, looks);
                    (&*looks, on)
                }
            };
            walk.block(&mut hand, &asked, &world, s, rows, again);
            if !on || to >= last {
                break;
            }
            from = to;
        }
        if let Some(helper) = helper {
            helper.close();
        }
        Walk::end(&mut hand, &world, s);
    });
}
