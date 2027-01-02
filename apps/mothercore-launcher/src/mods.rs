//! The native mods `mothercore.exe` loads (`apps/mothercore/src/mods.rs`, `load_mods`): every `.dll` and
//! `.asi` in `<mothercore-root>\mods`, `<exe-dir>\mods` and `%LOCALAPPDATA%\mothercore\mods`, the first
//! of two with the same file name, none with `MOTHERCORE_NO_MODS=1`. Its loader takes a file by its
//! last extension only, so a mod is turned off here by renaming it to `<name>.off` (`x.asi.off`)
//! and back on by taking that away; the loader is not changed for it.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::paths::Layer;

/// What a turned-off mod's name ends with.
pub const OFF: &str = ".off";

/// The folders `mothercore.exe` (at `exe`) loads mods from, in its order: `<mothercore-root>\mods` (the
/// folder above `exe`'s), `<exe-dir>\mods`, `<local>\mothercore\mods` (`local`: `%LOCALAPPDATA%`).
pub fn dirs_of(exe: &Path, local: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(bin) = exe.parent() {
        if let Some(root) = bin.parent() {
            dirs.push(root.join("mods"));
        }
        dirs.push(bin.join("mods"));
    }
    if let Some(local) = local {
        dirs.push(local.join("mothercore").join("mods"));
    }
    dirs
}

/// The mod folders of `layer`'s `mothercore.exe`.
pub fn dirs(layer: &Layer) -> Vec<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    dirs_of(&layer.exe, local.as_deref())
}

/// The folder a new mod goes to, and the one Open shows: `mods` in the launcher/mothercore home
/// (`<package>\mods`, or `%LOCALAPPDATA%\mothercore\mods` for a build tree moved out of the repo).
/// That folder is one of the runtime loader's own mod directories, and it stays writable after the
/// `cd3ffa5` move of the launcher home outside the source tree.
pub fn main_dir(layer: &Layer) -> PathBuf {
    layer.home.join("mods")
}

/// Whether `name` is a mod's name as the loader takes it (`.dll`, `.asi`, any case).
pub fn is_mod_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    (lower.ends_with(".dll") || lower.ends_with(".asi")) && lower.len() > 4
}

/// A mod found in one of the folders.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mod {
    pub dir: PathBuf,
    /// The name it is loaded by (`x.asi`), without the `.off` of a mod turned off.
    pub name: String,
    pub on: bool,
    pub size: u64,
    /// Last written, in seconds since 1970.
    pub modified: Option<i64>,
    /// On, but not loaded: a mod of the same name in this folder (`Some`) comes first.
    pub shadowed_by: Option<PathBuf>,
}

impl Mod {
    /// The file as it is now (`x.asi` or `x.asi.off`).
    pub fn path(&self) -> PathBuf {
        self.dir.join(if self.on { self.name.clone() } else { format!("{}{OFF}", self.name) })
    }
}

/// The mods of `dirs`, in the loader's order (folder by folder, each by name); turned-off ones
/// with them. A folder that is not there has none.
pub fn list(dirs: &[PathBuf]) -> Vec<Mod> {
    let mut mods: Vec<Mod> = Vec::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else { continue };
        let mut found: Vec<Mod> = entries
            .flatten()
            .filter_map(|e| {
                let meta = e.metadata().ok().filter(std::fs::Metadata::is_file)?;
                let file = e.file_name().to_string_lossy().into_owned();
                let (name, on) = match file.len().checked_sub(OFF.len()).filter(|&n| file.is_char_boundary(n)) {
                    Some(n) if file[n..].eq_ignore_ascii_case(OFF) => (file[..n].to_owned(), false),
                    _ => (file, true),
                };
                if !is_mod_name(&name) {
                    return None;
                }
                let modified = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64);
                Some(Mod { dir: dir.clone(), name, on, size: meta.len(), modified, shadowed_by: None })
            })
            .collect();
        // Respect `load-order.txt` when present, falling back to name order.
        let order = mothercore_modman::read_order(dir);
        if order.is_empty() {
            found.sort_by_key(Mod::path);
        } else {
            let mut paths: Vec<PathBuf> = found.iter().map(Mod::path).collect();
            mothercore_modman::apply_order(&order, &mut paths);
            let rank = |p: &Path| paths.iter().position(|x| x == p).unwrap_or(usize::MAX);
            found.sort_by_key(|m| rank(&m.path()));
        }
        mods.append(&mut found);
    }
    for i in 0..mods.len() {
        if !mods[i].on {
            continue;
        }
        let first = mods[..i].iter().find(|m| m.on && m.name.eq_ignore_ascii_case(&mods[i].name)).map(|m| m.dir.clone());
        mods[i].shadowed_by = first;
    }
    mods
}

/// Known-mod catalog metadata (display name + any missing-dependency or conflict note).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CatalogNote {
    pub display_name: String,
    pub warning: Option<String>,
}

/// Scans `dirs` with `mothercore_modman::catalog::detect` and returns a map of lowercase mod file
/// name -> display name and compatibility warning (missing dependency, conflict, etc.).
pub fn catalog_notes(dirs: &[PathBuf]) -> std::collections::HashMap<String, CatalogNote> {
    let mut map = std::collections::HashMap::new();
    for dir in dirs {
        let (manual, _) = mothercore_modman::compat::profiles(dir);
        for m in mothercore_modman::catalog::detect(dir, &manual) {
            let key = m.file.to_ascii_lowercase();
            map.entry(key).or_insert_with(|| CatalogNote {
                display_name: m.name,
                warning: m.reason,
            });
        }
    }
    map
}

/// Turns `m` on or off: renamed to its name, or to its name with `.off`. A file already there
/// under the other name is not replaced.
pub fn set_on(m: &Mod, on: bool) -> std::io::Result<()> {
    if m.on == on {
        return Ok(());
    }
    let from = m.path();
    let to = Mod { on, ..m.clone() }.path();
    if to.exists() {
        return Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, format!("{} is already there", to.display())));
    }
    std::fs::rename(&from, &to)
}

/// One curated mod waiting in `<mothercore-root>\mods-available`: a folder of payload files, or a
/// single `.dll`/`.asi` in that folder. Nothing is downloaded by the launcher: a mod appears here
/// when its files were put there (by the user, or by an installer), and installing only copies
/// them into the mods folder, never over a file already there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Available {
    /// The folder name, or the file name for a single-file mod, as shown in the launcher.
    pub name: String,
    /// The payload files to copy (`x.asi`, ...), in name order.
    pub files: Vec<PathBuf>,
}

/// The folder curated mods wait in: beside the mods folder (`<mothercore-root>\mods-available`).
pub fn available_dir(layer: &Layer) -> PathBuf {
    main_dir(layer).parent().map(|p| p.join("mods-available")).unwrap_or_else(|| layer.home.join("mods-available"))
}

/// The curated mods in `dir`: each subfolder holding at least one `.dll`/`.asi`, and each such
/// file directly in `dir`, by name. A folder that is not there, or holds no payload, has none.
pub fn available(dir: &Path) -> Vec<Available> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out: Vec<Available> = Vec::new();
    for e in entries.flatten() {
        let path = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        if path.is_dir() {
            let mut files: Vec<PathBuf> = std::fs::read_dir(&path)
                .map(|rd| {
                    rd.flatten()
                        .map(|e| e.path())
                        .filter(|p| p.is_file() && p.file_name().is_some_and(|n| is_mod_name(&n.to_string_lossy())))
                        .collect()
                })
                .unwrap_or_default();
            files.sort();
            if !files.is_empty() {
                out.push(Available { name, files });
            }
        } else if is_mod_name(&name) {
            out.push(Available { name, files: vec![path] });
        }
    }
    out.sort_by_key(|a| a.name.to_ascii_lowercase());
    out
}

/// Copies `a`'s payload files into `into` (created if needed), replacing nothing: if any target
/// file, or its `.off`, is already there, the copy is refused before anything is written.
pub fn install(a: &Available, into: &Path) -> std::io::Result<()> {
    for f in &a.files {
        let Some(name) = f.file_name().map(|n| n.to_string_lossy().into_owned()) else { continue };
        if into.join(&name).exists() || into.join(format!("{name}{OFF}")).exists() {
            return Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, format!("{} is already there", into.join(&name).display())));
        }
    }
    std::fs::create_dir_all(into)?;
    for f in &a.files {
        if let Some(name) = f.file_name() {
            std::fs::copy(f, into.join(name))?;
        }
    }
    Ok(())
}

/// Whether every payload file of `a` is already among `installed` (on or turned off).
pub fn is_installed(a: &Available, installed: &[Mod]) -> bool {
    !a.files.is_empty()
        && a.files.iter().all(|f| {
            f.file_name().is_some_and(|n| {
                let n = n.to_string_lossy();
                installed.iter().any(|m| m.name.eq_ignore_ascii_case(&n))
            })
        })
}

/// A preloaded mod: downloaded from its own GitHub release, checked against a pinned size and
/// SHA-256, then put where that mod's own installer puts it for a Larp-family runner. The payloads
/// are the upstream authors' files, never bundled here.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PreloadKind {
    SixM,
    Kerosene,
    Vise,
    Rpc,
    Achievements,
}

pub struct Preload {
    pub kind: PreloadKind,
    pub name: &'static str,
    pub version: &'static str,
    pub url: &'static str,
    pub sha256: &'static str,
    pub size: u64,
    /// The download is a zip to unpack; without it, the download itself is the one file to place.
    pub archive: bool,
}

pub const PRELOADS: [Preload; 3] = [
    Preload {
        kind: PreloadKind::SixM,
        name: "SixM (multiplayer)",
        version: "p11.197",
        url: "https://github.com/traidy2222/sixm/releases/download/p11.197/sixm-mod-p11.zip",
        sha256: "56665340166dfb121aae83d0c6aa5d86560365139a299b8c0ae369f51537c3d7",
        size: 11_229_322,
        archive: true,
    },
    Preload {
        kind: PreloadKind::Kerosene,
        name: "Kerosene (mod menu)",
        version: "0.12.0-alpha",
        url: "https://github.com/ACDevkit/Kerosene/releases/download/v0.12.0-alpha/Kerosene-0.12.0-alpha-larp.zip",
        sha256: "cae30419f28cccc600ffda81b626aa2141324d5e43047840299684163c37ce50",
        size: 7_386_993,
        archive: true,
    },
    Preload {
        kind: PreloadKind::Vise,
        name: "VISE (script extender)",
        version: "0.6.0",
        url: "https://github.com/letilav0/VISE/releases/download/v0.6.0/VISE-Runner-Bundle-0.6.0-windows-x64.zip",
        sha256: "b4ca6e45c62f8eab523cbfc78bdc386831e7e908ee271f745964c14f002515ae",
        size: 5_943_331,
        archive: true,
    },
];

/// The name shown for `kind` (a card title, a failure line).
pub fn preload_name(kind: PreloadKind) -> &'static str {
    PRELOADS.iter().find(|p| p.kind == kind).map_or("?", |p| p.name)
}

/// SHA-256 of the `xinput1_4.dll` loader in Kerosene's zip and in VISE's (lowercase hex).
const KEROSENE_XINPUT_SHA: &str = "a186b0f93585a7c9a2561207bd9f362127dd94f3e9dc6ba9b7fcc0b34f196089";
const VISE_XINPUT_SHA: &str = "fa62bb04a4a504081a44ed9fe8e01d511fd8269d901040d8eb74477975e28ecb";

/// What an install may do with an `xinput1_4.dll` already beside the game: Kerosene's and VISE's
/// loaders both start the same ViceHook host, so either may stand in for the other; a file of any
/// other origin is never replaced.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Xinput {
    Place,
    AlreadyOurs,
    OtherLoader,
    Foreign,
}

pub fn xinput_decision(existing_sha: Option<&str>, ours: &str) -> Xinput {
    match existing_sha {
        None => Xinput::Place,
        Some(s) if s == ours => Xinput::AlreadyOurs,
        Some(s) if s == KEROSENE_XINPUT_SHA || s == VISE_XINPUT_SHA => Xinput::OtherLoader,
        Some(_) => Xinput::Foreign,
    }
}

/// Whether `kind`'s marker file is in place (installed from here, or put there by hand).
pub fn preload_installed(kind: PreloadKind, bin: &Path, mods_dir: &Path) -> bool {
    match kind {
        PreloadKind::SixM => mods_dir.join("sixm_host.dll").is_file() || mods_dir.join("sixm_host.dll.off").is_file(),
        PreloadKind::Kerosene => mods_dir.join("Kerosene.asi").is_file() || mods_dir.join("Kerosene.asi.off").is_file(),
        PreloadKind::Vise => bin.join("vise_core.dll").is_file(),
        PreloadKind::Rpc => rpc_exe(bin).is_file(),
        PreloadKind::Achievements => mods_dir.join("achievements.dll").is_file() || mods_dir.join("achievements.dll.off").is_file(),
    }
}

/// Where the preloaded Rich Presence bridge went.
pub fn rpc_exe(bin: &Path) -> PathBuf {
    bin.join("rpc").join("rpc_bridge.exe")
}

/// Starts the bridge if it is installed. It watches the game's logs and saves itself and keeps
/// running after this launcher closes, like its own installer's background start.
pub fn start_rpc(bin: &Path) {
    let exe = rpc_exe(bin);
    if exe.is_file()
        && let Some(dir) = exe.parent()
    {
        let _ = std::process::Command::new(&exe).current_dir(dir).spawn();
    }
}

fn copy_file(from: &Path, to: &Path) -> Result<()> {
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    std::fs::copy(from, to).with_context(|| format!("copying {} to {}", from.display(), to.display()))?;
    Ok(())
}

fn copy_tree(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to).with_context(|| format!("creating {}", to.display()))?;
    for entry in std::fs::read_dir(from).with_context(|| format!("reading {}", from.display()))? {
        let entry = entry.with_context(|| format!("reading {}", from.display()))?;
        let (src, dst) = (entry.path(), to.join(entry.file_name()));
        if src.is_dir() {
            copy_tree(&src, &dst)?;
        } else {
            std::fs::copy(&src, &dst).with_context(|| format!("copying {} to {}", src.display(), dst.display()))?;
        }
    }
    Ok(())
}

/// `p`'s download into `to`, checked against its pinned size and SHA-256 (a mismatch is removed).
fn fetch_pkg(p: &Preload, to: &Path, progress: &crate::update::Progress) -> Result<()> {
    let name = p.name;
    mothercore_net::download(p.url, to, |done, total| {
        if let Ok(mut g) = progress.lock() {
            *g = match total {
                Some(t) if t > 0 => format!("{name}: {} / {} MB", done >> 20, (t >> 20).max(1)),
                _ => format!("{name}: {} MB", done >> 20),
            };
        }
    })
    .with_context(|| format!("download of {}", p.url))?;
    let len = std::fs::metadata(to)?.len();
    let got = mothercore_net::sha256_file(to)?;
    if len != p.size || got != p.sha256 {
        let _ = std::fs::remove_file(to);
        bail!("{} is not the file expected (SHA-256 {got}, {len} bytes)", p.url);
    }
    Ok(())
}

/// The loader at `from` beside the game, unless a file of unknown origin is there: that one is
/// another mod's and is never replaced (the install refuses before anything is placed).
fn place_xinput(bin: &Path, from: &Path, ours: &str, lines: &mut Vec<String>) -> Result<()> {
    let dest = bin.join("xinput1_4.dll");
    let existing = dest.is_file().then(|| mothercore_net::sha256_file(&dest).ok()).flatten();
    match xinput_decision(existing.as_deref(), ours) {
        Xinput::Place => {
            copy_file(from, &dest)?;
            lines.push(format!("xinput1_4.dll (mod loader) in {}", bin.display()));
        }
        Xinput::AlreadyOurs => lines.push("xinput1_4.dll loader already in place".into()),
        Xinput::OtherLoader => lines.push("xinput1_4.dll loader already in place (the other preloaded mod's; both start the same ViceHook host)".into()),
        Xinput::Foreign => bail!(
            "{} is already there and is not a loader this launcher installed (another mod's?): remove it first, nothing was installed",
            dest.display()
        ),
    }
    Ok(())
}

/// `ViceHook.dll` into the mods folder, unless a different build is already there (kept, and said).
fn place_vicehook(from: &Path, mods_dir: &Path, lines: &mut Vec<String>) -> Result<()> {
    let dest = mods_dir.join("ViceHook.dll");
    if !dest.is_file() {
        copy_file(from, &dest)?;
        lines.push(format!("ViceHook.dll in {}", mods_dir.display()));
    } else if mothercore_net::sha256_file(&dest).ok() == mothercore_net::sha256_file(from).ok() {
        lines.push("ViceHook.dll already in place".into());
    } else {
        lines.push("ViceHook.dll already there (another build): kept".into());
    }
    Ok(())
}

/// Downloads `kind`, checks it, and puts its files where its own installer puts them for a
/// Larp-family runner (`bin`: the folder of `mothercore.exe`; `mods_dir`: the mods folder).
/// Entry files land switched off (`.off`): nothing runs until the user turns the mod on in the
/// Mods list. The lines say what was placed.
pub fn install_preload(kind: PreloadKind, bin: &Path, mods_dir: &Path, progress: &crate::update::Progress) -> Result<Vec<String>> {
    let p = PRELOADS.iter().find(|p| p.kind == kind).context("unknown preloaded mod")?;
    let slug = match kind {
        PreloadKind::SixM => "sixm",
        PreloadKind::Kerosene => "kerosene",
        PreloadKind::Vise => "vise",
        PreloadKind::Rpc => "rpc",
        PreloadKind::Achievements => "achievements",
    };
    std::fs::create_dir_all(mods_dir).with_context(|| format!("creating {}", mods_dir.display()))?;
    std::fs::create_dir_all(bin).with_context(|| format!("creating {}", bin.display()))?;
    if let Ok(mut g) = progress.lock() {
        *g = format!("{} {}: downloading", p.name, p.version);
    }
    let temp = std::env::temp_dir().join(format!("mothercore-preload-{slug}"));
    let _ = std::fs::remove_dir_all(&temp);
    std::fs::create_dir_all(&temp).with_context(|| format!("creating {}", temp.display()))?;
    let finish = |lines: Result<Vec<String>>| {
        let _ = std::fs::remove_dir_all(&temp);
        lines
    };
    let pkg = temp.join("pkg.dat");
    if let Err(e) = fetch_pkg(p, &pkg, progress) {
        return finish(Err(e));
    }
    let x = if p.archive {
        let x = temp.join("x");
        if let Err(e) = mothercore_net::unzip(&pkg, &x, &[]) {
            return finish(Err(e));
        }
        x
    } else {
        temp.clone()
    };
    let mut lines: Vec<String> = Vec::new();
    let placed = (|| -> Result<()> {
        match kind {
            PreloadKind::SixM => {
                copy_file(&x.join("sixm.dll"), &mods_dir.join("sixm.dll.off"))?;
                copy_file(&x.join("sixm_host.dll"), &mods_dir.join("sixm_host.dll.off"))?;
                lines.push(format!("sixm.dll and sixm_host.dll in {} (off: turn them on in the Mods list below)", mods_dir.display()));
            }
            PreloadKind::Kerosene => {
                place_xinput(bin, &x.join("bin").join("xinput1_4.dll"), KEROSENE_XINPUT_SHA, &mut lines)?;
                place_vicehook(&x.join("mods").join("ViceHook.dll"), mods_dir, &mut lines)?;
                copy_file(&x.join("mods").join("Kerosene.asi"), &mods_dir.join("Kerosene.asi.off"))?;
                copy_tree(&x.join("mods").join("Kerosene"), &mods_dir.join("Kerosene"))?;
                if bin.join("SDL3.dll").is_file() {
                    lines.push("SDL3.dll already beside the game: kept".into());
                } else {
                    copy_file(&x.join("sdl3").join("SDL3.dll"), &bin.join("SDL3.dll"))?;
                    lines.push(format!("SDL3.dll in {}", bin.display()));
                }
                lines.push(format!("Kerosene {} in {} (menu off: turn Kerosene on in the Mods list below)", p.version, mods_dir.display()));
            }
            PreloadKind::Vise => {
                let root = x.join("VISE-Runner-Bundle-0.6.0-windows-x64");
                place_xinput(bin, &root.join("xinput1_4.dll"), VISE_XINPUT_SHA, &mut lines)?;
                copy_file(&root.join("vise_core.dll"), &bin.join("vise_core.dll"))?;
                copy_tree(&root.join("profiles"), &bin.join("profiles"))?;
                copy_tree(&root.join("plugins"), &bin.join("plugins"))?;
                copy_tree(&root.join("scripts"), &bin.join("scripts"))?;
                place_vicehook(&root.join("ViceHook.dll"), mods_dir, &mut lines)?;
                lines.push(format!("VISE {} beside the game (vise_core.dll, profiles, plugins, scripts)", p.version));
            }
            PreloadKind::Rpc => {
                let rpc = bin.join("rpc");
                std::fs::create_dir_all(&rpc)?;
                for f in ["rpc_bridge.exe", "config.json", "places.json"] {
                    copy_file(&x.join(f), &rpc.join(f))?;
                }
                if bin.join("scripts").is_dir() {
                    copy_file(&x.join("scripts").join("discord_rpc.luau"), &bin.join("scripts").join("discord_rpc.luau"))?;
                    lines.push("discord_rpc.luau in scripts (VISE live data)".into());
                } else {
                    lines.push("No VISE scripts folder beside the game: the bridge runs in fallback mode (saves + play.log)".into());
                }
                lines.push(format!("{} {} in {}", p.name, p.version, rpc.display()));
            }
            PreloadKind::Achievements => {
                copy_file(&x.join("pkg.dat"), &mods_dir.join("achievements.dll.off"))?;
                lines.push(format!("achievements.dll in {} (off: turn it on in the Mods list below)", mods_dir.display()));
            }
        }
        Ok(())
    })();
    finish(placed.map(|()| lines))
}

/// A mod that did not load in a game, as `play.log` says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    /// Its file, where the log line names it.
    pub path: Option<PathBuf>,
    /// The name it went by (the file's name without its extension).
    pub stem: String,
    /// Windows' error.
    pub code: u32,
}

/// Escape sequences (colours) out of a log line.
fn plain(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            for c in chars.by_ref() {
                if c.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// The mods that did not load, from `play.log`'s text: the loader's warning
/// (`mod failed to load mod_name=x path=... error=126`) and its line for the player
/// (`Mod x did not load (Windows error 126): running without it.`), the same mod once.
pub fn failures(log: &str) -> Vec<Failure> {
    let mut out: Vec<Failure> = Vec::new();
    for line in log.lines() {
        let line = plain(line);
        let found = if let Some(at) = line.find("mod failed to load") {
            let rest = &line[at..];
            let field = |name: &str| rest.find(&format!(" {name}=")).map(|i| &rest[i + name.len() + 2..]);
            let stem = field("mod_name").map(|v| v.split(" path=").next().unwrap_or(v).trim().to_owned());
            let path = field("path").map(|v| PathBuf::from(v.split(" error=").next().unwrap_or(v).trim()));
            let code = field("error").and_then(|v| v.split_whitespace().next()).and_then(|v| v.parse().ok());
            match (stem, code) {
                (Some(stem), Some(code)) => Some(Failure { path, stem, code }),
                _ => None,
            }
        } else if let Some(rest) = line.strip_prefix("Mod ")
            && let Some((stem, after)) = rest.split_once(" did not load (Windows error ")
        {
            after.split(')').next().and_then(|c| c.trim().parse().ok()).map(|code| Failure { path: None, stem: stem.to_owned(), code })
        } else {
            None
        };
        let Some(f) = found else { continue };
        if let Some(same) = out.iter_mut().find(|o| o.stem == f.stem && o.code == f.code && (o.path.is_none() || f.path.is_none() || o.path == f.path)) {
            if same.path.is_none() {
                same.path = f.path;
            }
        } else {
            out.push(f);
        }
    }
    out
}

/// The failure of `m` in `failures`: by its path, else by its name where the line has no path.
pub fn failure_of<'a>(m: &Mod, failures: &'a [Failure]) -> Option<&'a Failure> {
    if !m.on || m.shadowed_by.is_some() {
        return None;
    }
    let path = m.path();
    let stem = Path::new(&m.name).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let same = |p: &Path| {
        let text = |p: &Path| p.to_string_lossy().trim_start_matches(r"\\?\").to_ascii_lowercase();
        text(p) == text(&path)
    };
    failures.iter().find(|f| match &f.path {
        Some(p) => same(p),
        None => f.stem.eq_ignore_ascii_case(&stem),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mothercore-launcher-mods-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn xinput_slot_takes_no_unknown_file() {
        assert_eq!(xinput_decision(None, KEROSENE_XINPUT_SHA), Xinput::Place);
        assert_eq!(xinput_decision(Some(KEROSENE_XINPUT_SHA), KEROSENE_XINPUT_SHA), Xinput::AlreadyOurs);
        assert_eq!(xinput_decision(Some(VISE_XINPUT_SHA), KEROSENE_XINPUT_SHA), Xinput::OtherLoader);
        assert_eq!(xinput_decision(Some(VISE_XINPUT_SHA), VISE_XINPUT_SHA), Xinput::AlreadyOurs);
        assert_eq!(xinput_decision(Some("00"), KEROSENE_XINPUT_SHA), Xinput::Foreign);
    }

    #[test]
    fn a_preloaded_mod_is_installed_when_its_marker_is_there() {
        let d = scratch("preload");
        let (bin, mods_dir) = (d.join("bin"), d.join("mods"));
        for k in [PreloadKind::SixM, PreloadKind::Kerosene, PreloadKind::Vise, PreloadKind::Rpc, PreloadKind::Achievements] {
            assert!(!preload_installed(k, &bin, &mods_dir), "{k:?}");
        }
        std::fs::create_dir_all(&mods_dir).unwrap();
        std::fs::write(mods_dir.join("sixm_host.dll.off"), b"x").unwrap();
        std::fs::create_dir_all(bin.join("rpc")).unwrap();
        std::fs::write(rpc_exe(&bin), b"x").unwrap();
        assert!(preload_installed(PreloadKind::SixM, &bin, &mods_dir));
        assert!(preload_installed(PreloadKind::Rpc, &bin, &mods_dir));
        assert!(!preload_installed(PreloadKind::Vise, &bin, &mods_dir));
        assert!(!preload_installed(PreloadKind::Kerosene, &bin, &mods_dir));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn new_mods_go_to_the_home_mods_folder() {
        let d = scratch("main-dir");
        let layer = Layer {
            exe: d.join("src").join("target").join("release").join("mothercore.exe"),
            bin: d.join("src").join("target").join("release"),
            home: d.join("local-mothercore"),
        };
        assert_eq!(main_dir(&layer), d.join("local-mothercore").join("mods"));
        assert_eq!(available_dir(&layer), d.join("local-mothercore").join("mods-available"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_folders_are_the_loaders_in_its_order() {
        let dirs = dirs_of(Path::new(r"C:\Mothercore\bin\mothercore.exe"), Some(Path::new(r"C:\Users\u\AppData\Local")));
        assert_eq!(
            dirs,
            vec![PathBuf::from(r"C:\Mothercore\mods"), PathBuf::from(r"C:\Mothercore\bin\mods"), PathBuf::from(r"C:\Users\u\AppData\Local\mothercore\mods")]
        );
        assert_eq!(dirs_of(Path::new(r"C:\Mothercore\bin\mothercore.exe"), None).len(), 2);
    }

    #[test]
    fn mods_are_listed_on_and_off_by_folder_and_name_and_other_files_left_out() {
        let d = scratch("list");
        let (a, b) = (d.join("root"), d.join("bin"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(a.join("zeta.asi"), b"12345").unwrap();
        std::fs::write(a.join("Alpha.DLL"), b"1").unwrap();
        std::fs::write(a.join("beta.asi.off"), b"12").unwrap();
        std::fs::write(a.join("readme.txt"), b"").unwrap();
        std::fs::write(a.join("notes.off"), b"").unwrap();
        std::fs::write(a.join(".dll"), b"").unwrap();
        std::fs::create_dir_all(a.join("sub.dll")).unwrap();
        std::fs::write(b.join("zeta.asi"), b"1").unwrap();
        std::fs::write(b.join("gamma.asi"), b"1").unwrap();
        let mods = list(&[a.clone(), b.clone(), d.join("missing")]);
        let names: Vec<(&str, bool)> = mods.iter().map(|m| (m.name.as_str(), m.on)).collect();
        assert_eq!(names, [("Alpha.DLL", true), ("beta.asi", false), ("zeta.asi", true), ("gamma.asi", true), ("zeta.asi", true)]);
        assert_eq!(mods[2].size, 5);
        assert!(mods[2].modified.is_some());
        assert_eq!(mods[1].path(), a.join("beta.asi.off"));
        // The second zeta.asi is not loaded: the first folder's comes first.
        assert_eq!(mods[4].shadowed_by.as_deref(), Some(a.as_path()));
        assert!(mods[..4].iter().all(|m| m.shadowed_by.is_none()));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_mod_turned_off_is_renamed_to_off_and_back_and_nothing_is_replaced() {
        let d = scratch("rename");
        std::fs::write(d.join("x.asi"), b"mod").unwrap();
        let m = list(std::slice::from_ref(&d)).remove(0);
        set_on(&m, false).unwrap();
        assert!(!d.join("x.asi").exists() && d.join("x.asi.off").is_file());
        let off = list(std::slice::from_ref(&d)).remove(0);
        assert!(!off.on && off.name == "x.asi");
        set_on(&off, true).unwrap();
        assert!(d.join("x.asi").is_file() && !d.join("x.asi.off").exists());
        // Turning off over an `.off` already there: refused, both kept.
        std::fs::write(d.join("x.asi.off"), b"other").unwrap();
        let both = list(std::slice::from_ref(&d));
        let on = both.iter().find(|m| m.on).unwrap();
        assert!(set_on(on, false).is_err());
        assert_eq!(std::fs::read(d.join("x.asi")).unwrap(), b"mod");
        assert_eq!(std::fs::read(d.join("x.asi.off")).unwrap(), b"other");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn failures_are_read_from_the_loaders_lines() {
        let log = "2026-12-11T10:00:00.000000Z  INFO mothercore::mods: mod loaded mod_name=good path=C:\\C\\mods\\good.asi\n\
                   2026-12-11T10:00:00.000000Z  WARN mothercore::mods: mod failed to load mod_name=bad one path=C:\\My Games\\C\\mods\\bad one.dll error=193\n\
                   Mod bad one did not load (Windows error 193): running without it.\n\
                   Mod other did not load (Windows error 126): running without it.\n\
                   \u{1b}[2m2026\u{1b}[0m \u{1b}[33m WARN\u{1b}[0m \u{1b}[2mmothercore::mods\u{1b}[0m: mod failed to load \u{1b}[3mmod_name\u{1b}[0m\u{1b}[2m=\u{1b}[0mcolour \u{1b}[3mpath\u{1b}[0m\u{1b}[2m=\u{1b}[0mD:\\m\\colour.asi \u{1b}[3merror\u{1b}[0m\u{1b}[2m=\u{1b}[0m5\n";
        let f = failures(log);
        assert_eq!(
            f,
            vec![
                Failure { path: Some(PathBuf::from(r"C:\My Games\C\mods\bad one.dll")), stem: "bad one".into(), code: 193 },
                Failure { path: None, stem: "other".into(), code: 126 },
                Failure { path: Some(PathBuf::from(r"D:\m\colour.asi")), stem: "colour".into(), code: 5 },
            ]
        );
        let m = |dir: &str, name: &str| Mod { dir: PathBuf::from(dir), name: name.into(), on: true, size: 1, modified: None, shadowed_by: None };
        assert_eq!(failure_of(&m(r"C:\My Games\C\mods", "Bad One.dll"), &f).map(|f| f.code), Some(193));
        assert_eq!(failure_of(&m(r"C:\elsewhere", "bad one.dll"), &f), None, "another file of the name");
        assert_eq!(failure_of(&m(r"C:\x", "other.asi"), &f).map(|f| f.code), Some(126), "by name where no path is given");
        assert_eq!(failure_of(&m(r"C:\x", "good.asi"), &f), None);
        assert_eq!(failure_of(&Mod { on: false, ..m(r"C:\x", "other.asi") }, &f), None, "turned off since");
    }

    #[test]
    fn curated_mods_are_found_and_installed_without_replacing_anything() {
        let d = scratch("available");
        let avail = d.join("mods-available");
        std::fs::create_dir_all(avail.join("cool-mod")).unwrap();
        std::fs::write(avail.join("cool-mod").join("x.asi"), b"mod").unwrap();
        std::fs::write(avail.join("cool-mod").join("readme.txt"), b"not a payload").unwrap();
        std::fs::write(avail.join("single.dll"), b"one").unwrap();
        std::fs::create_dir_all(avail.join("empty")).unwrap();
        let found = available(&avail);
        let names: Vec<&str> = found.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["cool-mod", "single.dll"]);
        assert_eq!(found[0].files.len(), 1);
        let into = d.join("mods");
        std::fs::create_dir_all(&into).unwrap();
        std::fs::write(into.join("x.asi.off"), b"keep").unwrap();
        // An `.off` of the same name is already there: refused, and nothing copied.
        assert!(install(&found[0], &into).is_err());
        assert!(!into.join("x.asi").exists());
        std::fs::remove_file(into.join("x.asi.off")).unwrap();
        install(&found[0], &into).unwrap();
        assert_eq!(std::fs::read(into.join("x.asi")).unwrap(), b"mod");
        assert!(is_installed(&found[0], &list(std::slice::from_ref(&into))));
        assert!(!is_installed(&found[1], &list(&[into])));
        let _ = std::fs::remove_dir_all(&d);
    }
}
