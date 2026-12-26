//! The Mothercore animated Cyber-Glass launcher library (embeddable inside `mothercore.exe`
//! or built standalone as `mothercore-launcher.exe`).

mod deps;
mod mods;
mod optiscaler;
mod options;
mod paths;
mod play;
mod profiles;
pub mod recommend;
mod services;
mod settings;
mod system;
mod texts;
mod theme;
mod theme_fx;
mod tray;
mod ui;
mod update;

/// Runs the native animated Mothercore Launcher window (or its CLI flags `--dry-run`, `--update`,
/// `--get-deps`).
pub fn run_launcher(args: &[String]) -> eframe::Result<()> {
    let lang = args.iter().position(|a| a == "--lang").and_then(|i| args.get(i + 1)).cloned();
    let page = args.iter().position(|a| a == "--page").and_then(|i| args.get(i + 1)).and_then(|p| p.parse::<usize>().ok());
    let root = paths::Root::find();
    if args.iter().any(|a| a == "--dry-run") {
        std::process::exit(dry_run(&root));
    }
    if args.iter().any(|a| a == "--update") {
        std::process::exit(update_now(&root));
    }
    if args.iter().any(|a| a == "--get-deps") {
        std::process::exit(get_deps(&root));
    }
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([1100.0, first_height(screen_height())])
            .with_min_inner_size([840.0, 580.0])
            .with_title("Mothercore")
            .with_icon(std::sync::Arc::new(ui::window_icon())),
        centered: true,
        ..Default::default()
    };
    eframe::run_native(
        "Mothercore",
        options,
        Box::new(move |cc| {
            let app = ui::App::new(root, lang, page);
            ui::fonts(&cc.egui_ctx, app.chinese());
            let theme = app.theme().to_owned();
            ui::style(&cc.egui_ctx, &theme);
            Ok(Box::new(app))
        }),
    )
}

/// The window's first height in points: 840 where the screen has the room for it with the title
/// bar and the taskbar (the window is centred by its inner height, so it needs about 160 points of
/// the screen's besides its own), else the 760 it began with. A screen that is not known gets 760.
fn first_height(screen_h: f32) -> f32 {
    if screen_h >= 1000.0 { 840.0 } else { 760.0 }
}

/// The primary screen's height in points (pixels at 96 DPI): its pixels taken back by the screen's
/// scale, whether or not Windows scales this process's coordinates for it. 0 where Windows gives none.
fn screen_height() -> f32 {
    use windows_sys::Win32::Graphics::Gdi::{GetDC, GetDeviceCaps, LOGPIXELSY, ReleaseDC};
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CYSCREEN};
    // SAFETY: plain queries: the screen's height, and the DPI of the screen's own device context
    // (taken and given back here).
    unsafe {
        let pixels = GetSystemMetrics(SM_CYSCREEN);
        let dc = GetDC(std::ptr::null_mut());
        let dpi = if dc.is_null() { 96 } else { GetDeviceCaps(dc, LOGPIXELSY as i32) };
        if !dc.is_null() {
            ReleaseDC(std::ptr::null_mut(), dc);
        }
        if pixels > 0 && dpi > 0 { pixels as f32 * 96.0 / dpi as f32 } else { 0.0 }
    }
}

/// Entrypoint when embedded inside `mothercore.exe` and double-clicked with no arguments:
/// detaches any auto-spawned Explorer console window so only the animated Cyber-Glass UI appears.
pub fn run_embedded() -> anyhow::Result<()> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Console::{
            FreeConsole, GetConsoleProcessList, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetStdHandle,
        };
        let mut pids = [0u32; 4];
        // SAFETY: queries how many processes share this console; if only we own it (double-click
        // from Explorer), free it and clear the now-detached standard handles so child spawns
        // never fail DuplicateHandle with ERROR_NOT_SUPPORTED (os error 50).
        let count = unsafe { GetConsoleProcessList(pids.as_mut_ptr(), pids.len() as u32) };
        if count <= 1 {
            // SAFETY: detaching our own unshared console and nulling stale handles.
            unsafe {
                FreeConsole();
                SetStdHandle(STD_INPUT_HANDLE, std::ptr::null_mut());
                SetStdHandle(STD_OUTPUT_HANDLE, std::ptr::null_mut());
                SetStdHandle(STD_ERROR_HANDLE, std::ptr::null_mut());
            }
        }
    }
    run_launcher(&[]).map_err(|e| anyhow::anyhow!("launcher window failed: {e}"))
}

fn dry_run(root: &paths::Root) -> i32 {
    use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
    // SAFETY: the parent's console, if it has one.
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
    let s = settings::Settings::load(&root.ini());
    let Some(layer) = &root.layer else {
        println!("mothercore.exe not found (bin\\mothercore.exe, or mothercore.exe beside the launcher)");
        return 1;
    };
    if paths::game_exe(s.get("game_dir")) != paths::GameExe::Ok {
        println!("game folder not set or wrong in {}", root.ini().display());
        return 1;
    }
    if let Some(id) = paths::title_id(s.get("game_dir")) {
        // What a Play writes, in the three files it writes it to (the Ultra quality levels and the
        // mouse included).
        let (file, _menu) = play::file_choices(&s, Some(layer));
        let controls = play::controls_choices(&s);
        let data = layer.home.join("data").join(&id);
        for (path, values) in [(data.join("settings.ini"), &file), (options::controls_path(layer), &controls)] {
            for (k, v) in values {
                println!("{}: {k} = {v}", path.display());
            }
        }
    }
    let id = paths::title_id(s.get("game_dir"));
    for (k, v) in play::environment(&s, layer, id.is_some(), &paths::stamp_now()) {
        println!("{k}={v}");
    }
    println!("{} {}", layer.exe.display(), play::arguments(&s).join(" "));
    println!("log: {}", layer.home.join("logs").join("play.log").display());
    0
}

fn update_now(root: &paths::Root) -> i32 {
    use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
    // SAFETY: the parent's console, if it has one.
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
    if !root.packaged {
        println!("not a release folder (no bin\\mothercore.exe beside the launcher)");
        return 1;
    }
    let release = match update::latest() {
        Ok(Some(r)) => r,
        Ok(None) => {
            println!("no release found");
            return 1;
        }
        Err(e) => {
            println!("check failed: {e:#}");
            return 1;
        }
    };
    let mine = update::order_of(&root.version);
    println!("installed {}, latest {}", root.version, release.version_text());
    if !mine.is_some_and(|m| release.order > m) {
        println!("up to date");
        return 0;
    }
    let progress: update::Progress = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    match update::install(root, &release, &progress) {
        Ok(()) => {
            println!("updated to {}", release.version_text());
            0
        }
        Err(e) => {
            println!("update failed: {e:#}");
            1
        }
    }
}

fn get_deps(root: &paths::Root) -> i32 {
    use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
    // SAFETY: the parent's console, if it has one.
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
    let Some(layer) = &root.layer else {
        println!("mothercore.exe not found");
        return 1;
    };
    let mut sets = vec![deps::Set::Agility, deps::Set::Fsr];
    if system::has_nvidia() {
        sets.push(deps::Set::Dlss);
    }
    let progress: update::Progress = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let mut failed = 0;
    for set in sets {
        match deps::install(&layer.bin, set, &progress) {
            Ok(lines) => lines.iter().for_each(|l| println!("{l}")),
            Err(e) => {
                failed += 1;
                println!("{set:?}: FAILED - {e:#}");
            }
        }
    }
    i32::from(failed > 0)
}

#[cfg(test)]
mod tests {
    use super::first_height;

    #[test]
    fn the_window_is_taller_only_where_the_screen_has_the_room() {
        // Not known, a 1080p screen at 125 % (864 points) and a 1440p one at 150 % (960): as it was.
        assert_eq!(first_height(0.0), 760.0);
        assert_eq!(first_height(864.0), 760.0);
        assert_eq!(first_height(960.0), 760.0);
        // 1080p at 100 %, 1440p and more: taller, with the room left for the title bar and the taskbar.
        assert_eq!(first_height(1080.0), 840.0);
        assert_eq!(first_height(1440.0), 840.0);
        // The room it needs: centred by its inner height, 31 points of title bar, 48 of taskbar.
        for screen in [1000.0_f32, 1080.0, 1440.0] {
            assert!((screen - 840.0) / 2.0 + 840.0 + 31.0 <= screen - 48.0, "{screen}");
        }
    }
}
