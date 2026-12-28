//! The desktop's input method (fcitx, ibus) under Wine/Proton, and why the
//! game's keys should not go through it.
//!
//! Wine's X11 driver hands every key of a window to the X input method named
//! by `XMODIFIERS` and waits for it to answer before Windows code sees the
//! key (in messages or `GetAsyncKeyState`). Each step of that needs the
//! window's thread to process messages, which the game does once a frame. At
//! a low frame rate a held key's repeats arrive faster than they are handled,
//! and every later key, including a release, waits behind them. The mouse
//! does not go through that path.
//!
//! The game window needs no input method, so [`settle`] writes Wine's per-app
//! `UseXIM` registry setting off for this program (`HKCU\Software\Wine\
//! AppDefaults\<exe>\X11 Driver`). Wine's X11 driver reads it once, when the
//! process first uses a window. Call [`settle`] before anything creates a
//! window or asks for a key.
//!
//! Input methods implemented inside libX11 itself (`XMODIFIERS` unset,
//! `@im=none`, `@im=local`) hold nothing back and are left alone.
//! `MOTHERCORE_IME_DETACH=0` keeps the desktop input method.

use std::ffi::OsStr;

use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, FILETIME};
use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, KEY_QUERY_VALUE, REG_SZ, RRF_RT_REG_SZ, RegCloseKey, RegDeleteKeyValueW,
    RegGetValueW, RegOpenKeyExW, RegQueryInfoKeyW, RegSetKeyValueW,
};

/// Wine's per-user settings key under `HKEY_CURRENT_USER`.
const WINE_KEY: &str = r"Software\Wine";
const VALUE: &str = "UseXIM";
/// Written value: Wine reads the first letter as off, the rest marks it as
/// ours so that a value the player set is never touched.
const OURS: &str = "n (mothercore)";

/// What [`settle`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Settled {
    /// Nothing to do: not Wine, no external input method, or detached by the user.
    Left,
    /// Keys no longer go through the desktop input method.
    Off,
    /// They do until the next start: Wine's X11 driver was already loaded in
    /// this process (it may have read its settings before our value was written).
    NextStart,
    /// Our value was taken back; a loaded X11 driver may keep it until next start.
    BackNextStart,
    /// The player's own `UseXIM` setting stands.
    Players,
    /// The player's setting was restored; a loaded driver may keep our value until next start.
    PlayersNextStart,
    /// The registry could not be written (Win32 error code).
    Failed(u32),
}

impl Settled {
    /// Says in the log what was decided.
    pub fn log(self) {
        match self {
            Self::Left => {}
            Self::Off => tracing::info!(
                "keyboard: the desktop input method is off for the game, so held keys cannot delay later ones \
                 (MOTHERCORE_IME_DETACH=0 leaves it on)"
            ),
            Self::NextStart => tracing::warn!(
                "keyboard: the desktop input method is off for the game from the next start on; until then held \
                 keys may delay later ones at a low frame rate"
            ),
            Self::BackNextStart => tracing::warn!(
                "keyboard: the desktop input method is on again for the game from the next start on; until then \
                 it may stay off"
            ),
            Self::Players => tracing::info!("keyboard: UseXIM is set in Wine's registry and is left as it is"),
            Self::PlayersNextStart => tracing::warn!(
                "keyboard: the player's UseXIM setting is restored from the next start on; until then the driver \
                 may keep Mothercore's previous setting"
            ),
            Self::Failed(error) => tracing::warn!(
                error,
                "keyboard: the desktop input method setting could not be updated for the game; at a low frame \
                 rate held keys may delay later ones if it remains on. Start the game with XMODIFIERS=@im=none \
                 to avoid it"
            ),
        }
    }
}

/// Whether the game window should go without an input method (always, unless
/// `MOTHERCORE_IME_DETACH=0`).
fn detached_by(asked: Option<&str>) -> bool {
    asked.map(str::trim) != Some("0")
}

/// The external input method program named by `XMODIFIERS` (for example
/// `fcitx` from `@im=fcitx`), or `None` when keys stay inside libX11.
fn external_im(modifiers: Option<&str>) -> Option<&str> {
    let (_, rest) = modifiers?.split_once("@im=")?;
    let name = rest.split('@').next().unwrap_or_default().trim();
    (!matches!(name, "" | "none" | "local")).then_some(name)
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn ticks(time: FILETIME) -> u64 {
    (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
}

/// Reads `VALUE` under `key`; `None` when the value is absent. Text longer
/// than the buffer reads as empty, which is never taken as ours.
fn read_value(key: &str) -> Option<String> {
    let (key, value) = (wide(key), wide(VALUE));
    let mut text = [0u16; 64];
    let mut bytes = std::mem::size_of_val(&text) as u32;
    // SAFETY: zero-ended names and a live buffer of `bytes` bytes.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            text.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    match status {
        ERROR_FILE_NOT_FOUND => None,
        ERROR_SUCCESS => Some(String::from_utf16_lossy(
            text.split(|&c| c == 0).next().unwrap_or_default(),
        )),
        _ => Some(String::new()),
    }
}

/// When `VALUE` under `key` last changed, as FILETIME ticks; `u64::MAX` when
/// that cannot be read.
fn last_written_ticks(key: &str) -> u64 {
    use std::ptr::{null, null_mut};
    let key = wide(key);
    let mut open = null_mut();
    let mut time = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    // SAFETY: a zero-ended key name and a handle to write.
    if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, key.as_ptr(), 0, KEY_QUERY_VALUE, &mut open) } != ERROR_SUCCESS {
        return u64::MAX;
    }
    // SAFETY: the key just opened (closed here) and a time to write.
    let status = unsafe {
        let s = RegQueryInfoKeyW(
            open,
            null_mut(),
            null_mut(),
            null(),
            null_mut(),
            null_mut(),
            null_mut(),
            null_mut(),
            null_mut(),
            null_mut(),
            null_mut(),
            &mut time,
        );
        RegCloseKey(open);
        s
    };
    if status == ERROR_SUCCESS { ticks(time) } else { u64::MAX }
}

fn write_value(key: &str) -> Result<(), u32> {
    let (key, value, text) = (wide(key), wide(VALUE), wide(OURS));
    // SAFETY: zero-ended names and text, live through the call.
    let status = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            value.as_ptr(),
            REG_SZ,
            text.as_ptr().cast(),
            std::mem::size_of_val(text.as_slice()) as u32,
        )
    };
    if status == ERROR_SUCCESS { Ok(()) } else { Err(status) }
}

fn delete_value(key: &str) -> Result<(), u32> {
    let (key, value) = (wide(key), wide(VALUE));
    // SAFETY: zero-ended names, live through the call.
    let status = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), value.as_ptr()) };
    if status == ERROR_SUCCESS || status == ERROR_FILE_NOT_FOUND {
        Ok(())
    } else {
        Err(status)
    }
}

/// Whether Wine's X11 driver is already loaded in this process (it reads
/// `UseXIM` once, when first used).
fn wine_driver_loaded() -> bool {
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    // SAFETY: a zero-ended module name.
    unsafe { !GetModuleHandleW(wide("winex11.drv").as_ptr()).is_null() }
}

/// When this process began, as FILETIME ticks, if Windows tells us.
fn process_started() -> Option<u64> {
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    let mut started = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    let mut ended = started;
    let mut kernel = started;
    let mut user = started;
    // SAFETY: the current process handle and four FILETIME outputs.
    let ok = unsafe { GetProcessTimes(GetCurrentProcess(), &mut started, &mut ended, &mut kernel, &mut user) };
    (ok != 0).then(|| ticks(started))
}

/// [`settle`] against the Wine settings at `wine` (a test passes its own
/// key). `want`: the window should go without an input method.
/// `driver_since`: the process start time when `winex11.drv` is already
/// loaded, else `None`.
fn settle_in(wine: &str, exe: &str, want: bool, driver_since: Option<u64>) -> Settled {
    let app_key = format!(r"{wine}\AppDefaults\{exe}\X11 Driver");
    let global_key = format!(r"{wine}\X11 Driver");
    let current = read_value(&app_key);
    let ours = current.as_deref() == Some(OURS);
    // A player's global setting appears: do not shadow it with our app override.
    let player_global = want && (ours || current.is_none()) && read_value(&global_key).is_some();
    if !want || player_global {
        if !ours {
            return if player_global { Settled::Players } else { Settled::Left };
        }
        return match delete_value(&app_key) {
            Err(error) => Settled::Failed(error),
            Ok(()) if player_global && driver_since.is_some() => Settled::PlayersNextStart,
            Ok(()) if player_global => Settled::Players,
            Ok(()) if driver_since.is_some() => Settled::BackNextStart,
            Ok(()) => Settled::Left,
        };
    }
    if !ours {
        if current.is_some() {
            return Settled::Players;
        }
        if let Err(error) = write_value(&app_key) {
            return Settled::Failed(error);
        }
    }
    match driver_since {
        Some(started) if last_written_ticks(&app_key) >= started => Settled::NextStart,
        _ => Settled::Off,
    }
}

/// Keeps the keys of this process out of an external input method under Wine.
/// Call it before anything creates a window or asks for a key.
pub fn settle() -> Settled {
    if !mothercore_gpu::on_wine() {
        return Settled::Left;
    }
    let Some(exe) = std::env::current_exe()
        .ok()
        .and_then(|p| Some(p.file_name()?.to_str()?.to_owned()))
    else {
        return Settled::Left;
    };
    let modifiers = std::env::var_os("XMODIFIERS");
    let external = external_im(modifiers.as_deref().and_then(OsStr::to_str)).is_some();
    let want = detached_by(std::env::var("MOTHERCORE_IME_DETACH").ok().as_deref()) && external;
    settle_in(WINE_KEY, &exe, want, wine_driver_loaded().then(process_started).flatten())
}

#[cfg(test)]
mod tests {
    use windows_sys::Win32::System::Registry::RegDeleteTreeW;

    use super::*;

    #[test]
    fn only_an_external_input_method_is_one_keys_wait_for() {
        for (modifiers, name) in [
            (Some("@im=fcitx"), Some("fcitx")),
            (Some("@im=ibus"), Some("ibus")),
            (Some("@foo=bar@im=SCIM@x=y"), Some("SCIM")),
            (Some("@im=none"), None),
            (Some("@im=local"), None),
            (Some("@im="), None),
            (Some(""), None),
            (Some("fcitx"), None),
            (None, None),
        ] {
            assert_eq!(external_im(modifiers), name, "XMODIFIERS={modifiers:?}");
        }
    }

    #[test]
    fn only_zero_keeps_the_input_method() {
        assert!(!detached_by(Some("0")));
        assert!(!detached_by(Some("0 ")));
        for asked in [None, Some(""), Some("1")] {
            assert!(detached_by(asked), "{asked:?}");
        }
    }

    /// A key of this test's own in place of Wine's, removed at the end.
    struct TestKey(String);

    impl TestKey {
        fn new(test: &str) -> Self {
            Self(format!(r"Software\mothercore-tests\{}-{test}", std::process::id()))
        }

        fn set(&self, key: &str, text: &str) {
            let (key, value, text) = (wide(&format!(r"{}\{key}", self.0)), wide(VALUE), wide(text));
            // SAFETY: zero-ended names and text.
            let status = unsafe {
                RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    key.as_ptr(),
                    value.as_ptr(),
                    REG_SZ,
                    text.as_ptr().cast(),
                    std::mem::size_of_val(text.as_slice()) as u32,
                )
            };
            assert_eq!(status, ERROR_SUCCESS);
        }

        fn get(&self, key: &str) -> Option<String> {
            read_value(&format!(r"{}\{key}", self.0))
        }
    }

    impl Drop for TestKey {
        fn drop(&mut self) {
            // SAFETY: a zero-ended name of this test's own key.
            unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, wide(&self.0).as_ptr()) };
        }
    }

    const GAME_KEY: &str = r"AppDefaults\mothercore.exe\X11 Driver";

    #[test]
    fn the_input_method_is_off_for_this_program_only_and_comes_back() {
        let wine = TestKey::new("comes-back");
        assert_eq!(settle_in(&wine.0, "mothercore.exe", false, None), Settled::Left);
        assert_eq!(wine.get(GAME_KEY), None);
        assert_eq!(settle_in(&wine.0, "mothercore.exe", true, None), Settled::Off);
        let set = wine.get(GAME_KEY).expect("a value for the game");
        assert!(!set.starts_with(['y', 'Y', 't', 'T', '1']), "Wine reads {set:?} as off");
        assert_eq!(wine.get("X11 Driver"), None, "no other program is changed");
        assert_eq!(settle_in(&wine.0, "mothercore.exe", true, None), Settled::Off);
        assert_eq!(settle_in(&wine.0, "mothercore.exe", false, None), Settled::Left);
        assert_eq!(wine.get(GAME_KEY), None, "given back when not wanted");
    }

    #[test]
    fn a_value_written_after_the_driver_loaded_counts_from_the_next_start() {
        let wine = TestKey::new("late");
        let began = process_started().expect("process start time");
        assert_eq!(settle_in(&wine.0, "mothercore.exe", true, Some(began)), Settled::NextStart);
        let later = last_written_ticks(&format!(r"{}\{GAME_KEY}", wine.0)).saturating_add(1);
        assert_eq!(settle_in(&wine.0, "mothercore.exe", true, Some(later)), Settled::Off);
    }

    #[test]
    fn a_players_own_setting_is_not_touched() {
        for (test, key, text) in [
            ("own-app", GAME_KEY, "Y"),
            ("own-app-n", GAME_KEY, "N"),
            ("own-global", "X11 Driver", "y"),
        ] {
            let wine = TestKey::new(test);
            wine.set(key, text);
            assert_eq!(settle_in(&wine.0, "mothercore.exe", true, None), Settled::Players, "{key}={text}");
            assert_eq!(wine.get(key).as_deref(), Some(text));
        }
    }

    #[test]
    fn a_global_player_setting_replaces_only_our_override() {
        let wine = TestKey::new("global");
        assert_eq!(settle_in(&wine.0, "mothercore.exe", true, None), Settled::Off);
        wine.set("X11 Driver", "Y");
        assert_eq!(settle_in(&wine.0, "mothercore.exe", true, None), Settled::Players);
        assert_eq!(wine.get(GAME_KEY), None);
        assert_eq!(wine.get("X11 Driver").as_deref(), Some("Y"));
    }
}
