//! What the engine lays out, draws and shows for 16:9 keeps its place and its shape on a wider picture, once [`super::wide`] has given that an
//! interface as wide as itself: `mothercore-wide`, which the classic version has as well. Here is what it needs of this version.
use mothercore_wide::{Loader, Picture};

const LOADER: Loader = Loader {
    // SAFETY (all three): as the callers have it, which is what these ask for.
    call_site: |site, old, ours| unsafe { mothercore_loader::call_site(site, old, ours) }.map_err(|e| e.to_string()),
    call_stub: |at, old, code| unsafe { mothercore_loader::call_stub(at, old, code) }.map_err(|e| e.to_string()),
    detour: |at, entry, ours, original| unsafe { mothercore_loader::detour(at, entry, &[], ours, original) }.map_err(|e| e.to_string()),
};

/// For a picture of the size `output` with an interface laid out for `interface`. `edges`: what is in the HUD and the menus stands at the picture's
/// edges and not in its 16:9 middle. What does not fit the program is left as the engine has it.
///
/// # Safety
/// The program of this build is mapped at `base` and nothing of it runs yet; [`super::wide::install`] was called and gave `interface`.
pub unsafe fn install(base: usize, output: (u32, u32), interface: (u32, u32), edges: bool) {
    // SAFETY: by contract.
    for (part, done) in unsafe { put(base, output, interface, edges) } {
        match done {
            Ok(()) => tracing::info!("the engine: {part}"),
            Err(why) => tracing::warn!("the engine: not so that {part}: {why}"),
        }
    }
}

/// # Safety
/// As [`install`].
pub(super) unsafe fn put(base: usize, output: (u32, u32), interface: (u32, u32), edges: bool) -> mothercore_wide::Done {
    // SAFETY: by contract.
    unsafe {
        let done = mothercore_wide::install(base, &LOADER, &Picture { output, interface, edges });
        if mothercore_wide::centred() {
            super::hud_width::in_the_middle(base, output.0, output.1);
        } else {
            super::hud_width::install(base, output.0, output.1);
        }
        done
    }
}
