//! Host textures for the textures the title places, cut from heaps that
//! stay.
//!
//! A committed texture is an allocation of the graphics kernel's on
//! Microsoft's runtime, and the title places textures by the thousand a
//! second while it streams: a capture of a drive had 171,774 of them in
//! 150 s at 0.31 ms each on the title's render thread, 72% of the time of
//! its long frames. A texture placed in a heap that
//! is there already asks the kernel for nothing.
//!
//! The heaps and their pieces are D3D12 Memory Allocator's (`d3d12ma/`,
//! built by `build.rs`), behind the functions here: heaps of [`block`]
//! bytes in two pools of the layer's, by what they may hold
//! (`d3d12ma/shim.cpp` has why the pools are the layer's and their heaps of
//! one size), and a piece taken back when the host destroys the texture
//! placed in it (the piece is the texture's private data).
//!
//! Whether a heap may be made for a texture is the budget's word
//! (`crate::cardmem::may_grow`): while the card's use with one more heap is
//! at or under the target, it may; from there a texture takes free space of
//! the heaps there are, which `crate::mips` holds free by dropping kept
//! textures. A texture that finds no room there has a heap made all the
//! same, counted: it is one the title shows. A texture larger than a heap
//! has a heap of its own, counted.
//!
//! A texture that takes 128 KiB or less at the default 64 KiB is placed
//! on 4 KiB instead where the host allows it and it then takes less
//! (`d3d12ma/shim.cpp` `on_4k`): the title streams tens of thousands of
//! textures smaller than 64 KiB, and at the default each takes that. They
//! have heaps of their own, so that their coming and going leaves the
//! larger textures' heaps whole spaces.
//! Counted with the budget's line (`crate::cardmem`).
//!
//! The layer lets a texture go only once the submissions that name
//! it have finished, so a piece is not taken again while the card may use
//! it. A piece holds what the texture before it held: the levels a
//! placement shows are uploaded before they are read
//! (`crate::texevents`).

use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::{D3D12_RESOURCE_DESC, D3D12_RESOURCE_STATES, ID3D12Resource};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter, IDXGIFactory4};
use windows::core::{HRESULT, Interface};

unsafe extern "C" {
    fn mothercore_d3d12ma_create(
        device: *mut c_void,
        adapter: *mut c_void,
        block: u64,
        sized: windows::core::BOOL,
        heaps: *mut *mut c_void,
    ) -> HRESULT;
    fn mothercore_d3d12ma_texture(
        heaps: *mut c_void,
        device: *mut c_void,
        desc: *const D3D12_RESOURCE_DESC,
        state: i32,
        grow: i32,
        texture: *mut *mut c_void,
        bytes: *mut u64,
        how: *mut u32,
        saved: *mut u64,
    ) -> HRESULT;
    fn mothercore_d3d12ma_small_in_layout(
        heaps: *mut c_void,
        device: *mut c_void,
        desc: *const D3D12_RESOURCE_DESC,
        layout: i32,
        grow: i32,
        texture: *mut *mut c_void,
        bytes: *mut u64,
    ) -> HRESULT;
    fn mothercore_d3d12ma_bytes(heaps: *mut c_void, all: *mut u64, taken: *mut u64);
    fn mothercore_d3d12ma_blocks(heaps: *mut c_void, count: *mut u64, bytes: *mut u64);
}

/// Default texture heap block sizes: 32 MiB on constrained cards, 128 MiB
/// streaming blocks on cards with ample VRAM budget and headroom to amortize
/// driver heap creation across streaming bursts.
const BLOCK_DEFAULT: u64 = 32 << 20;
const BLOCK_STREAMING: u64 = 128 << 20;

/// The size of a heap of the pools': textures of up to this are cut from
/// such heaps. `MOTHERCORE_TEXHEAP_MB=<MB>` (16 to 256, a power of two), else
/// [`BLOCK_STREAMING`] on cards with >= 6 GiB budget and >= 4 GiB headroom or
/// [`BLOCK_DEFAULT`] otherwise.
pub(crate) fn block() -> u64 {
    static SIZE: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *SIZE.get_or_init(|| {
        if let Some(mb) = std::env::var("MOTHERCORE_TEXHEAP_MB")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .filter(|mb| (16..=256).contains(mb) && mb.is_power_of_two())
        {
            return mb << 20;
        }
        match crate::cardmem::figures() {
            Some(f) if f.budget >= 6 << 30 && f.target().saturating_sub(f.used) >= 4 << 30 => {
                BLOCK_STREAMING
            }
            _ => BLOCK_DEFAULT,
        }
    })
}

/// Whether the textures that are no targets are kept apart by size, each
/// class in heaps of its own size (`d3d12ma/shim.cpp`); `MOTHERCORE_TEXHEAP_SIZED=0`
/// keeps them in one pool. On an 8 GB card's limits (g8-*, 09/12) the heaps
/// held 165-222 MB free against 353-636 MB, and the card's use was ~120 MB
/// lower at its peak, the frame rate the same.
fn sized() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = !std::env::var("MOTHERCORE_TEXHEAP_SIZED").is_ok_and(|v| v.trim() == "0");
        tracing::info!(on, "placed textures: kept apart by size (MOTHERCORE_TEXHEAP_SIZED)");
        on
    })
}

/// The allocator and its pools (the shim's `Heaps`), kept for the run.
struct Allocator(*mut c_void);
// SAFETY: D3D12 Memory Allocator's allocator is made for use from any
// thread (its own locks).
unsafe impl Send for Allocator {}
// SAFETY: as above.
unsafe impl Sync for Allocator {}

/// The allocator once made, leaked for the run (it holds the device and
/// the adapter; the pools' pieces outlive any one ask). Made on first use:
/// a failed making is retried on a later ask a bounded number of times, so
/// a failure at startup — the device not yet there, a transient driver
/// state — does not decide every placed texture of the run.
static ALLOCATOR: OnceLock<&'static Allocator> = OnceLock::new();
/// Failed makings so far, against [`ALLOCATOR_ATTEMPTS`].
static ALLOCATOR_MISS: Mutex<u32> = Mutex::new(0);
const ALLOCATOR_ATTEMPTS: u32 = 4;

fn allocator(host: &crate::host::Host) -> Option<&'static Allocator> {
    if let Some(allocator) = ALLOCATOR.get() {
        return Some(allocator);
    }
    {
        let mut miss = ALLOCATOR_MISS.lock().unwrap_or_else(|e| e.into_inner());
        if *miss >= ALLOCATOR_ATTEMPTS {
            return None;
        }
        *miss += 1;
    }
    // SAFETY: plain queries and object creation; the allocator
    // holds the device and the adapter it is given.
    let made = unsafe {
        (|| -> windows::core::Result<Allocator> {
            let adapter: IDXGIAdapter = CreateDXGIFactory2::<IDXGIFactory4>(DXGI_CREATE_FACTORY_FLAGS(0))?
                .EnumAdapterByLuid(host.device.GetAdapterLuid())?;
            let mut allocator = std::ptr::null_mut();
            mothercore_d3d12ma_create(host.device.as_raw(), adapter.as_raw(), block(), sized().into(), &mut allocator)
                .ok()?;
            Ok(Allocator(allocator))
        })()
    };
    match made {
        Ok(allocator) => {
            tracing::info!(
                "placed textures: host textures cut from D3D12 Memory Allocator's heaps of {} MB in the \
                 layer's pools, a heap made while the card's budget allows",
                block() >> 20
            );
            let leaked: &'static Allocator = Box::leak(Box::new(allocator));
            Some(match ALLOCATOR.set(leaked) {
                Ok(()) => leaked,
                // Another ask's allocator won the race; this one is unused.
                Err(_) => ALLOCATOR.get().copied().unwrap_or(leaked),
            })
        }
        Err(e) => {
            tracing::error!(
                error = %e,
                "placed textures: no allocator for their host textures this ask: one is retried on a later ask (bounded)"
            );
            None
        }
    }
}

/// Whether the allocator is there: a texture refused for its absence is
/// undecided, not refused for good (`crate::texevents`).
pub(crate) fn ready() -> bool {
    ALLOCATOR.get().is_some()
}

/// A host texture of `desc` (the host's layout) in `state`, placed in a
/// piece of a heap of the allocator's (module comment: whether one may be
/// made for it). `None`, said once, if the allocator or the host refuses
/// it.
#[track_caller]
pub(crate) fn texture(
    host: &crate::host::Host,
    desc: *const D3D12_RESOURCE_DESC,
    state: D3D12_RESOURCE_STATES,
) -> Option<ID3D12Resource> {
    let allocator = allocator(host)?;
    let mut texture = std::ptr::null_mut();
    let (mut bytes, mut how, mut saved) = (0u64, 0u32, 0u64);
    let grow = crate::cardmem::may_grow(block());
    // SAFETY: the allocator and the device are live; `desc` is a whole
    // description the caller holds; the out pointers are ours.
    let made = unsafe {
        mothercore_d3d12ma_texture(
            allocator.0,
            host.device.as_raw(),
            desc,
            state.0,
            grow.into(),
            &mut texture,
            &mut bytes,
            &mut how,
            &mut saved,
        )
    };
    if made.is_err() || texture.is_null() {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::error!(
                error = %windows::core::Error::from(made),
                bytes,
                "placed textures: a host texture could not be placed in a heap: none is made (said once)"
            );
        });
        return None;
    }
    match how & 3 {
        1 => crate::cardmem::add(crate::cardmem::PAST_TARGET, 1),
        2 => crate::cardmem::add(crate::cardmem::OWN_HEAP, 1),
        _ => {}
    }
    crate::cardmem::add(crate::cardmem::PLACED, 1);
    if how & 4 != 0 {
        crate::cardmem::add(crate::cardmem::PLACED_SMALL, 1);
        crate::cardmem::add(crate::cardmem::PLACED_SMALL_SAVED, saved);
    }
    crate::made::at("texture placed in a heap", bytes);
    // SAFETY: a reference the call gave us.
    Some(unsafe { ID3D12Resource::from_raw(texture) })
}

/// A small texture of a title's own object, of `desc` (the host's layout)
/// in barrier layout `layout`, placed on 4 KiB in the small textures' heaps
/// in place of a committed texture of its own
/// (`crate::gatebreak::small_object_textures`, off unless asked for). `None`
/// for one that is not placed, which the caller commits as before: it is
/// not small, the host does not place it so, or no heap has room for it
/// while none may be made.
///
/// A committed texture is a call into the graphics kernel, on the title
/// thread that first uses the object; a piece of a heap that is there asks
/// the kernel for nothing. **What differs:** a committed texture starts
/// zeroed and a piece holds what the texture before it held, so a title
/// that reads such a texture where it never wrote it reads other bytes.
pub(crate) fn small_in_layout(
    host: &crate::host::Host,
    desc: *const D3D12_RESOURCE_DESC,
    layout: i32,
) -> Option<ID3D12Resource> {
    let allocator = allocator(host)?;
    let mut texture = std::ptr::null_mut();
    let mut bytes = 0u64;
    let grow = crate::cardmem::may_grow(block());
    // SAFETY: the allocator and the device are live; `desc` is a whole
    // description the caller holds; the out pointers are ours.
    let made = unsafe {
        mothercore_d3d12ma_small_in_layout(
            allocator.0,
            host.device.as_raw(),
            desc,
            layout,
            grow.into(),
            &mut texture,
            &mut bytes,
        )
    };
    if made.is_err() || texture.is_null() {
        return None;
    }
    crate::cardmem::add(crate::cardmem::PLACED, 1);
    crate::cardmem::add(crate::cardmem::PLACED_SMALL, 1);
    crate::made::at("small object texture placed in a heap", bytes);
    // SAFETY: a reference the call gave us.
    Some(unsafe { ID3D12Resource::from_raw(texture) })
}

/// The bytes of the heaps on the card and, of them, those in pieces taken
/// (the allocator's own counts); `None` before the first texture. A piece
/// given back is free space of its heap, for the next texture: the heap
/// itself goes back to the system only when it is empty, so letting
/// textures go lowers the second figure and, as a rule, not the card's
/// memory in use.
pub(crate) fn bytes() -> Option<[u64; 2]> {
    let allocator = ALLOCATOR.get()?;
    let (mut heaps, mut taken) = (0u64, 0u64);
    // SAFETY: the allocator is live for the run; the out pointers are ours.
    unsafe { mothercore_d3d12ma_bytes(allocator.0, &mut heaps, &mut taken) };
    Some([heaps, taken])
}

/// The pools' heaps, their count and bytes, and the bytes of all the
/// allocator's heaps (the rest are heaps of one texture); `None` before
/// the first texture. A pass over the heaps: for a line, not a frame.
pub(crate) fn blocks() -> Option<[u64; 3]> {
    let allocator = ALLOCATOR.get()?;
    let (mut count, mut pooled, mut all, mut taken) = (0u64, 0u64, 0u64, 0u64);
    // SAFETY: the allocator is live for the run; the out pointers are ours.
    unsafe {
        mothercore_d3d12ma_blocks(allocator.0, &mut count, &mut pooled);
        mothercore_d3d12ma_bytes(allocator.0, &mut all, &mut taken);
    }
    Some([count, pooled, all])
}
