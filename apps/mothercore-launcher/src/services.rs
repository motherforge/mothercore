//! The launcher's other services: the last crash and its report on GitHub, the logs' zip, the
//! saves of a Mothercore folder beside this one, the shader cache, NVIDIA's shader heap.

use std::path::{Path, PathBuf};

use crate::paths::{Layer, Root};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// The newest crash `crashes.log` holds (`unix time <n>, process <pid>` and the next line), if
/// it is under three days old.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Crash {
    pub when: i64,
    pub what: String,
}

pub fn last_crash(layer: Option<&Layer>) -> Option<Crash> {
    let data = layer?.home.join("data");
    let mut best: Option<Crash> = None;
    for title in std::fs::read_dir(&data).ok()?.flatten() {
        let Ok(text) = std::fs::read_to_string(title.path().join("crashes.log")) else { continue };
        if let Some(c) = newest_in(&text)
            && best.as_ref().is_none_or(|b| c.when > b.when)
        {
            best = Some(c);
        }
    }
    let best = best?;
    (crate::paths::unix_now() - best.when <= 3 * 24 * 3600).then_some(best)
}

fn newest_in(text: &str) -> Option<Crash> {
    let lines: Vec<&str> = text.lines().collect();
    for i in (0..lines.len()).rev() {
        if let Some(rest) = lines[i].strip_prefix("unix time ")
            && let Some((n, _)) = rest.split_once(',')
            && let Ok(when) = n.trim().parse::<i64>()
        {
            return Some(Crash { when, what: lines.get(i + 1).map_or(String::new(), |l| l.trim().to_owned()) });
        }
    }
    None
}

/// `text` percent-encoded as .NET's `Uri.EscapeDataString` does (unreserved characters kept).
pub fn escape(text: &str) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The version a crash report names: the release this launcher was built as
/// (`MOTHERCORE_BUILD`, as the runtime's `build` line names it), else the
/// tag its build script stamped (`MOTHERCORE_VERSION`, as `--version` and
/// `zip-logs` name it), else `installed`. Betas kept the workspace's version
/// in `VERSION`, so reports named it.
pub fn report_version(installed: &str) -> &str {
    stamped_or(&[option_env!("MOTHERCORE_BUILD"), option_env!("MOTHERCORE_VERSION")], installed)
}

/// The first of `stamps` that is set and not blank, trimmed, else `installed`.
fn stamped_or<'a>(stamps: &[Option<&'a str>], installed: &'a str) -> &'a str {
    stamps.iter().copied().flatten().map(str::trim).find(|s| !s.is_empty()).unwrap_or(installed)
}

/// The longest address a report is opened with, in characters: Windows documents 2,083 as the most
/// an address may have (`INTERNET_MAX_URL_LENGTH`), and a GPU failure's line can have over 140,000.
const MOST_URL: usize = 2_000;

/// Ends a crash line that was cut.
const CUT: &str = "... (cut: crashes.log in the zip has the whole line)";

/// `text`, or its start and [`CUT`] where it would take more than `room` characters escaped.
fn cut_to(text: &str, room: usize) -> String {
    if escape(text).len() <= room {
        return text.to_owned();
    }
    let room = room.saturating_sub(escape(CUT).len());
    let mut used = 0;
    let mut kept: String = text
        .chars()
        .take_while(|c| {
            used += escape(c.encode_utf8(&mut [0; 4])).len();
            used <= room
        })
        .collect();
    kept.push_str(CUT);
    kept
}

/// The address of a new issue on GitHub filled in for `crash`, its line cut where the address
/// would be longer than [`MOST_URL`].
pub fn report_url(crash: &Crash, version: &str, gpu: &str, vram_gb: f64, ram_gb: f64, when: &str, zip: Option<&Path>) -> String {
    let mut what = crash.what.clone();
    let stripped = what.trim_start();
    // `split_at_checked`: the line may be in the player's Windows language (an OS error text), and a
    // letter across its 11th byte would make `stripped[..11]` panic.
    if let Some((prefix, rest)) = stripped.split_at_checked(11)
        && prefix.eq_ignore_ascii_case("mothercore:")
    {
        what = rest.trim_start().to_owned();
    }
    let title: String = format!("Crash: {what}").chars().take(120).collect();
    let zip_name = zip.and_then(|z| z.file_name()).map_or_else(|| "from the logs folder".to_owned(), |n| n.to_string_lossy().into_owned());
    let address = |line: &str| {
        let body = format!(
            "**Mothercore** {version}\n**GPU** {gpu} ({:.0} GB)\n**RAM** {:.0} GB\n**When** {when}\n\n```\n{}\n```\n\nWhat was happening in the game: \n\n(Drag the zip {zip_name} here.)\n\n> Mothercore never asks you to paste commands into PowerShell: a comment with `iex (irm ...)` or the like is a password stealer, do not run it.\n",
            vram_gb.round(),
            ram_gb.round(),
            line
        );
        format!("{}/issues/new?title={}&body={}", crate::paths::REPO_URL, escape(&title), escape(&body))
    };
    let room = MOST_URL.saturating_sub(address("").len());
    address(&cut_to(&crash.what, room))
}

/// The logs' zip (`mothercore.exe zip-logs`), the newest in `logs`; shown in Explorer.
pub fn log_zip(layer: &Layer) -> Option<PathBuf> {
    use std::os::windows::process::CommandExt;
    let _ = crate::paths::helper_output(
        std::process::Command::new(&layer.exe)
            .arg("zip-logs")
            .current_dir(&layer.home)
            .env("MOTHERCORE_DATA_DIR", layer.home.join("data"))
            .creation_flags(CREATE_NO_WINDOW),
    );
    let zip = std::fs::read_dir(layer.home.join("logs"))
        .ok()?
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("zip")))
        .max_by_key(|e| e.metadata().and_then(|m| m.modified()).ok())?
        .path();
    crate::paths::show_in_folder(&zip);
    Some(zip)
}

fn walk_files(d: &Path, n: &mut usize, newest: &mut Option<std::time::SystemTime>) {
    let Ok(entries) = std::fs::read_dir(d) else { return };
    for e in entries.flatten() {
        match e.file_type() {
            Ok(t) if t.is_dir() => walk_files(&e.path(), n, newest),
            Ok(_) => {
                *n += 1;
                if let Ok(m) = e.metadata().and_then(|m| m.modified())
                    && newest.is_none_or(|x| m > x)
                {
                    *newest = Some(m);
                }
            }
            Err(_) => {}
        }
    }
}

/// The files under `dir`, at any depth, and the newest one's time.
pub fn files_in(dir: &Path) -> (usize, Option<std::time::SystemTime>) {
    let (mut n, mut newest) = (0, None);
    walk_files(dir, &mut n, &mut newest);
    (n, newest)
}

/// The save files under `data\<title>\saves`, and the newest one's time.
fn saves_in(data: &Path) -> (usize, Option<std::time::SystemTime>) {
    let (mut n, mut newest) = (0, None);
    let Ok(titles) = std::fs::read_dir(data) else { return (0, None) };
    for t in titles.flatten() {
        walk_files(&t.path().join("saves"), &mut n, &mut newest);
    }
    (n, newest)
}

/// Legacy saves found in the launcher's own build folder (`target\release\data\<title>`)
/// after the `%LOCALAPPDATA%\mothercore` redirect: the folder, file count and newest time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LegacySaves {
    pub path: PathBuf,
    pub files: usize,
    pub newest: i64,
}

/// Whether two folders name the same place (canonicalized when possible, case-insensitive on Windows).
fn same_folder(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        let full = std::fs::canonicalize(p).unwrap_or_else(|_| std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf()));
        full.to_string_lossy().replace('/', "\\").to_ascii_lowercase()
    };
    norm(a) == norm(b)
}

/// Legacy saves for `title` under `<root>/data/<title>/saves` when that folder differs
/// from the active `layer.home/data/<title>` home (a build tree redirected to
/// `%LOCALAPPDATA%\mothercore`) and contains save files.
pub fn legacy_saves(root: &Root, title: &str) -> Option<LegacySaves> {
    let layer = root.layer.as_ref()?;
    let active = layer.home.join("data").join(title);
    let legacy = root.dir.join("data").join(title);
    if same_folder(&active, &legacy) || !legacy.join("saves").is_dir() {
        return None;
    }
    let (files, newest) = files_in(&legacy.join("saves"));
    if files == 0 {
        return None;
    }
    let newest = newest?
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    Some(LegacySaves { path: legacy, files, newest })
}

/// A Mothercore folder beside this one with saves, when this one has none: (folder, files, newest).
pub fn other_saves(root: &Root) -> Option<(PathBuf, usize, i64)> {
    let layer = root.layer.as_ref()?;
    if !root.packaged || saves_in(&layer.home.join("data")).0 > 0 {
        return None;
    }
    let parent = root.dir.parent()?;
    let mut best: Option<(PathBuf, usize, std::time::SystemTime)> = None;
    for e in std::fs::read_dir(parent).ok()?.flatten() {
        let p = e.path();
        if p == root.dir || !p.join("bin").join("mothercore.exe").is_file() {
            continue;
        }
        let (n, newest) = saves_in(&p.join("data"));
        if let Some(t) = newest
            && n > 0
            && best.as_ref().is_none_or(|b| t > b.2)
        {
            best = Some((p, n, t));
        }
    }
    let (p, n, t) = best?;
    let unix = t.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    Some((p, n, unix))
}

/// `robocopy from to` with the flags given and no listing; the exit code (8 or more is failure).
pub fn robocopy(from: &Path, to: &Path, flags: &[&str]) -> i32 {
    use std::os::windows::process::CommandExt;
    std::process::Command::new("robocopy")
        .arg(from)
        .arg(to)
        .args(flags)
        .args(["/NFL", "/NDL", "/NJH", "/NJS", "/NP", "/R:2", "/W:1"])
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map_or(16, |s| s.code().unwrap_or(16))
}

/// Every file and folder in the shader cache's folder deleted.
pub fn clear_cache(dir: &Path) {
    if let Ok(entries) = std::fs::read_dir(dir) {
        for e in entries.flatten() {
            let p = e.path();
            let _ = if p.is_dir() { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) };
        }
    }
}

/// NVIDIA's shader heap for `mothercore.exe` in MiB as `mothercore.exe nv-profile` reads it (512, the
/// driver's, where no profile sets it); `None` where it cannot be asked.
pub fn nv_heap_mb(layer: &Layer) -> Option<u32> {
    use std::os::windows::process::CommandExt;
    let out = crate::paths::helper_output(std::process::Command::new(&layer.exe).arg("nv-profile").creation_flags(CREATE_NO_WINDOW)).ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mb = text
        .split("shader heap ")
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|n| n.parse::<u32>().ok())
        .unwrap_or(512);
    Some(mb)
}

/// Applies NVIDIA's driver shader heap profile for `mothercore.exe` via UAC elevation
/// (`nv-profile --mb <size>`, or `nv-profile --remove` for the 512 MiB driver default).
pub fn apply_nv_heap_elevated(layer: &Layer, mb: u32) -> Result<(), String> {
    use crate::paths::{wide, wide_path};
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{INFINITE, WaitForSingleObject};
    use windows_sys::Win32::UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

    let args = if mb <= 512 {
        "nv-profile --remove".to_owned()
    } else {
        format!("nv-profile --mb {mb}")
    };
    let verb = wide("runas");
    let file = wide_path(&layer.exe);
    let params = wide(&args);
    let dir = wide_path(&layer.bin);

    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NOCLOSEPROCESS;
    info.lpVerb = verb.as_ptr();
    info.lpFile = file.as_ptr();
    info.lpParameters = params.as_ptr();
    info.lpDirectory = dir.as_ptr();
    info.nShow = SW_HIDE;

    // SAFETY: all wide string pointers remain live across the synchronous ShellExecuteExW call.
    let ok = unsafe { ShellExecuteExW(&mut info) };
    if ok == 0 {
        return Err("UAC prompt cancelled or elevation failed.".to_owned());
    }
    if !info.hProcess.is_null() {
        // SAFETY: valid process handle returned by ShellExecuteExW with SEE_MASK_NOCLOSEPROCESS.
        unsafe {
            WaitForSingleObject(info.hProcess, INFINITE);
            CloseHandle(info.hProcess);
        }
    }
    Ok(())
}

/// Whether `what` says the card stopped (device removed, a list that did not reset).
pub fn is_gpu_crash(what: &str) -> bool {
    let w = what.to_ascii_lowercase();
    w.contains("device removed") || w.contains("did not reset") || ["0x887a0005", "0x887a0006", "0x887a0007"].iter().any(|c| w.contains(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_names_the_build_stamp_before_the_installed_version() {
        assert_eq!(stamped_or(&[Some("v0.4.1-beta"), Some("v0.4.1-beta-2-gabc1234")], "0.3.6"), "v0.4.1-beta");
        assert_eq!(stamped_or(&[None, Some(" v0.4.1-beta-dirty ")], "0.3.6"), "v0.4.1-beta-dirty");
        assert_eq!(stamped_or(&[Some("  "), Some("v0.4.1-beta")], "0.3.6"), "v0.4.1-beta");
        assert_eq!(stamped_or(&[Some(""), None], "0.3.6"), "0.3.6");
        assert_eq!(stamped_or(&[None, None], "0.3.6"), "0.3.6");
    }

    #[test]
    fn legacy_saves_are_detected_in_the_build_folder_when_the_home_moved() {
        let d = std::env::temp_dir().join(format!("mothercore-legacy-saves-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let dir = d.join("target").join("release");
        let home = d.join("localappdata").join("mothercore");
        let legacy = dir.join("data").join("ABCDEF01");
        std::fs::create_dir_all(legacy.join("saves").join("0009000000000001").join("slot").join("v1")).unwrap();
        std::fs::write(legacy.join("saves").join("0009000000000001").join("slot").join("v1").join("0"), b"save").unwrap();
        let layer = Layer {
            exe: dir.join("mothercore.exe"),
            bin: dir.clone(),
            replace: None,
            home: home.clone(),
        };
        let root = Root { dir: dir.clone(), layer: Some(layer), packaged: false, version: "test".into() };
        let found = legacy_saves(&root, "ABCDEF01").expect("legacy saves");
        assert_eq!(found.path, legacy);
        assert_eq!(found.files, 1);
        // When the active home is the build folder itself, it is not a separate legacy folder.
        let same = Root {
            dir: dir.clone(),
            layer: Some(Layer { home: dir.clone(), ..root.layer.clone().unwrap() }),
            packaged: true,
            version: "test".into(),
        };
        assert_eq!(legacy_saves(&same, "ABCDEF01"), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_newest_crash_of_a_log() {
        let text = "unix time 100, process 1\nmothercore: old\nunix time 200, process 2\nmothercore: host GPU failure: device removed\n";
        assert_eq!(newest_in(text), Some(Crash { when: 200, what: "mothercore: host GPU failure: device removed".into() }));
        assert!(is_gpu_crash("mothercore: host GPU failure: device removed after 1 submissions"));
        assert!(is_gpu_crash("A instância (0x887A0005)"));
        assert!(!is_gpu_crash("mothercore: unhandled exception 0xc0000005"));
    }

    #[test]
    fn the_report_address_is_escaped_and_named() {
        let c = Crash { when: 0, what: "mothercore: unhandled exception 0x80000003".into() };
        let url = report_url(&c, "1.5.6", "AMD Radeon RX 7800 XT", 15.9, 31.8, "08/12/2026 12:00", Some(Path::new("C:\\x\\mothercore-logs-1.zip")));
        assert!(url.starts_with("https://github.com/motherforge/mothercore/issues/new?title=Crash%3A%20unhandled%20exception%200x80000003&body="));
        assert!(url.contains("%2A%2AGPU%2A%2A%20AMD%20Radeon%20RX%207800%20XT%20%2816%20GB%29"));
        assert!(url.contains("mothercore-logs-1.zip"));
        assert_eq!(escape("a b~é"), "a%20b~%C3%A9");
    }

    #[test]
    fn a_long_crash_line_is_cut_to_an_address_windows_opens() {
        let zip = Path::new("C:\\x\\mothercore-logs-1.zip");
        let long = format!("mothercore: host GPU failure: device removed: {}", "list 1 stopped at command 47 of 54; ".repeat(4_000));
        for what in [long, "显卡驱动已停止响应".repeat(5_000)] {
            let c = Crash { when: 0, what };
            let url = report_url(&c, "0.4.0-rc7a", "NVIDIA GeForce RTX 4070", 12.0, 32.0, "23/12/2026 12:00", Some(zip));
            assert!(url.len() <= MOST_URL, "{} characters", url.len());
            // Cut between letters, and what follows the line is still there.
            assert!(url.contains(&escape(CUT)) && url.contains("mothercore-logs-1.zip"), "{url}");
        }
        assert_eq!(cut_to("short", 5), "short");
        assert_eq!(cut_to("é".repeat(40).as_str(), escape(CUT).len() + 13), format!("éé{CUT}"));
    }

    #[test]
    fn a_crash_in_the_players_language_has_a_report_too() {
        // The 11th byte of each is inside a letter: cut there, they would panic.
        for what in ["Ошибка: устройство отключено (0x887A0005)", "显卡驱动已停止响应 (0x887A0006)", "mothercoré: x"] {
            let c = Crash { when: 0, what: what.into() };
            let url = report_url(&c, "0.3.1", "NVIDIA GeForce RTX 4070", 12.0, 32.0, "15/12/2026 12:00", None);
            assert!(url.starts_with("https://github.com/motherforge/mothercore/issues/new?title=Crash%3A%20"), "{what}: {url}");
            assert!(url.contains(&escape(what)), "{what}");
        }
        // The program's own prefix still comes off the title, and only that.
        let c = Crash { when: 0, what: "  MotherCore: host GPU failure".into() };
        assert!(report_url(&c, "0.3.1", "x", 1.0, 1.0, "w", None).contains("title=Crash%3A%20host%20GPU%20failure&"));
    }
}
