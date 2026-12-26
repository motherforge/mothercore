//! Bounded background D3D12 resource reaper (`mothercore-reaper`,
//! `MOTHERCORE_OPT_RELEASE_HELD`).
//!
//! Ported from CoinTosser (`3d31dabeb2aaff032fe1d8b49998526d51326f27`,
//! `crates/larp-gpu/src/renderopt.rs`, GPL-3.0).

use std::collections::VecDeque;
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock};

use windows::Win32::Graphics::Direct3D12::{D3D12_RESOURCE_DIMENSION_BUFFER, ID3D12Resource};

/// Whether background resource reaping is active (`MOTHERCORE_OPT_RELEASE_HELD`).
pub(crate) fn release_held() -> bool {
    crate::perf_flags::opt_release_held()
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

const MOST_OBJECTS: usize = 16_384;
const MOST_BYTES: u64 = 64 << 20;
const SLICE: usize = 256;

struct Reaped {
    resource: ID3D12Resource,
    bytes: u64,
}
// SAFETY: D3D12 resources are free-threaded. The worker drops these references.
unsafe impl Send for Reaped {}

struct Backlog {
    pending: VecDeque<Reaped>,
    objects: usize,
    bytes: u64,
}

static BACKLOG: Mutex<Backlog> = Mutex::new(Backlog {
    pending: VecDeque::new(),
    objects: 0,
    bytes: 0,
});
static WAKE: Condvar = Condvar::new();

fn last_bytes(resource: &ID3D12Resource) -> u64 {
    if crate::host::references(resource) != 1 {
        return 0;
    }
    // SAFETY: a live resource.
    let desc = unsafe { resource.GetDesc() };
    if desc.Dimension == D3D12_RESOURCE_DIMENSION_BUFFER {
        return desc.Width;
    }
    let texels = desc.Width * u64::from(desc.Height) * u64::from(desc.DepthOrArraySize);
    texels * 4 * if desc.MipLevels > 1 { 4 } else { 3 } / 3
}

fn reaper() {
    use windows::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
    };
    // SAFETY: sets the priority of this worker only.
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
    let mut slice = Vec::with_capacity(SLICE);
    loop {
        {
            let mut backlog = lock(&BACKLOG);
            while backlog.pending.is_empty() {
                backlog = WAKE.wait(backlog).unwrap_or_else(|e| e.into_inner());
            }
            let count = backlog.pending.len().min(SLICE);
            slice.extend(backlog.pending.drain(..count));
        }
        let count = slice.len();
        let bytes: u64 = slice.iter().map(|r: &Reaped| r.bytes).sum();
        for item in slice.drain(..) {
            drop(item.resource);
        }
        {
            let mut backlog = lock(&BACKLOG);
            backlog.objects -= count;
            backlog.bytes -= bytes;
        }
        std::thread::yield_now();
    }
}

/// Drop fence-complete resources on the worker whenever its backlog has
/// room. A full backlog or unavailable worker falls back to dropping here.
pub(crate) fn reap(resources: impl IntoIterator<Item = ID3D12Resource>) {
    let mut resources = resources.into_iter().peekable();
    if resources.peek().is_none() {
        return;
    }
    static STARTED: OnceLock<bool> = OnceLock::new();
    if !*STARTED.get_or_init(|| {
        std::thread::Builder::new()
            .name("mothercore-reaper".into())
            .spawn(reaper)
            .inspect_err(
                |e| tracing::warn!(error = %e, "could not start the D3D12 resource reaper"),
            )
            .is_ok()
    }) {
        return;
    }
    let items: Vec<_> = resources
        .map(|resource| Reaped {
            bytes: last_bytes(&resource),
            resource,
        })
        .collect();
    let mut overflow = Vec::new();
    let mut backlog = lock(&BACKLOG);
    for item in items {
        if backlog.objects == MOST_OBJECTS || item.bytes > MOST_BYTES - backlog.bytes {
            overflow.push(item);
            continue;
        }
        backlog.objects += 1;
        backlog.bytes += item.bytes;
        backlog.pending.push_back(item);
    }
    let wake = !backlog.pending.is_empty();
    drop(backlog);
    if wake {
        WAKE.notify_one();
    }
    drop(overflow);
}
