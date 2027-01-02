//! Where things are (the launcher's folder, the layer, the game), and the small system services
//! the launcher uses: whether the game runs, opening a folder or a page, message boxes, the
//! folder picker, local times.

use std::path::{Path, PathBuf};

pub const REPO_URL: &str = "https://github.com/motherforge/mothercore";
pub const RELEASE_LATEST: &str = "https://github.com/motherforge/mothercore/releases/latest";
pub const RELEASE_API: &str = "https://api.github.com/repos/motherforge/mothercore/releases/latest";
/// The last 30 releases and pre-releases (the test channel).
pub const RELEASES_API: &str = "https://api.github.com/repos/motherforge/mothercore/releases?per_page=30";
pub const RELEASE_DOWNLOAD: &str = "https://github.com/motherforge/mothercore/releases/download";
pub const AGILITY_PAGE: &str = "https://www.nuget.org/packages/Microsoft.Direct3D.D3D12/1.620.2";
pub const FSR_PAGE: &str = "https://github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/tree/main/Kits/FidelityFX/signedbin";
pub const DLSS_PAGE: &str = "https://github.com/NVIDIA/DLSS";
pub const STREAMLINE_PAGE: &str = "https://github.com/NVIDIA-RTX/Streamline/releases/tag/v2.14.16";
pub const SDL_PAGE: &str = "https://github.com/libsdl-org/SDL/releases/tag/release-3.4.22";
pub const XESS_PAGE: &str = "https://github.com/intel/xess/releases/tag/v3.0.2";
/// Generic placeholder when a game folder has no recognizable executable.
pub const GAME_EXE_FALLBACK: &str = "game.exe";
/// The launcher's own file name in a packaged folder (not `mothercore.exe`: a process of that name
/// is the game to [`game_running`]).
pub const LAUNCHER_EXE: &str = "Mothercore Launcher.exe";

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn wide_path(p: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    p.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
}

/// The layer: `mothercore-native.exe` or `mothercore.exe`, the folder its DLLs go to (`bin`), and
/// the folder of its data, cache and logs.
#[derive(Clone, Debug)]
pub struct Layer {
    pub exe: PathBuf,
    pub bin: PathBuf,
    pub home: PathBuf,
}

impl Layer {
    /// The native PC engine binary beside `bin`, if installed.
    pub fn native_exe(&self) -> Option<PathBuf> {
        let p = self.bin.join("mothercore-native.exe");
        p.is_file().then_some(p)
    }

    /// The classic HLE engine binary beside `bin`, if installed.
    pub fn classic_exe(&self) -> Option<PathBuf> {
        let p = self.bin.join("mothercore.exe");
        p.is_file().then_some(p)
    }

    /// Resolves the engine binary for `choice` (`"native"`, `"classic"`, or `""`/auto: native if
    /// present, else classic, else `self.exe`).
    pub fn exe_for(&self, choice: &str) -> PathBuf {
        match choice.trim().to_ascii_lowercase().as_str() {
            "classic" | "hle" => self.classic_exe().or_else(|| self.native_exe()).unwrap_or_else(|| self.exe.clone()),
            "native" => self.native_exe().or_else(|| self.classic_exe()).unwrap_or_else(|| self.exe.clone()),
            _ => self.native_exe().or_else(|| self.classic_exe()).unwrap_or_else(|| self.exe.clone()),
        }
    }
}

/// The launcher's folder and what is found from it.
#[derive(Clone, Debug)]
pub struct Root {
    pub dir: PathBuf,
    pub layer: Option<Layer>,
    /// A release folder (`bin\mothercore.exe` beside the launcher): updates are offered.
    pub packaged: bool,
    pub version: String,
}

impl Root {
    pub fn find() -> Root {
        let dir = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)).unwrap_or_else(|| PathBuf::from("."));
        Root::at(&dir)
    }

    pub fn at(dir: &Path) -> Root {
        let packaged_native = dir.join("bin").join("mothercore-native.exe");
        let packaged_exe = dir.join("bin").join("mothercore.exe");
        let (layer, packaged) = if packaged_native.is_file() || packaged_exe.is_file() {
            let exe = if packaged_native.is_file() { packaged_native } else { packaged_exe };
            (Some(Layer { exe, bin: dir.join("bin"), home: dir.to_path_buf() }), true)
        } else if dir.join("mothercore-native.exe").is_file() || dir.join("mothercore.exe").is_file() {
            // Single-EXE or build tree: mothercore-native.exe or mothercore.exe in this folder.
            let exe = if dir.join("mothercore-native.exe").is_file() {
                dir.join("mothercore-native.exe")
            } else {
                dir.join("mothercore.exe")
            };
            let target = dir.parent().unwrap_or(dir);
            let standalone = game_exe_in(dir).is_some() || dir.join("launcher.ini").is_file() || !target.join("release").is_dir();
            let home = if standalone { dir.to_path_buf() } else { target.join("play") };
            (
                Some(Layer {
                    exe,
                    bin: dir.to_path_buf(),
                    // A build tree inside the repository must not keep game-derived data or
                    // caches there (the runtime refuses source-tree paths): use the same
                    // `%LOCALAPPDATA%\mothercore` home the runtime defaults to.
                    home: usable_home(home),
                }),
                false,
            )
        } else {
            (None, false)
        };
        let version = [dir.join("VERSION"), dir.join("..").join("..").join("VERSION"), dir.join("..").join("VERSION")]
            .iter()
            .find_map(|p| std::fs::read_to_string(p).ok())
            .and_then(|t| t.lines().next().map(|l| l.trim().to_owned()))
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_owned());
        Root { dir: dir.to_path_buf(), layer, packaged, version }
    }

    pub fn ini(&self) -> PathBuf {
        self.dir.join("launcher.ini")
    }
}

/// What the game folder holds of the game's executable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GameExe {
    Ok,
    /// Under 1 MB: a placeholder.
    Empty(u64),
    /// Only in the cloud (OneDrive and the like): not on this PC.
    Cloud,
    Missing,
}

/// Finds the title executable in `dir`: an explicit `MicrosoftGame.config`
/// `<Executable Name="...">` entry when present, else the largest top-level `.exe`.
pub fn game_exe_in(dir: &Path) -> Option<PathBuf> {
    if dir.as_os_str().is_empty() {
        return None;
    }
    if let Ok(text) = std::fs::read_to_string(dir.join("MicrosoftGame.config")) {
        if let Some(rest) = text.split("<Executable").nth(1) {
            if let Some(attr) = rest.split('>').next() {
                if let Some(pos) = attr.find("Name=\"") {
                    if let Some(end) = attr[pos + 6..].find('"') {
                        let candidate = dir.join(&attr[pos + 6..pos + 6 + end]);
                        if candidate.is_file() {
                            return Some(candidate);
                        }
                    }
                }
            }
        }
    }
    let mut best: Option<(u64, PathBuf)> = None;
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if !name.to_ascii_lowercase().ends_with(".exe")
            || name.eq_ignore_ascii_case("mothercore.exe")
            || name.eq_ignore_ascii_case(LAUNCHER_EXE)
        {
            continue;
        }
        let len = entry.metadata().map_or(0, |m| m.len());
        if best.as_ref().is_none_or(|(largest, _)| len > *largest) {
            best = Some((len, path));
        }
    }
    best.map(|(_, path)| path)
}

/// The detected game executable, or a generic fallback path in an unrecognized folder.
pub fn game_exe_path(dir: &Path) -> PathBuf {
    game_exe_in(dir).unwrap_or_else(|| dir.join(GAME_EXE_FALLBACK))
}

/// Warn only for a readable folder with no nonempty package files.
/// Other layouts may be valid, so the player can continue.
pub fn lacks_packages(dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else { return false };
    for entry in entries {
        let Ok(entry) = entry else { return false };
        if entry.path().extension().is_some_and(|ext| ext.eq_ignore_ascii_case("rpf")) {
            let Ok(meta) = entry.metadata() else { return false };
            if meta.is_file() && meta.len() > 0 { return false; }
        }
    }
    true
}

pub fn game_exe(dir: &str) -> GameExe {
    use windows_sys::Win32::Storage::FileSystem::{GetFileAttributesW, INVALID_FILE_ATTRIBUTES};
    let dir = dir.trim();
    if dir.is_empty() {
        return GameExe::Missing;
    }
    let Some(exe) = game_exe_in(Path::new(dir)) else { return GameExe::Missing };
    let Ok(meta) = std::fs::metadata(&exe) else { return GameExe::Missing };
    if !meta.is_file() {
        return GameExe::Missing;
    }
    // SAFETY: a terminated path.
    let attributes = unsafe { GetFileAttributesW(wide_path(&exe).as_ptr()) };
    const OFFLINE: u32 = 0x1000;
    const RECALL_ON_OPEN: u32 = 0x40000;
    const RECALL_ON_DATA_ACCESS: u32 = 0x400000;
    if attributes != INVALID_FILE_ATTRIBUTES && attributes & (OFFLINE | RECALL_ON_OPEN | RECALL_ON_DATA_ACCESS) != 0 {
        return GameExe::Cloud;
    }
    if meta.len() < 1 << 20 {
        return GameExe::Empty(meta.len());
    }
    GameExe::Ok
}

/// `"N bytes"` under 1 KB, else `"N KB"` with thousands separators.
pub fn format_bytes(n: u64) -> String {
    if n < 1024 { format!("{n} bytes") } else { format!("{} KB", thousands(n / 1024, ',')) }
}

pub fn thousands(n: u64, sep: char) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(sep);
        }
        out.push(c);
    }
    out
}

/// The title id in the game folder's `MicrosoftGame.config` (8 hex digits, upper case).
pub fn title_id(game_dir: &str) -> Option<String> {
    let text = std::fs::read_to_string(Path::new(game_dir.trim()).join("MicrosoftGame.config")).ok()?;
    let at = text.find("<TitleId>")? + "<TitleId>".len();
    let end = text[at..].find("</TitleId>")? + at;
    let id = text[at..end].trim();
    (id.len() == 8 && id.bytes().all(|b| b.is_ascii_hexdigit())).then(|| id.to_ascii_uppercase())
}

/// The files in `dir`'s tree and their rounded total size in MB, counted in one walk.
pub fn folder_stats(dir: &Path) -> (u64, u64) {
    fn walk(d: &Path, files: &mut u64, bytes: &mut u64) {
        if *files > 300_000 {
            return;
        }
        let Ok(entries) = std::fs::read_dir(d) else { return };
        for e in entries.flatten() {
            match e.file_type() {
                Ok(t) if t.is_dir() => walk(&e.path(), files, bytes),
                Ok(_) => {
                    *files += 1;
                    if let Ok(m) = e.metadata() {
                        *bytes = bytes.saturating_add(m.len());
                    }
                }
                Err(_) => {}
            }
        }
    }
    let (mut files, mut bytes) = (0, 0);
    walk(dir, &mut files, &mut bytes);
    (files, (bytes + (1 << 19)) >> 20)
}

/// The size of a folder's files, in MB (rounded).
pub fn folder_mb(dir: &Path) -> u64 {
    folder_stats(dir).1
}

/// The launcher's own short runs of `mothercore.exe` (`adapter`, `settings-catalog`, `zip-logs`) that
/// have not ended ([`helper_output`]): the same program as the game, but never a running game.
static HELPERS: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());

fn helpers() -> std::sync::MutexGuard<'static, Vec<u32>> {
    HELPERS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Runs `cmd`, a question to `mothercore.exe`, to its end and gives what it printed. Until it ends,
/// [`game_running`] and [`game_processes_of`] pass over it: PLAY would turn into END GAME for it.
pub fn helper_output(cmd: &mut std::process::Command) -> std::io::Result<std::process::Output> {
    use std::process::Stdio;
    let child = {
        // Held over the start, so no process list is read between it and the entry.
        let mut helpers = helpers();
        let child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
        helpers.push(child.id());
        child
    };
    let pid = child.id();
    let out = child.wait_with_output();
    helpers().retain(|p| *p != pid);
    out
}

/// Whether a process named `mothercore.exe` (the game, not a [`helper_output`] run) runs.
pub fn game_running() -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
    };
    let helpers = helpers();
    // SAFETY: a snapshot of our own, walked with a sized entry, closed at the end.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return false;
        }
        let self_pid = std::process::id();
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut found = false;
        let mut more = Process32FirstW(snap, &mut entry) != 0;
        while more {
            let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
            let proc_name = String::from_utf16_lossy(&entry.szExeFile[..len]);
            if entry.th32ProcessID != self_pid
                && !helpers.contains(&entry.th32ProcessID)
                && (proc_name.eq_ignore_ascii_case("mothercore.exe")
                    || proc_name.eq_ignore_ascii_case("mothercore-native.exe"))
            {
                found = true;
                break;
            }
            more = Process32NextW(snap, &mut entry) != 0;
        }
        CloseHandle(snap);
        found
    }
}

/// The process ids of the running `mothercore.exe` processes whose program is `exe` (this folder's
/// game): a session that did not close keeps its files open, and a second game started over it
/// fails (the files in use). The launcher's own [`helper_output`] runs are not among them.
pub fn game_processes_of(exe: &Path) -> Vec<u32> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
    let want = exe.canonicalize().unwrap_or_else(|_| exe.to_path_buf());
    let mut found = Vec::new();
    let helpers = helpers();
    // SAFETY: a snapshot of our own, walked with a sized entry; each process opened for a query
    // only and closed; all handles closed at the end.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return found;
        }
        let self_pid = std::process::id();
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snap, &mut entry) != 0;
        while more {
            let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
            let proc_name = String::from_utf16_lossy(&entry.szExeFile[..len]);
            if entry.th32ProcessID != self_pid
                && !helpers.contains(&entry.th32ProcessID)
                && (proc_name.eq_ignore_ascii_case("mothercore.exe")
                    || proc_name.eq_ignore_ascii_case("mothercore-native.exe"))
            {
                let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, entry.th32ProcessID);
                if !h.is_null() {
                    let mut buf = [0u16; 1024];
                    let mut n = buf.len() as u32;
                    if QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut n) != 0 {
                        let path = PathBuf::from(String::from_utf16_lossy(&buf[..n as usize]));
                        if path.canonicalize().unwrap_or(path) == want {
                            found.push(entry.th32ProcessID);
                        }
                    }
                    CloseHandle(h);
                }
            }
            more = Process32NextW(snap, &mut entry) != 0;
        }
        CloseHandle(snap);
    }
    found
}

/// Ends the processes `pids` and waits (up to 5 s each) until they are gone; the ones that could
/// not be ended.
pub fn end_processes(pids: &[u32]) -> Vec<u32> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, TerminateProcess, WaitForSingleObject};
    let mut left = Vec::new();
    for &pid in pids {
        // SAFETY: a process opened to end it and wait for it, closed after.
        unsafe {
            let h = OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, 0, pid);
            if h.is_null() {
                left.push(pid);
                continue;
            }
            let ended = TerminateProcess(h, 1) != 0 && WaitForSingleObject(h, 5000) == 0;
            CloseHandle(h);
            if !ended {
                left.push(pid);
            }
        }
    }
    left
}

/// Windows' GPU timeout, `TdrDelay` (seconds), as the registry has it now: `None` where it is not
/// set (Windows' default, 2 s). Read with no rights needed; Windows uses a change after a restart.
pub fn tdr_delay() -> Option<u32> {
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RegGetValueW};
    let (key, name) = (wide(r"SYSTEM\CurrentControlSet\Control\GraphicsDrivers"), wide("TdrDelay"));
    let mut value = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: terminated strings; a DWORD's room, its size given.
    let status = unsafe {
        RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), name.as_ptr(), RRF_RT_REG_DWORD, std::ptr::null_mut(), (&raw mut value).cast(), &mut size)
    };
    (status == 0).then_some(value)
}

/// Runs `exe` with `args` as Administrator (Windows asks the user), with no window, and waits for
/// it: its exit code, or `None` where it did not run (the question declined, or no program).
pub fn run_elevated(exe: &Path, args: &str) -> Option<u32> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject};
    use windows_sys::Win32::UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;
    let (verb, file, params) = (wide("runas"), wide(&exe.display().to_string()), wide(args));
    let dir = exe.parent().map(|d| wide(&d.display().to_string()));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: verb.as_ptr(),
        lpFile: file.as_ptr(),
        lpParameters: params.as_ptr(),
        lpDirectory: dir.as_ref().map_or(std::ptr::null(), |d| d.as_ptr()),
        nShow: SW_HIDE,
        ..Default::default()
    };
    // SAFETY: a sized structure of terminated strings that outlive the call; the process handle
    // it gives is waited on and closed.
    unsafe {
        if ShellExecuteExW(&mut info) == 0 || info.hProcess.is_null() {
            return None;
        }
        WaitForSingleObject(info.hProcess, INFINITE);
        let mut code = 1u32;
        GetExitCodeProcess(info.hProcess, &mut code);
        CloseHandle(info.hProcess);
        Some(code)
    }
}

/// Opens `target` (a page's address, a folder) the way Explorer would.
pub fn open(target: &str) {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let (verb, what) = (wide("open"), wide(target));
    // SAFETY: terminated strings.
    unsafe { ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), what.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL) };
}

/// An Explorer window with `file` selected.
pub fn show_in_folder(file: &Path) {
    let _ = std::process::Command::new("explorer.exe").arg(format!("/select,{}", file.display())).spawn();
}

/// The buttons of a message box.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    Ok,
    YesNo,
}

/// The mark of a dialog (shown in the launcher's window).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Info,
    Question,
    Warning,
    Error,
}

/// The folder the user picks (Windows' folder dialog), starting at `start` if it exists.
/// Whether `path` sits inside a Mothercore source tree (`.mothercore-root` at an ancestor).
fn inside_source_tree(path: &Path) -> bool {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let resolved = std::fs::canonicalize(&absolute).unwrap_or(absolute);
    resolved.ancestors().any(|a| a.join(".mothercore-root").is_file())
}

/// `%LOCALAPPDATA%\mothercore` (else `%USERPROFILE%\AppData\Local\mothercore`), the runtime's
/// default cache/data root when the launcher runs from a build folder inside the repository.
fn user_mothercore_home() -> Option<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).filter(|p| p.is_absolute()).or_else(|| {
        std::env::var_os("USERPROFILE").map(|p| PathBuf::from(p).join("AppData").join("Local"))
    });
    local.map(|base| base.join("mothercore"))
}

/// `candidate` when it is safe for game-derived data, else the user's Mothercore folder.
fn usable_home(candidate: PathBuf) -> PathBuf {
    if !inside_source_tree(&candidate) {
        return candidate;
    }
    user_mothercore_home().filter(|home| !inside_source_tree(home)).unwrap_or(candidate)
}

/// The shader cache's folder: the one chosen in the launcher (Tools), else `cache` in Mothercore's.
pub fn cache_dir(home: &Path, chosen: &str) -> PathBuf {
    let chosen = chosen.trim().trim_end_matches('\\');
    if chosen.is_empty() {
        home.join("cache")
    } else {
        let chosen = PathBuf::from(chosen);
        // The runtime refuses a cache inside the repository; use the safe default instead.
        if inside_source_tree(&chosen) { home.join("cache") } else { chosen }
    }
}

/// Finds the game folder on every drive by checking drive roots and the folders under
/// `Games` for a folder containing the game executable. Bounded to two levels, so it answers
/// in well under a second.
pub fn find_game() -> Option<PathBuf> {
    let exe = |dir: &Path| game_exe_in(dir).is_some();
    for drive in b'A'..=b'Z' {
        let root = PathBuf::from(format!("{}:\\", drive as char));
        if !root.is_dir() {
            continue;
        }
        if let Ok(entries) = std::fs::read_dir(&root) {
            for e in entries.flatten() {
                let path = e.path();
                if path.is_dir() && exe(&path) {
                    return Some(path);
                }
            }
        }
        if let Ok(entries) = std::fs::read_dir(root.join("Games")) {
            for e in entries.flatten() {
                let path = e.path();
                if path.is_dir() && exe(&path) {
                    return Some(path);
                }
            }
        }
    }
    None
}

/// Moves the cache's contents from `from` into `to` (made if missing): each entry renamed, or
/// copied and then deleted when it is on another drive. `progress` gets the megabytes done.
pub fn move_cache(from: &Path, to: &Path, progress: &crate::update::Progress) -> std::io::Result<()> {
    fn copy_tree(from: &Path, to: &Path, done: &mut u64, progress: &crate::update::Progress) -> std::io::Result<()> {
        std::fs::create_dir_all(to)?;
        for e in std::fs::read_dir(from)? {
            let e = e?;
            let (src, dst) = (e.path(), to.join(e.file_name()));
            if e.file_type()?.is_dir() {
                copy_tree(&src, &dst, done, progress)?;
            } else {
                *done += std::fs::copy(&src, &dst)?;
                if let Ok(mut p) = progress.lock() {
                    *p = format!("{} MB", *done >> 20);
                }
            }
        }
        Ok(())
    }
    std::fs::create_dir_all(to)?;
    let mut done = 0u64;
    for e in std::fs::read_dir(from)? {
        let e = e?;
        let (src, dst) = (e.path(), to.join(e.file_name()));
        if dst.exists() {
            continue;
        }
        if std::fs::rename(&src, &dst).is_err() {
            // Another drive: copied whole, then the original deleted.
            if e.file_type()?.is_dir() {
                copy_tree(&src, &dst, &mut done, progress)?;
                std::fs::remove_dir_all(&src)?;
            } else {
                done += std::fs::copy(&src, &dst)?;
                std::fs::remove_file(&src)?;
            }
        }
    }
    Ok(())
}

/// Whether one folder is the other or inside it (a cache moved into itself).
pub fn nested(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| p.to_string_lossy().to_lowercase().trim_end_matches('\\').replace('/', "\\") + "\\";
    let (a, b) = (norm(a), norm(b));
    a.starts_with(&b) || b.starts_with(&a)
}

pub fn pick_folder(title: &str, start: &str, new_folder: bool) -> Option<PathBuf> {
    use windows_sys::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree};
    use windows_sys::Win32::UI::Shell::{
        BIF_NEWDIALOGSTYLE, BIF_NONEWFOLDERBUTTON, BIF_RETURNONLYFSDIRS, BROWSEINFOW, SHBrowseForFolderW, SHGetPathFromIDListW,
    };
    unsafe extern "system" fn callback(hwnd: windows_sys::Win32::Foundation::HWND, msg: u32, _l: isize, data: isize) -> i32 {
        const BFFM_INITIALIZED: u32 = 1;
        const BFFM_SETSELECTIONW: u32 = 0x0400 + 103;
        if msg == BFFM_INITIALIZED && data != 0 {
            // SAFETY: the dialog's window and the start path `pick_folder` keeps alive.
            unsafe { windows_sys::Win32::UI::WindowsAndMessaging::SendMessageW(hwnd, BFFM_SETSELECTIONW, 1, data) };
        }
        0
    }
    let title = wide(title);
    let start_w = wide(start.trim());
    let has_start = !start.trim().is_empty() && Path::new(start.trim()).is_dir();
    // SAFETY: COM for this thread (already so where the window's library made it); a dialog
    // with terminated strings that live through it; the list it returns freed once.
    unsafe {
        CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);
        let info = BROWSEINFOW {
            // No owner: it runs on a thread of its own, the launcher's window going on.
            hwndOwner: std::ptr::null_mut(),
            pidlRoot: std::ptr::null_mut(),
            pszDisplayName: std::ptr::null_mut(),
            lpszTitle: title.as_ptr(),
            ulFlags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE | if new_folder { 0 } else { BIF_NONEWFOLDERBUTTON },
            lpfn: Some(callback),
            lParam: if has_start { start_w.as_ptr() as isize } else { 0 },
            iImage: 0,
        };
        let list = SHBrowseForFolderW(&info);
        if list.is_null() {
            return None;
        }
        let mut buf = vec![0u16; 1024];
        let ok = SHGetPathFromIDListW(list, buf.as_mut_ptr()) != 0;
        CoTaskMemFree(list as *const _);
        if !ok {
            return None;
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let path = String::from_utf16_lossy(&buf[..len]);
        Some(PathBuf::from(path.trim_end_matches('\\')))
    }
}

/// A Unix time as the user's short date and time (as .NET's `g` format gives it).
pub fn local_time(unix: i64) -> String {
    use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows_sys::Win32::Globalization::{DATE_SHORTDATE, GetDateFormatEx, GetTimeFormatEx, TIME_NOSECONDS};
    use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    let ticks = (unix.max(0) as u64 + 11_644_473_600) * 10_000_000;
    let ft = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    // SAFETY: sized structures; the user's locale by a null name.
    unsafe {
        if FileTimeToSystemTime(&ft, &mut utc) == 0 || SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) == 0 {
            return unix.to_string();
        }
        let mut date = [0u16; 64];
        let mut time = [0u16; 64];
        let nd = GetDateFormatEx(std::ptr::null(), DATE_SHORTDATE, &local, std::ptr::null(), date.as_mut_ptr(), 64, std::ptr::null());
        let nt = GetTimeFormatEx(std::ptr::null(), TIME_NOSECONDS, &local, std::ptr::null(), time.as_mut_ptr(), 64);
        if nd <= 1 || nt <= 1 {
            return unix.to_string();
        }
        format!("{} {}", String::from_utf16_lossy(&date[..nd as usize - 1]), String::from_utf16_lossy(&time[..nt as usize - 1]))
    }
}

/// Seconds since 1970 now.
pub fn unix_now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// The local time now as `yyyyMMdd-HHmmss` (a metrics file's name).
pub fn stamp_now() -> String {
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;
    let mut t = windows_sys::Win32::Foundation::SYSTEMTIME::default();
    // SAFETY: a sized structure.
    unsafe { GetLocalTime(&mut t) };
    format!("{:04}{:02}{:02}-{:02}{:02}{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The launcher's own question to the executable is no running game, a run it did not start
    /// that way is: `cmd.exe` under the game's name waits about two seconds either way.
    #[test]
    fn a_helper_run_is_not_taken_for_the_game() {
        use std::os::windows::process::CommandExt;
        use std::time::{Duration, Instant};
        let dir = std::env::temp_dir().join(format!("mothercore-helper-run-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let system = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
        let exe = dir.join("mothercore.exe");
        std::fs::copy(system.join("cmd.exe"), &exe).unwrap();
        let waits = || {
            let mut cmd = std::process::Command::new(&exe);
            cmd.args(["/c", "ping -n 3 127.0.0.1 >nul"]).creation_flags(0x0800_0000);
            cmd
        };
        let mut game = waits().spawn().unwrap();
        assert_eq!(super::game_processes_of(&exe), [game.id()]);
        game.wait().unwrap();

        let helper = std::thread::spawn({
            let mut cmd = waits();
            move || super::helper_output(&mut cmd).unwrap()
        });
        let until = Instant::now() + Duration::from_secs(10);
        while super::helpers().is_empty() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!helper.is_finished());
        assert!(super::game_processes_of(&exe).is_empty());
        assert!(helper.join().unwrap().status.success());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bytes_and_thousands() {
        assert_eq!(format_bytes(512), "512 bytes");
        assert_eq!(format_bytes(5 * 1024 * 1024), "5,120 KB");
        assert_eq!(thousands(1234567, '.'), "1.234.567");
    }

    #[test]
    fn the_version_file_of_a_release_folder_is_the_workspaces_version() {
        // `tools/package.ps1` copies `VERSION` into the release folder: the launcher shows it and
        // checks for updates by it (`Root::at`), and an update refuses a zip whose `VERSION` is not
        // its release's. Left at an old number (it was 0.2.3 at v0.3.0 and v0.3.1), the folder
        // shows that number and goes on offering the release it is, which it then cannot install.
        let text = include_str!("../../../VERSION");
        assert_eq!(text.lines().next().map(str::trim), Some(env!("CARGO_PKG_VERSION")), "VERSION (the first line) and the workspace's version in Cargo.toml");
        assert!(crate::update::order_of(text.lines().next().unwrap_or_default()).is_some());
    }

    #[test]
    fn package_check_accepts_uppercase_and_skips_unknown_folders() {
        let dir = std::env::temp_dir().join(format!("mc-rpf-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        assert!(lacks_packages(&dir));
        std::fs::write(dir.join("base.RPF"), b"").unwrap();
        assert!(lacks_packages(&dir));
        std::fs::write(dir.join("base.RPF"), b"test").unwrap();
        assert!(!lacks_packages(&dir));
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(!lacks_packages(&dir));
    }

    #[test]
    fn the_game_folder_states() {
        let dir = std::env::temp_dir().join(format!("mothercore-launcher-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let d = dir.to_string_lossy().to_string();
        assert_eq!(game_exe(""), GameExe::Missing);
        assert_eq!(game_exe(&d), GameExe::Missing);
        std::fs::write(dir.join(GAME_EXE_FALLBACK), b"tiny").unwrap();
        assert_eq!(game_exe(&d), GameExe::Empty(4));
        std::fs::write(dir.join("MicrosoftGame.config"), "<Game><TitleId> abcdef01 </TitleId></Game>").unwrap();
        assert_eq!(title_id(&d).as_deref(), Some("ABCDEF01"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod cache_folder_tests {
    use super::*;

    #[test]
    fn the_cache_folder_is_mothercores_unless_one_is_chosen() {
        let home = Path::new("C:\\Mothercore");
        assert_eq!(cache_dir(home, ""), PathBuf::from("C:\\Mothercore\\cache"));
        assert_eq!(cache_dir(home, "  D:\\Shaders\\ "), PathBuf::from("D:\\Shaders"));
    }

    #[test]
    fn a_folder_inside_the_other_is_refused() {
        assert!(nested(Path::new("C:\\Mothercore\\cache"), Path::new("C:\\Mothercore\\cache\\new")));
        assert!(nested(Path::new("D:\\X"), Path::new("d:\\x\\")));
        assert!(!nested(Path::new("C:\\Mothercore\\cache"), Path::new("C:\\Mothercore\\cache2")));
        assert!(!nested(Path::new("C:\\Mothercore\\cache"), Path::new("D:\\Shaders")));
    }

    #[test]
    fn a_cache_moves_whole() {
        let base = std::env::temp_dir().join(format!("mothercore-move-{}", std::process::id()));
        let (from, to) = (base.join("a"), base.join("b"));
        std::fs::create_dir_all(from.join("sub")).unwrap();
        std::fs::write(from.join("x.bin"), b"12345").unwrap();
        std::fs::write(from.join("sub").join("y.bin"), b"67").unwrap();
        let progress: crate::update::Progress = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        move_cache(&from, &to, &progress).unwrap();
        assert_eq!(std::fs::read(to.join("x.bin")).unwrap(), b"12345");
        assert_eq!(std::fs::read(to.join("sub").join("y.bin")).unwrap(), b"67");
        assert!(!from.join("x.bin").exists());
        let _ = std::fs::remove_dir_all(&base);
    }
}
