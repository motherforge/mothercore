//! Under Wine/Proton, adds a RADV entry for `mothercore.exe` to the user's
//! `~/.drirc` that turns on RADV's transfer (DMA) queue for D3D12 copy queues.
//!
//! RADV keeps its DMA engine hidden unless asked, so vkd3d-proton records
//! D3D12 copy-queue work on a compute queue instead. The layer copies a lot
//! to the card through that queue. With `radv_enable_transfer_queue` on,
//! Mesa uses the copy engine.
//!
//! Mesa reads its per-application options from `$HOME/.drirc` on Linux and
//! never from the Windows environment of the game process. The file is the
//! user's: it is kept as written, with our `<device driver="radv">` section
//! added before the closing `</driconf>` when the file does not name
//! `mothercore.exe` yet. A file without `</driconf>` is left alone.
//! `MOTHERCORE_NO_DRIRC=1` (or `MOTHERCORE_RADV_TRANSFER_QUEUE=0`) turns this
//! off. Other drivers (NVIDIA, Intel) ignore a `radv` device section.

use std::path::{Path, PathBuf};

const EXE: &str = "mothercore.exe";

/// The entry, written with the indentation of a top-level `<driconf>`.
const ENTRY: &str = "    <!-- Added by Mothercore: RADV's transfer (DMA) queue for D3D12 copy queues.
         Delete this <device> section to undo it (Mothercore adds it again at the
         next start; set MOTHERCORE_NO_DRIRC=1 to stop that). -->
    <device driver=\"radv\">
        <application name=\"Mothercore\" executable=\"mothercore.exe\">
            <option name=\"radv_enable_transfer_queue\" value=\"true\" />
        </application>
    </device>
";

/// What became of the entry.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The file was written (made, or the entry added to it).
    Wrote(PathBuf),
    /// The file names `mothercore.exe` already.
    Present(PathBuf),
    /// Left alone, and why.
    Skipped(String),
}

impl Outcome {
    /// One line for the log.
    pub fn line(&self) -> String {
        match self {
            Outcome::Wrote(path) => format!(
                "Wine/Proton: enabled RADV's transfer queue for {EXE} in {} (faster copies to the card on AMD; MOTHERCORE_NO_DRIRC=1 turns this off)",
                path.display()
            ),
            Outcome::Present(path) => format!(
                "Wine/Proton: {} already has an entry for {EXE} (left as it is)",
                path.display()
            ),
            Outcome::Skipped(why) => format!("Wine/Proton: RADV's transfer queue not set up: {why}"),
        }
    }
}

/// The file with our entry added, from what it holds now (`None`: no file).
/// `Ok(None)` when it names `mothercore.exe` already.
pub fn merged(existing: Option<&str>) -> Result<Option<String>, &'static str> {
    let Some(text) = existing.filter(|t| !t.trim().is_empty()) else {
        return Ok(Some(format!("<?xml version=\"1.0\"?>\n<driconf>\n{ENTRY}</driconf>\n")));
    };
    if text.to_ascii_lowercase().contains(EXE) {
        return Ok(None);
    }
    let Some(end) = text.rfind("</driconf>") else {
        return Err("it has no closing </driconf>");
    };
    let mut out = String::with_capacity(text.len() + ENTRY.len() + 1);
    out.push_str(&text[..end]);
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(ENTRY);
    out.push_str(&text[end..]);
    Ok(Some(out))
}

/// The Linux home folder as a Windows path: `WINEHOMEDIR`, else `HOME` on
/// the `Z:` drive.
fn linux_home() -> Option<PathBuf> {
    if let Ok(win_home) = std::env::var("WINEHOMEDIR") {
        let win_home = win_home.strip_prefix(r"\??\").unwrap_or(&win_home);
        if !win_home.is_empty() {
            return Some(PathBuf::from(win_home));
        }
    }
    let home = std::env::var("HOME").ok().filter(|h| h.starts_with('/'))?;
    Some(PathBuf::from(format!("Z:{}", home.replace('/', "\\"))))
}

fn disabled() -> bool {
    let off = |v: &str| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no");
    std::env::var("MOTHERCORE_NO_DRIRC").is_ok_and(|v| v.trim() == "1")
        || std::env::var("MOTHERCORE_RADV_TRANSFER_QUEUE").is_ok_and(|v| off(&v))
}

/// Adds the entry where it is missing. Call under Wine only.
pub(crate) fn ensure() -> Outcome {
    if disabled() {
        return Outcome::Skipped("disabled by MOTHERCORE_NO_DRIRC or MOTHERCORE_RADV_TRANSFER_QUEUE".into());
    }
    let Some(home) = linux_home() else {
        return Outcome::Skipped("the Linux home folder is not known (no WINEHOMEDIR or HOME)".into());
    };
    if !home.is_dir() {
        return Outcome::Skipped(format!("{} cannot be reached", home.display()));
    }
    ensure_in(&home.join(".drirc"))
}

fn ensure_in(file: &Path) -> Outcome {
    let existing = match std::fs::read_to_string(file) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Outcome::Skipped(format!("{} cannot be read ({e})", file.display())),
    };
    let text = match merged(existing.as_deref()) {
        Ok(Some(text)) => text,
        Ok(None) => return Outcome::Present(file.to_path_buf()),
        Err(why) => return Outcome::Skipped(format!("{} left alone: {why}", file.display())),
    };
    let tmp = file.with_extension("mothercore-tmp");
    match std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, file)) {
        Ok(()) => Outcome::Wrote(file.to_path_buf()),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Outcome::Skipped(format!("{} cannot be written ({e})", file.display()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_file_has_the_radv_entry() {
        let text = merged(None).unwrap().unwrap();
        assert!(text.starts_with("<?xml"));
        assert!(text.contains("executable=\"mothercore.exe\""));
        assert!(text.contains("radv_enable_transfer_queue"));
        assert!(text.trim_end().ends_with("</driconf>"));
        assert_eq!(merged(Some(" \n")).unwrap().unwrap(), text);
    }

    #[test]
    fn the_users_entries_stay_and_ours_is_added_once() {
        let mine = "<driconf>\n  <device driver=\"radv\">\n    <application name=\"X\" executable=\"x.exe\">\n      <option name=\"radv_zero_vram\" value=\"true\" />\n    </application>\n  </device>\n</driconf>\n";
        let text = merged(Some(mine)).unwrap().unwrap();
        assert!(text.starts_with(&mine[..mine.rfind("</driconf>").unwrap()]));
        assert!(text.contains("executable=\"x.exe\""));
        assert!(text.contains("executable=\"mothercore.exe\""));
        assert!(text.trim_end().ends_with("</driconf>"));
        assert_eq!(text.matches("</driconf>").count(), 1);
        assert_eq!(merged(Some(&text)), Ok(None));
    }

    #[test]
    fn an_existing_mothercore_entry_and_odd_files_are_left_alone() {
        let off = "<driconf><device driver=\"radv\"><application name=\"M\" executable=\"Mothercore.exe\"><option name=\"radv_enable_transfer_queue\" value=\"false\" /></application></device></driconf>";
        assert_eq!(merged(Some(off)), Ok(None));
        assert!(merged(Some("not xml at all")).is_err());
    }

    #[test]
    fn writing_replaces_atomically_and_is_idempotent() {
        let dir = std::env::temp_dir().join(format!("mothercore-drirc-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(".drirc");
        let _ = std::fs::remove_file(&file);
        assert_eq!(ensure_in(&file), Outcome::Wrote(file.clone()));
        assert_eq!(ensure_in(&file), Outcome::Present(file.clone()));
        assert!(!file.with_extension("mothercore-tmp").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
