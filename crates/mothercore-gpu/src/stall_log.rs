//! `gpu-stall.log`, beside `crashes.log`: stalls with work on the card that
//! the next start is to know of.
//!
//! A run that stops with the card at work often leaves no crash entry: the
//! title's watchdog or the user ends it, or, where Windows never resets a
//! hung GPU (`TdrLevel` 0, `crate::tdr`), the PC is switched off. So an entry
//! is written and flushed when the stall is found, and one that says it
//! ended when frames come back. A file whose last entry is an open one is
//! from a run that did not get over it: the next start turns device-removed
//! data on for one run (`mothercore run`).
//!
//! Entries have the form of `crashes.log`'s: a line `unix time <seconds>,
//! process <id>`, then what happened. Nothing is taken out during a run.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Stalls written in one run at most.
const MOST: u32 = 16;
/// A file over this size is put aside at the start.
const KEPT: u64 = 1 << 20;

struct Log {
    path: Option<PathBuf>,
    /// The stall whose entry is open: the frame it stopped in.
    open: Option<u64>,
    /// The last stall that ended: its entry may still be on its way, from
    /// the thread that asks the device.
    ended: Option<u64>,
    written: u32,
    /// The run ended well: nothing more is written.
    closed: bool,
}

static LOG: Mutex<Log> = Mutex::new(Log::new());

/// Keeps stalls in `file`, before the title starts. A file grown large
/// becomes `gpu-stall.prev.log`.
pub fn stall_log_to(file: PathBuf) {
    put_aside(&file);
    LOG.lock().unwrap_or_else(|e| e.into_inner()).path = Some(file);
}

fn put_aside(file: &Path) {
    if std::fs::metadata(file).is_ok_and(|m| m.len() > KEPT) {
        let _ = std::fs::rename(file, file.with_extension("prev.log"));
    }
}

/// The stall in frame `frame` has work on the card: `text` says what, its
/// first line beginning `GPU stall open`. On disk when this returns.
pub(crate) fn opened(frame: u64, text: &str) {
    LOG.lock().unwrap_or_else(|e| e.into_inner()).opened(frame, text);
}

/// Frames came back `ms` after frame `frame` stopped.
pub(crate) fn ended(frame: u64, ms: u64) {
    LOG.lock().unwrap_or_else(|e| e.into_inner()).ended(frame, &format!("after {ms} ms"));
}

/// The run ends well, with nothing left on the card. Not waited for if the
/// log is being written to: that entry then stays open.
pub(crate) fn run_ended() {
    if let Ok(mut log) = LOG.try_lock() {
        if let Some(frame) = log.open {
            log.ended(frame, "with the run");
        }
        log.closed = true;
    }
}

impl Log {
    const fn new() -> Self {
        Log { path: None, open: None, ended: None, written: 0, closed: false }
    }

    fn opened(&mut self, frame: u64, text: &str) {
        let over = self.ended.is_some_and(|last| frame <= last);
        if self.closed || over || self.open == Some(frame) || self.written >= MOST {
            return;
        }
        if self.append(text, true) {
            self.open = Some(frame);
            self.written += 1;
        }
    }

    fn ended(&mut self, frame: u64, how: &str) {
        self.ended = Some(frame);
        if self.open.take().is_some() {
            self.append(&format!("GPU stall ended {how}"), false);
        }
    }

    /// Whether the entry was written. `flush`: to the disk, since the PC
    /// itself may stop next.
    fn append(&self, text: &str, flush: bool) -> bool {
        use std::io::Write;
        let Some(path) = &self.path else { return false };
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let entry = format!("unix time {now}, process {}\nmothercore: {text}\n\n", std::process::id());
        let written = std::fs::OpenOptions::new().create(true).append(true).open(path).and_then(|mut file| {
            file.write_all(entry.as_bytes())?;
            if flush {
                // (Written all the same if the flush is refused.)
                let _ = file.sync_data();
            }
            Ok(())
        });
        written.is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mothercore-stall-log-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn says(file: &Path) -> Vec<String> {
        std::fs::read_to_string(file)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| l.strip_prefix("mothercore: ").map(str::to_owned))
            .collect()
    }

    #[test]
    fn a_stall_opens_once_and_ends_when_frames_come_back() {
        let dir = folder("ends");
        let file = dir.join("gpu-stall.log");
        let mut log = Log { path: Some(file.clone()), ..Log::new() };
        log.opened(5, "GPU stall open: one");
        log.opened(5, "GPU stall open: one");
        assert_eq!(says(&file), ["GPU stall open: one"]);
        assert!(std::fs::read_to_string(&file).unwrap().starts_with("unix time "));
        log.ended(5, "after 4120 ms");
        // A stall that wrote nothing ends with nothing written.
        log.ended(6, "after 3100 ms");
        assert_eq!(says(&file), ["GPU stall open: one", "GPU stall ended after 4120 ms"]);
        // The entry of a stall that is over comes too late to be written.
        log.opened(6, "GPU stall open: late");
        assert_eq!(says(&file).len(), 2);
        log.opened(7, "GPU stall open: next");
        assert_eq!(says(&file).last().unwrap(), "GPU stall open: next");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_run_writes_so_many_stalls_and_none_after_its_end() {
        let dir = folder("most");
        let file = dir.join("gpu-stall.log");
        let mut log = Log { path: Some(file.clone()), ..Log::new() };
        for frame in 1..=u64::from(MOST) + 4 {
            log.opened(frame, "GPU stall open");
            log.ended(frame, "after 3000 ms");
        }
        assert_eq!(says(&file).len(), 2 * MOST as usize);
        let mut log = Log { path: Some(file.clone()), closed: true, ..Log::new() };
        log.opened(1, "GPU stall open");
        assert_eq!(says(&file).len(), 2 * MOST as usize);
        // With no file named nothing is written, and nothing is open.
        let mut log = Log::new();
        log.opened(1, "GPU stall open");
        assert_eq!(log.open, None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_large_file_is_put_aside() {
        let dir = folder("aside");
        let file = dir.join("gpu-stall.log");
        std::fs::write(&file, "small").unwrap();
        put_aside(&file);
        assert!(file.is_file());
        std::fs::write(&file, vec![b'x'; KEPT as usize + 1]).unwrap();
        put_aside(&file);
        assert!(!file.exists());
        assert!(dir.join("gpu-stall.prev.log").is_file());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
