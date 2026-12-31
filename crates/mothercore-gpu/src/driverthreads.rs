//! The driver's background threads kept off the title's cores
//! (`MOTHERCORE_DRIVER_THREADS`; on, `0` or `off` leaves them free).
//!
//! Ported from CoinTosser (`3d31dabeb2aaff032fe1d8b49998526d51326f27`,
//! `crates/larp-gpu/src/driverthreads.rs`, GPL-3.0).
//!
//! The Direct3D 12 runtime does the driver's background work (shaders
//! compiled again, better, once their pipelines were made) on threads of
//! its own, named "D3D Background Thread 0" to "7" here, at idle priority.
//! After a compilation of the title's pipelines they are busy for minutes.
//! At idle priority they never take a processor the title asks for, but they
//! run beside it: the other hardware thread of a core shares its caches and
//! execution units with the thread that records the title's lists, and where
//! the card waits for those lists the frame is longer by it.
//!
//! The threads are the runtime's, made when there is work for them: looked
//! for by name at the frame-rate lines of the log, among this process's.
//!
//! On since v0.4.3. Measured (2026-12-26, Ryzen 7 5800X3D, RTX 5080, a
//! walk in the city at 2560x1440, v0.4.2, two interleaved rounds): 35.7
//! and 36.4 fps with it against 34.4 and 34.0 without. Sampled the same
//! day, the threads ran the driver's shader compiler for about 30 ms of
//! processor time a frame in bursts through the first minute in the world
//! as Series X, and hardly at all as Series S. Only the driver's threads
//! are moved; with fewer than twelve processors nothing is.

use std::sync::{Mutex, OnceLock};

use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, LocalFree};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetProcessAffinityMask, GetThreadDescription, GetThreadId, GetThreadTimes,
    SetThreadAffinityMask, THREAD_QUERY_INFORMATION, THREAD_SET_INFORMATION,
};

#[link(name = "ntdll", kind = "raw-dylib")]
unsafe extern "system" {
    /// The thread after `thread` (null: the first) of `process`, as a new
    /// handle with `access`; negative behind the last.
    fn NtGetNextThread(
        process: HANDLE,
        thread: HANDLE,
        access: u32,
        attributes: u32,
        flags: u32,
        next: *mut HANDLE,
    ) -> i32;
}

/// What `MOTHERCORE_DRIVER_THREADS` asks for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    /// `0` or `off`: the threads run where Windows puts them.
    Free,
    /// Unset, `1`, `on` or anything else: on the last core.
    Kept,
    /// `ab`: kept and free by turns of two frame-rate lines, for a
    /// measurement in one run.
    Turns,
}

fn mode_of(value: Option<&str>) -> Mode {
    match value.map(str::trim) {
        Some(v) if v == "0" || v.eq_ignore_ascii_case("off") => Mode::Free,
        Some(v) if v.eq_ignore_ascii_case("ab") => Mode::Turns,
        _ => Mode::Kept,
    }
}

/// Of the processors `allowed` (a bit each), the last core's: the highest
/// two, which Windows numbers side by side for the two hardware threads of
/// one core. `None` with fewer than twelve, too few to give a core away.
fn last_core(allowed: usize) -> Option<usize> {
    last_processors(allowed, 2)
}

/// The highest `count` of the processors `allowed`; `None` with fewer than twelve.
pub(crate) fn last_processors(allowed: usize, count: u32) -> Option<usize> {
    if allowed.count_ones() < 12 {
        return None;
    }
    let (mut left, mut last) = (allowed, 0usize);
    for _ in 0..count.min(allowed.count_ones()) {
        let highest = 1usize << (usize::BITS - 1 - left.leading_zeros());
        last |= highest;
        left &= !highest;
    }
    Some(last)
}

/// One of the runtime's threads; its handle stays open for the run.
struct Thread {
    id: u32,
    handle: isize,
    /// The processor time it had taken at the last line, in 100 ns.
    ran: u64,
}

#[derive(Default)]
struct State {
    threads: Vec<Thread>,
    /// Frame-rate lines so far.
    lines: u32,
    kept: bool,
    /// When the last line was.
    last: Option<std::time::Instant>,
    /// The work was seen under way; its end is told once.
    working: bool,
}

/// The processor time of `thread` so far, in 100 ns (0 if unreadable).
fn ran(thread: isize) -> u64 {
    let mut times = [FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 }; 4];
    let [made, gone, kernel, user] = &mut times;
    // SAFETY: an open handle of ours and four places to write to.
    if unsafe { GetThreadTimes(thread as HANDLE, made, gone, kernel, user) } == 0 {
        return 0;
    }
    let whole = |t: &FILETIME| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime);
    whole(kernel) + whole(user)
}

/// Whether `thread` is one of the runtime's background threads, by its name.
fn background(thread: HANDLE) -> bool {
    let mut text: windows_sys::core::PWSTR = std::ptr::null_mut();
    // SAFETY: an open handle; the text is ours to free.
    unsafe {
        if GetThreadDescription(thread, &mut text) < 0 || text.is_null() {
            return false;
        }
        let ours = "D3D Background Thread".encode_utf16().enumerate().all(|(i, c)| {
            // (the first character that differs, the text's end among them, ends the walk)
            *text.add(i) == c
        });
        LocalFree(text.cast());
        ours
    }
}

/// Adds the background threads made since the last look to `threads`.
fn look(threads: &mut Vec<Thread>) -> usize {
    let before = threads.len();
    let mut at: HANDLE = std::ptr::null_mut();
    let mut close = false;
    loop {
        let mut next: HANDLE = std::ptr::null_mut();
        // SAFETY: this process, and the last thread's handle, still open.
        let status = unsafe {
            NtGetNextThread(
                GetCurrentProcess(),
                at,
                THREAD_QUERY_INFORMATION | THREAD_SET_INFORMATION,
                0,
                0,
                &mut next,
            )
        };
        if close {
            // SAFETY: a handle of this walk that no entry keeps.
            unsafe { CloseHandle(at) };
        }
        if status < 0 || next.is_null() {
            break;
        }
        at = next;
        // SAFETY: an open handle.
        let id = unsafe { GetThreadId(at) };
        let keep = background(at) && !threads.iter().any(|t| t.id == id);
        if keep {
            threads.push(Thread { id, handle: at as isize, ran: ran(at as isize) });
        }
        close = !keep;
    }
    threads.len() - before
}

/// At each frame-rate line of the log (about five seconds).
pub(crate) fn line() {
    static MODE: OnceLock<Mode> = OnceLock::new();
    static PLACES: OnceLock<Option<(usize, usize)>> = OnceLock::new();
    static STATE: Mutex<Option<State>> = Mutex::new(None);
    let mode = *MODE.get_or_init(|| mode_of(std::env::var("MOTHERCORE_DRIVER_THREADS").ok().as_deref()));
    if mode == Mode::Free {
        return;
    }
    let places = *PLACES.get_or_init(|| {
        let (mut process, mut system) = (0usize, 0usize);
        // SAFETY: this process and two places to write to.
        let read = unsafe { GetProcessAffinityMask(GetCurrentProcess(), &mut process, &mut system) } != 0;
        let core = if read { last_core(process) } else { None };
        match core {
            Some(core) => tracing::info!(
                "the driver's background threads (MOTHERCORE_DRIVER_THREADS): {} on processors {core:#x} of {process:#x}",
                if mode == Mode::Turns { "by turns kept" } else { "kept" },
            ),
            None => tracing::info!(
                "the driver's background threads (MOTHERCORE_DRIVER_THREADS): left as they are, with {} processors",
                process.count_ones(),
            ),
        }
        core.map(|core| (process, core))
    });
    let Some((all, core)) = places else { return };
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let state = state.get_or_insert_with(|| State { kept: true, ..State::default() });
    let now = std::time::Instant::now();
    let passed = state.last.replace(now).map_or(0.0, |last| (now - last).as_secs_f64());
    let mut taken = 0u64;
    for t in &mut state.threads {
        let so_far = ran(t.handle);
        taken += so_far.saturating_sub(t.ran);
        t.ran = so_far;
    }
    let busy = if passed > 0.0 { taken as f64 / 1e7 / passed } else { 0.0 };
    let was = state.kept;
    let new = look(&mut state.threads);
    state.lines = state.lines.wrapping_add(1);
    if mode == Mode::Turns && state.lines.is_multiple_of(2) {
        state.kept = !state.kept;
    }
    if new > 0 || state.kept != was {
        let mask = if state.kept { core } else { all };
        for t in &state.threads {
            // SAFETY: an open handle with the right to set this.
            unsafe { SetThreadAffinityMask(t.handle as HANDLE, mask) };
        }
    }
    let way = |kept: bool| if kept { "on the last core" } else { "free" };
    if mode == Mode::Turns {
        tracing::info!(
            "the driver's background threads (MOTHERCORE_DRIVER_THREADS=ab): {} over the line above, {} from now; {} of them, \
             {busy:.2} processors busy with them",
            way(was),
            way(state.kept),
            state.threads.len(),
        );
    } else if new > 0 {
        tracing::info!("the driver's background threads: {} found, {}", state.threads.len(), way(state.kept));
    } else if busy > 0.5 && !state.working {
        state.working = true;
        tracing::info!("the driver's background work is under way: {busy:.1} processors busy with it");
    } else if busy < 0.02 && state.working && passed > 0.0 {
        state.working = false;
        tracing::info!("the driver's background work has ended");
    }
}

#[cfg(test)]
mod tests {
    use super::{Mode, background, last_core, look, mode_of};

    #[test]
    fn the_switch_is_on_unless_it_says_off() {
        for (value, mode) in [
            (None, Mode::Kept),
            (Some(""), Mode::Kept),
            (Some("0"), Mode::Free),
            (Some(" Off "), Mode::Free),
            (Some("1"), Mode::Kept),
            (Some(" On "), Mode::Kept),
            (Some("ab"), Mode::Turns),
            (Some("AB\r\n"), Mode::Turns),
        ] {
            assert_eq!(mode_of(value), mode, "{value:?}");
        }
    }

    #[test]
    fn the_last_core_is_the_highest_two_processors_allowed() {
        assert_eq!(last_core(0xFFFF), Some(0xC000));
        assert_eq!(super::last_processors(0xFFFF, 4), Some(0xF000));
        assert_eq!(super::last_processors(0x07FF, 4), None);
        assert_eq!(last_core(0x0FFF), Some(0x0C00));
        assert_eq!(last_core(0xFFFF_FFFF), Some(0xC000_0000));
        assert_eq!(last_core(usize::MAX), Some(0b11 << (usize::BITS - 2)));
        // A gap below the highest: still the highest two.
        assert_eq!(last_core(0b1011_1111_1111_1111), Some(0b1010_0000_0000_0000));
        // Too few to give a core away.
        assert_eq!(last_core(0x07FF), None);
        assert_eq!(last_core(0xFF), None);
        assert_eq!(last_core(0), None);
    }

    #[test]
    fn finds_threads_by_their_name_once_each() {
        use std::sync::mpsc::channel;
        use windows_sys::Win32::System::Threading::{GetCurrentThread, GetCurrentThreadId, SetThreadDescription};

        let (named, ready) = channel();
        let mut hold = Vec::new();
        let mut made = Vec::new();
        for name in ["D3D Background Thread 0", "D3D Background Thread 1", "D3D Background", "mothercore-relay"] {
            let (go, wait) = channel::<()>();
            let named = named.clone();
            hold.push(go);
            made.push(std::thread::spawn(move || {
                let text: Vec<u16> = name.encode_utf16().chain([0]).collect();
                // SAFETY: this thread and a text that ends in zero.
                unsafe { SetThreadDescription(GetCurrentThread(), text.as_ptr()) };
                // SAFETY: this thread's id and pseudo-handle.
                named.send(unsafe { (GetCurrentThreadId(), background(GetCurrentThread())) }).unwrap();
                let _ = wait.recv();
            }));
        }
        let answers: Vec<(u32, bool)> = (0..4).map(|_| ready.recv().unwrap()).collect();
        assert_eq!(answers.iter().filter(|a| a.1).count(), 2);

        // (Devices of other tests have such threads too: only ours are told.)
        let mut threads = Vec::new();
        for again in [false, true] {
            look(&mut threads);
            for &(id, ours) in &answers {
                let found = threads.iter().filter(|t| t.id == id).count();
                assert_eq!(found, usize::from(ours), "thread {id}, looked again: {again}");
            }
        }
        drop(hold);
        for t in made {
            t.join().unwrap();
        }
    }
}
