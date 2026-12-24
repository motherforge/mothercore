//! When each submission was sent to the card, readable with no lock.
//!
//! A submission is noted just before its lists go to the host queue and
//! again when the driver has returned from the send ([`Notes::sending`],
//! [`Notes::sent`]): about nine atomic stores and two reads of the clock.
//! A thread that finds the title stopped reads what the card still has
//! ([`Notes::in_flight`]) while other threads may hold every lock of ours
//! inside a driver call, and says it ahead of asking the device whether it
//! was removed: the driver can hold that question for most of 30 s.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// A submission as it was sent. `number` is 0 while the other fields change
/// hands, so a reader that sees the same number before and after has the
/// fields of that submission.
struct Note {
    number: AtomicU64,
    /// Host queue in the high half, lists in the low half.
    place: AtomicU64,
    /// When the send began, and when the driver returned from it (0: it has
    /// the call still), as `crate::host::now_us` gives it, 1 at least.
    begun: AtomicU64,
    sent: AtomicU64,
    fence: AtomicU64,
}

/// The last `N` submissions' notes. Written under the submission lock.
pub(crate) struct Notes<const N: usize>([Note; N]);

/// The process's notes: more than the submissions sent ahead at most.
pub(crate) static NOTES: Notes<512> = Notes::new();

/// A submission read back from its note.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Flying {
    pub(crate) number: u64,
    pub(crate) queue: usize,
    pub(crate) lists: usize,
    begun: u64,
    sent: u64,
    fence: u64,
}

impl Flying {
    /// The time since the send returned, or began if it has not returned.
    pub(crate) fn age(&self, now: u64) -> Duration {
        let from = if self.sent == 0 { self.begun } else { self.sent };
        Duration::from_micros(now.saturating_sub(from))
    }
}

impl<const N: usize> Notes<N> {
    pub(crate) const fn new() -> Self {
        Notes(
            [const {
                Note {
                    number: AtomicU64::new(0),
                    place: AtomicU64::new(0),
                    begun: AtomicU64::new(0),
                    sent: AtomicU64::new(0),
                    fence: AtomicU64::new(0),
                }
            }; N],
        )
    }

    /// Submission `number`, of `lists` lists, is about to go to `queue`.
    pub(crate) fn sending(&self, number: u64, queue: usize, lists: usize, now: u64) {
        let n = &self.0[number as usize % N];
        n.number.swap(0, Ordering::AcqRel);
        n.place.store((queue as u64) << 32 | (lists as u64 & 0xffff_ffff), Ordering::Release);
        n.begun.store(now.max(1), Ordering::Release);
        n.sent.store(0, Ordering::Release);
        n.fence.store(0, Ordering::Release);
        n.number.store(number, Ordering::Release);
    }

    /// The driver returned from the send of submission `number`, with
    /// `fence` signalled behind it.
    pub(crate) fn sent(&self, number: u64, fence: u64, now: u64) {
        let n = &self.0[number as usize % N];
        n.fence.store(fence, Ordering::Release);
        n.sent.store(now.max(1), Ordering::Release);
    }

    /// Submission `number`'s note, unless another has its place by now or it
    /// was not sent yet.
    pub(crate) fn read(&self, number: u64) -> Option<Flying> {
        let n = &self.0[number as usize % N];
        if number == 0 || n.number.load(Ordering::Acquire) != number {
            return None;
        }
        let place = n.place.load(Ordering::Acquire);
        let flying = Flying {
            number,
            queue: (place >> 32) as usize,
            lists: (place & 0xffff_ffff) as usize,
            begun: n.begun.load(Ordering::Acquire),
            sent: n.sent.load(Ordering::Acquire),
            fence: n.fence.load(Ordering::Acquire),
        };
        (n.number.load(Ordering::Acquire) == number).then_some(flying)
    }

    /// The submissions after `finished` up to `started` that went to the
    /// card, oldest first.
    pub(crate) fn in_flight(&self, finished: u64, started: u64) -> Vec<Flying> {
        let first = (finished + 1).max((started + 1).saturating_sub(N as u64));
        (first..=started).filter_map(|number| self.read(number)).collect()
    }
}

/// A send this old with no frame begun is work the title may be stopped on;
/// a younger one is a title that loads and still sends.
const STUCK_AFTER: Duration = Duration::from_secs(1);

/// Whether the oldest of `flying` has been out for long ([`STUCK_AFTER`]).
pub(crate) fn stuck(flying: &[Flying], now: u64) -> bool {
    flying.iter().any(|f| f.age(now) >= STUCK_AFTER)
}

/// `flying` (oldest first) in a line for the log: how many, and the oldest
/// of each host queue, which the card is most likely in. The times count
/// from the send, so they hold the wait in the queue too. `None` with none.
pub(crate) fn line(flying: &[Flying], now: u64) -> Option<String> {
    use std::fmt::Write;
    if flying.is_empty() {
        return None;
    }
    let lists: usize = flying.iter().map(|f| f.lists).sum();
    let mut text = format!("GPU work in flight: {} submissions, {lists} lists", flying.len());
    for queue in [crate::queues::GRAPHICS, crate::queues::COMPUTE] {
        let name = crate::queues::name(queue);
        let _ = match flying.iter().find(|f| f.queue == queue) {
            None => write!(text, "; {name}: none"),
            Some(f) if f.sent == 0 => write!(
                text,
                "; {name}: oldest {} ({} lists), the driver has not returned from the send for {} ms",
                f.number,
                f.lists,
                f.age(now).as_millis()
            ),
            Some(f) => write!(
                text,
                "; {name}: oldest {} ({} lists, fence {}) sent {:.1} s ago",
                f.number,
                f.lists,
                f.fence,
                f.age(now).as_secs_f64()
            ),
        };
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::queues::{COMPUTE, GRAPHICS};

    #[test]
    fn a_note_keeps_what_was_sent() {
        let notes = Notes::<4>::new();
        assert_eq!(notes.read(0), None);
        assert_eq!(notes.read(7), None, "never sent");
        notes.sending(7, COMPUTE, 24, 1_000);
        notes.sent(7, 812, 1_500);
        let f = notes.read(7).expect("the note");
        assert_eq!((f.number, f.queue, f.lists, f.fence), (7, COMPUTE, 24, 812));
        assert_eq!(f.age(2_500), Duration::from_micros(1_000), "from the send's return");
    }

    #[test]
    fn a_place_taken_again_is_not_read_as_the_old_submission() {
        let notes = Notes::<4>::new();
        notes.sending(3, GRAPHICS, 5, 10);
        notes.sent(3, 1, 20);
        notes.sending(7, GRAPHICS, 6, 30);
        assert_eq!(notes.read(3), None);
        assert_eq!(notes.read(7).map(|f| (f.lists, f.sent, f.fence)), Some((6, 0, 0)), "nothing of the old one left");
    }

    #[test]
    fn only_submissions_sent_and_not_finished_are_in_flight() {
        let notes = Notes::<4>::new();
        for number in 1..=6 {
            notes.sending(number, GRAPHICS, 1, number);
            notes.sent(number, number, number);
        }
        let numbers = |finished, started| -> Vec<u64> {
            notes.in_flight(finished, started).iter().map(|f| f.number).collect()
        };
        assert_eq!(numbers(4, 6), [5, 6]);
        assert_eq!(numbers(6, 6), [0u64; 0]);
        // Submission 7 has its number and is being prepared.
        assert_eq!(numbers(5, 7), [6]);
        // More open than there are notes: the newest, each once.
        assert_eq!(numbers(0, 6), [3, 4, 5, 6]);
    }

    #[test]
    fn the_line_names_the_oldest_of_each_queue() {
        let notes = Notes::<16>::new();
        assert_eq!(line(&notes.in_flight(0, 0), 0), None);
        notes.sending(9, GRAPHICS, 24, 1_000_000);
        notes.sent(9, 812, 1_000_000);
        notes.sending(10, GRAPHICS, 2, 2_000_000);
        notes.sent(10, 813, 2_000_000);
        assert_eq!(
            line(&notes.in_flight(8, 10), 6_300_000).unwrap(),
            "GPU work in flight: 2 submissions, 26 lists; graphics: oldest 9 (24 lists, fence 812) sent 5.3 s ago; compute: none"
        );
        // The driver still has the call: its fence is not known.
        notes.sending(11, COMPUTE, 3, 3_000_000);
        let text = line(&notes.in_flight(8, 11), 6_100_000).unwrap();
        assert!(
            text.ends_with("compute: oldest 11 (3 lists), the driver has not returned from the send for 3100 ms"),
            "{text}"
        );
    }

    #[test]
    fn work_sent_just_now_is_not_what_stops_the_title() {
        let notes = Notes::<4>::new();
        notes.sending(1, GRAPHICS, 1, 5_000_000);
        assert!(!stuck(&notes.in_flight(0, 1), 5_900_000));
        assert!(stuck(&notes.in_flight(0, 1), 6_000_000), "a send that does not return counts too");
        assert!(!stuck(&[], 6_000_000));
    }
}
