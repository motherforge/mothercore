//! Post-spatial specular reflection hit-distance capture for DLSS Ray Reconstruction
//! (`DLSSD.SpecularHitDistance`).
//!
//! Ported from Beer (`369235953275e4ca2d8cfc7c4b67c37031d09c15`,
//! `crates/beer-gpu/src/rrhit.rs`, GPL-3.0-or-later):
//! When the title's reflection temporal resolve (`CS_TemporalResolve2_Opaque_FrameStatistics`,
//! `71883e40620a567a`) runs on the Direct queue, root table 1 + 16 dwords holds an RGBA16F
//! texture whose active reflection region carries the signed world-space hit distance in red,
//! written by `CS_SpatialFilter(_Std)` and aliased later in the frame. [`snapshot`] reads the
//! active reflection dimensions `[width, height]` from `REFL_CBV` `(0, 1032)` bytes `0..8`
//! (falling back cleanly by tier when the CBV lives in GPU-owned memory) and copies that exact
//! active region into a single persistent snapshot texture (`REST = NON_PIXEL_SHADER_RESOURCE`)
//! serialized on the Direct queue before `gbuffer::unpack_frame`.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, Once, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use crate::host::HostList;

/// The program whose dispatch the post-spatial snapshot is taken at.
pub(crate) const RESOLVE: &str = "71883e40620a567a";
/// Its hit-distance texture view: the second root table, 16 dwords (+64 bytes) in.
pub(crate) const VIEW: (u8, u32) = (1, 16);
/// Its reflection-dimensions constant buffer view: the first root table, 1032 dwords (+4128 bytes) in.
/// Bytes `0..8` hold `[reflection_width, reflection_height]` as little-endian `f32`.
pub(crate) const REFL_CBV: (u8, u32) = (0, 1032);
/// The pre-spatial reflection filter (`CS_SpatialFilter_Std`) for optional `MOTHERCORE_RR_HIT_SOURCE=prespatial`.
pub(crate) const SPATIAL: &str = "63381c3250b287fa";
/// Pre-spatial raw hit-distance view on `CS_SpatialFilter_Std`: second root table, 56 dwords (+224 bytes) in.
pub(crate) const PRESPATIAL_VIEW: (u8, u32) = (1, 56);

/// Maximum `last_seen_frame.abs_diff(current_frame)` skew tolerated across async frame ticks
/// and parallel CPU subrender recording while expiring within 3 frames on menus / loading screens.
const FRESH_FRAMES: u64 = 2;
const CARRY_FRAMES: u64 = 1;

fn within_skew(pub_frame: u64, current_frame: u64) -> bool {
    pub_frame.abs_diff(current_frame) <= FRESH_FRAMES + CARRY_FRAMES
}

/// The snapshot texture's state between copies: compute shader read only (legal on both Direct and Compute lists).
pub(crate) const REST: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;

/// Where the hit-distance snapshot is captured (`MOTHERCORE_RR_HIT_SOURCE=postspatial|prespatial`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HitSource {
    /// Default: `CS_TemporalResolve2_Opaque_FrameStatistics` (`71883e40620a567a`) `(1, 16)` (`RGBA16F`).
    PostSpatial,
    /// Opt-in A/B: `CS_SpatialFilter_Std` (`63381c3250b287fa`) `(1, 56)` (`R16F`/`R32F`).
    PreSpatial,
}

pub(crate) fn parse_hit_source(raw: Option<&str>) -> HitSource {
    match raw.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("prespatial" | "pre" | "spatial") => HitSource::PreSpatial,
        _ => HitSource::PostSpatial,
    }
}

pub(crate) fn hit_source() -> HitSource {
    static SOURCE: OnceLock<HitSource> = OnceLock::new();
    *SOURCE.get_or_init(|| {
        let mode = parse_hit_source(std::env::var("MOTHERCORE_RR_HIT_SOURCE").ok().as_deref());
        if mode != HitSource::PostSpatial {
            tracing::info!(?mode, "DLSS Ray Reconstruction: hit distance source override (MOTHERCORE_RR_HIT_SOURCE)");
        }
        mode
    })
}

/// A captured hit-distance snapshot paired atomically with its active guide dimensions and format.
pub(crate) struct Snapshot {
    pub(crate) texture: ID3D12Resource,
    pub(crate) size: [u32; 2],
    pub(crate) format: DXGI_FORMAT,
}

struct Current<T> {
    texture: T,
    size: [u32; 2],
    format: DXGI_FORMAT,
}

struct Installed<T> {
    texture: T,
    retired: Option<T>,
}

enum AcquireStep<T> {
    Ready(T),
    NeedAlloc { generation: u64 },
    StaleOrInvalid,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TakeMiss {
    NoSnapshot,
    Suppressed { frame: u64 },
    FrameSkew { pub_frame: u64, current_frame: u64 },
}

struct SnapshotState<T> {
    generation: u64,
    current: Option<Current<T>>,
    last_seen_frame: Option<u64>,
    suppressed_frame: Option<u64>,
}

impl<T: Clone> SnapshotState<T> {
    const fn new() -> Self {
        Self {
            generation: 0,
            current: None,
            last_seen_frame: None,
            suppressed_frame: None,
        }
    }

    fn note_frame(&mut self, frame: u64) {
        self.last_seen_frame = Some(self.last_seen_frame.map_or(frame, |prev| prev.max(frame)));
        if self
            .suppressed_frame
            .is_some_and(|s| frame == s || frame > s.saturating_add(FRESH_FRAMES))
        {
            self.suppressed_frame = None;
        }
    }

    fn invalidate_for_frame(&mut self, frame: u64) {
        if self.suppressed_frame.is_none_or(|prev| frame >= prev) {
            self.suppressed_frame = Some(frame);
        }
    }

    fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1).max(1);
        self.last_seen_frame = None;
        self.suppressed_frame = None;
    }

    fn clear(&mut self) -> Option<T> {
        self.generation = self.generation.wrapping_add(1).max(1);
        self.last_seen_frame = None;
        self.suppressed_frame = None;
        self.current.take().map(|cur| cur.texture)
    }

    fn try_acquire_existing(
        &mut self,
        active: [u32; 2],
        format: DXGI_FORMAT,
        frame: u64,
    ) -> AcquireStep<T> {
        if active[0] == 0 || active[1] == 0 {
            self.invalidate_for_frame(frame);
            return AcquireStep::StaleOrInvalid;
        }
        if let Some(cur) = self.current.as_ref()
            && cur.size == active
            && cur.format == format
        {
            let texture = cur.texture.clone();
            self.note_frame(frame);
            return AcquireStep::Ready(texture);
        }
        if self.last_seen_frame.is_some_and(|latest| frame < latest) {
            return AcquireStep::StaleOrInvalid;
        }
        if self.current.is_some() {
            self.last_seen_frame = None;
        }
        AcquireStep::NeedAlloc { generation: self.generation }
    }

    fn on_alloc_failed(&mut self, active: [u32; 2], format: DXGI_FORMAT, frame: u64) {
        self.invalidate_for_frame(frame);
        if self
            .current
            .as_ref()
            .is_some_and(|cur| cur.size != active || cur.format != format)
            && self.last_seen_frame.is_none_or(|latest| frame >= latest)
        {
            self.last_seen_frame = None;
        }
    }

    fn install(
        &mut self,
        active: [u32; 2],
        format: DXGI_FORMAT,
        frame: u64,
        expected_generation: u64,
        candidate: T,
    ) -> (Option<Installed<T>>, Option<T>) {
        if active[0] == 0 || active[1] == 0 {
            return (None, Some(candidate));
        }
        if self.generation == expected_generation.wrapping_add(1).max(1)
            && self.last_seen_frame.is_some()
            && let Some(cur) = self.current.as_ref()
            && cur.size == active
            && cur.format == format
        {
            let texture = cur.texture.clone();
            self.note_frame(frame);
            return (Some(Installed { texture, retired: None }), Some(candidate));
        }
        if self.generation != expected_generation
            || self.last_seen_frame.is_some_and(|latest| frame < latest)
        {
            return (None, Some(candidate));
        }
        self.generation = self.generation.wrapping_add(1).max(1);
        let texture = candidate.clone();
        let retired = self
            .current
            .replace(Current { texture: candidate, size: active, format })
            .map(|old| old.texture);
        self.note_frame(frame);
        (Some(Installed { texture, retired }), None)
    }

    fn take_for_decode_for_frame(
        &self,
        current_frame: u64,
    ) -> Result<(T, [u32; 2], DXGI_FORMAT), TakeMiss> {
        let Some(cur) = self.current.as_ref() else {
            return Err(TakeMiss::NoSnapshot);
        };
        if self.suppressed_frame == Some(current_frame) {
            return Err(TakeMiss::Suppressed { frame: current_frame });
        }
        let Some(pub_frame) = self.last_seen_frame else {
            return Err(TakeMiss::NoSnapshot);
        };
        if !within_skew(pub_frame, current_frame) {
            return Err(TakeMiss::FrameSkew { pub_frame, current_frame });
        }
        Ok((cur.texture.clone(), cur.size, cur.format))
    }
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for SnapshotState<ID3D12Resource> {}

static SNAPSHOT_TEX: Mutex<SnapshotState<ID3D12Resource>> = Mutex::new(SnapshotState::new());
static FULL_RES_REFL: AtomicBool = AtomicBool::new(false);
static HIT_DISTANCE_ENABLED: AtomicBool = AtomicBool::new(true);
static HIT_DISTANCE_INIT: Once = Once::new();

fn ensure_hit_distance_init() {
    HIT_DISTANCE_INIT.call_once(|| {
        let on = std::env::var("MOTHERCORE_RR_HIT_DISTANCE")
            .ok()
            .is_none_or(|v| !matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no"));
        HIT_DISTANCE_ENABLED.store(on, Relaxed);
    });
}

/// Returns whether specular hit-distance capture and binding are enabled (`MOTHERCORE_RR_HIT_DISTANCE`, default `true`).
pub(crate) fn wanted() -> bool {
    ensure_hit_distance_init();
    HIT_DISTANCE_ENABLED.load(Relaxed)
}

/// Reads the `[reflection_width, reflection_height]` little-endian `f32` pair from the resolve
/// pass's reflection-dimensions CBV (`REFL_CBV`) via [`crate::host::read_into`]. Returns `None`
/// when the CBV address is null, smaller than 8 bytes, GPU-owned, or unreadable.
pub(crate) fn read_cbv_refl_size(addr: u64, size: u32) -> Option<[f32; 2]> {
    if addr == 0 || size < 8 {
        return None;
    }
    if crate::regions::touches_taken(addr as usize, 8) {
        return None;
    }
    let mut bytes = [0u8; 8];
    if !crate::host::read_into(addr as *const u8, &mut bytes) {
        return None;
    }
    Some([
        f32::from_le_bytes(bytes[0..4].try_into().ok()?),
        f32::from_le_bytes(bytes[4..8].try_into().ok()?),
    ])
}

/// Resolves the active guide dimensions inside `source_size` from the resolve's
/// reflection-size CBV (`cbv_refl_size`).
pub(crate) fn resolve_active_size(
    source_size: [u32; 2],
    cbv_refl_size: Option<[f32; 2]>,
    render_size: Option<[u32; 2]>,
) -> Option<[u32; 2]> {
    if source_size[0] == 0 || source_size[1] == 0 {
        return None;
    }
    if let Some([rw, rh]) = cbv_refl_size
        && rw.is_finite()
        && rh.is_finite()
        && rw >= 1.0
        && rh >= 1.0
        && rw <= source_size[0] as f32 + 0.5
        && rh <= source_size[1] as f32 + 0.5
    {
        let w = (rw.round() as u32).clamp(1, source_size[0]);
        let h = (rh.round() as u32).clamp(1, source_size[1]);
        return Some([w, h]);
    }
    if let Some([rw, rh]) = render_size
        && rw > 0
        && rh > 0
        && source_size[0] <= rw.div_ceil(2)
        && source_size[1] <= rh.div_ceil(2)
    {
        return Some(source_size);
    }
    None
}

/// Resolves active hit-distance guide dimensions, falling back to the GI tier's
/// reflection resolution (`full_res_refl`) when `cbv_refl_size` is unavailable (`None`)
/// on a full-res source texture. Invalid/out-of-range CBV values remain suppressed (`None`).
pub(crate) fn resolve_active_size_for_tier(
    source_size: [u32; 2],
    cbv_refl_size: Option<[f32; 2]>,
    render_size: Option<[u32; 2]>,
    full_res_refl: bool,
) -> Option<[u32; 2]> {
    if source_size[0] == 0 || source_size[1] == 0 {
        return None;
    }
    if let Some(active) = resolve_active_size(source_size, cbv_refl_size, render_size) {
        return Some(active);
    }
    if cbv_refl_size.is_none() {
        if full_res_refl {
            Some(source_size)
        } else {
            Some([source_size[0].div_ceil(2), source_size[1].div_ceil(2)])
        }
    } else {
        None
    }
}

/// The D3D12 source copy box covering `[0..active[0], 0..active[1]]`.
pub(crate) fn copy_box(active: [u32; 2]) -> D3D12_BOX {
    D3D12_BOX {
        left: 0,
        top: 0,
        front: 0,
        right: active[0],
        bottom: active[1],
        back: 1,
    }
}

pub(crate) fn invalidate_for_frame(frame: u64) {
    let mut state = SNAPSHOT_TEX.lock().unwrap_or_else(|e| e.into_inner());
    state.invalidate_for_frame(frame);
}

#[allow(dead_code)]
pub(crate) fn invalidate() {
    let mut state = SNAPSHOT_TEX.lock().unwrap_or_else(|e| e.into_inner());
    state.invalidate();
}

/// Releases the cached snapshot texture on upscaler teardown or frame reset,
/// retiring it through the host GPU fence outside `SNAPSHOT_TEX.lock()`.
pub(crate) fn clear() {
    let old = {
        let mut state = SNAPSHOT_TEX.lock().unwrap_or_else(|e| e.into_inner());
        state.clear()
    };
    if let Some(old) = old {
        crate::host::retire(old);
    }
}

fn should_log_miss(counter: &AtomicU64) -> Option<u64> {
    let seen = counter.fetch_add(1, Relaxed) + 1;
    (seen <= 4 || seen.is_power_of_two()).then_some(seen)
}

pub(crate) fn note_lookup_none(frame: u64) {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    if let Some(seen) = should_log_miss(&COUNT) {
        tracing::info!(
            reason = "lookup_none",
            frame,
            seen,
            source = ?hit_source(),
            "DLSS Ray Reconstruction: hit-distance snapshot skipped"
        );
    }
}

fn note_layout_none(frame: u64, source: usize) {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    if let Some(seen) = should_log_miss(&COUNT) {
        tracing::info!(
            reason = "layout_none",
            frame,
            source = format_args!("{source:#x}"),
            seen,
            "DLSS Ray Reconstruction: hit-distance snapshot skipped"
        );
    }
}

fn note_take_miss(miss: TakeMiss) {
    match miss {
        TakeMiss::NoSnapshot => {}
        TakeMiss::Suppressed { frame } => {
            static COUNT: AtomicU64 = AtomicU64::new(0);
            if let Some(seen) = should_log_miss(&COUNT) {
                tracing::info!(
                    reason = "suppressed",
                    frame,
                    seen,
                    "DLSS Ray Reconstruction: hit-distance guide unavailable for decode"
                );
            }
        }
        TakeMiss::FrameSkew { pub_frame, current_frame } => {
            static COUNT: AtomicU64 = AtomicU64::new(0);
            if let Some(seen) = should_log_miss(&COUNT) {
                tracing::info!(
                    reason = "frame_skew",
                    pub_frame,
                    current_frame,
                    seen,
                    "DLSS Ray Reconstruction: hit-distance guide unavailable for decode"
                );
            }
        }
    }
}

fn snapshot_format(desc_format: DXGI_FORMAT, source: HitSource) -> Option<DXGI_FORMAT> {
    match source {
        HitSource::PostSpatial => match desc_format {
            DXGI_FORMAT_R16G16B16A16_FLOAT | DXGI_FORMAT_R16G16B16A16_TYPELESS => {
                Some(DXGI_FORMAT_R16G16B16A16_FLOAT)
            }
            _ => None,
        },
        HitSource::PreSpatial => match desc_format {
            DXGI_FORMAT_R16_FLOAT | DXGI_FORMAT_R16_TYPELESS => Some(DXGI_FORMAT_R16_FLOAT),
            DXGI_FORMAT_R32_FLOAT | DXGI_FORMAT_R32_TYPELESS => Some(DXGI_FORMAT_R32_FLOAT),
            DXGI_FORMAT_R16G16B16A16_FLOAT | DXGI_FORMAT_R16G16B16A16_TYPELESS => {
                Some(DXGI_FORMAT_R16G16B16A16_FLOAT)
            }
            _ => None,
        },
    }
}

fn snapshot_texture(device: &ID3D12Device, size: [u32; 2], format: DXGI_FORMAT) -> Option<ID3D12Resource> {
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(size[0]),
        Height: size[1],
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        ..Default::default()
    };
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: plain creation into our own out value.
    unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, REST, None, &mut made) }.ok()?;
    let made = made?;
    crate::hostmem::committed(crate::hostmem::Pool::RayTracing, &heap, &made);
    Some(made)
}

/// At the reflection dispatch on `list`: copies the active guide region of its hit-distance
/// texture (`source`, a title texture) into the single persistent Direct-queue-serialized
/// snapshot texture.
pub(crate) fn snapshot(list: &HostList, source: usize, cbv_refl_size: Option<[f32; 2]>, frame: u64) {
    if !wanted() || !crate::dlssd::active() {
        return;
    }
    if source == 0 {
        note_lookup_none(frame);
        invalidate_for_frame(frame);
        return;
    }
    let Some(texture) = crate::resource::host_resource(source as crate::object::This) else {
        note_lookup_none(frame);
        invalidate_for_frame(frame);
        return;
    };
    let Some(copy) = crate::resource::host_copy(source as crate::object::This) else {
        note_lookup_none(frame);
        invalidate_for_frame(frame);
        return;
    };
    let Some(layout) = list.layout_now(&copy) else {
        note_layout_none(frame, source);
        invalidate_for_frame(frame);
        return;
    };
    // SAFETY: a live texture's description.
    let desc = unsafe { texture.GetDesc() };
    let src_mode = hit_source();
    let Some(copy_format) = snapshot_format(desc.Format, src_mode) else {
        invalidate_for_frame(frame);
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Relaxed) {
            tracing::info!(
                format = desc.Format.0,
                width = desc.Width,
                height = desc.Height,
                source = ?src_mode,
                "DLSS Ray Reconstruction: the reflections' hit distance is not where it was looked for (no guide)"
            );
        }
        return;
    };
    if desc.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D
        || desc.DepthOrArraySize != 1
        || desc.SampleDesc.Count != 1
        || desc.Width < 1
        || desc.Width > u64::from(u32::MAX)
        || desc.Height < 1
    {
        invalidate_for_frame(frame);
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Relaxed) {
            tracing::info!(
                format = desc.Format.0,
                width = desc.Width,
                height = desc.Height,
                source = ?src_mode,
                "DLSS Ray Reconstruction: the reflections' hit distance is not where it was looked for (no guide)"
            );
        }
        return;
    }
    let source_size = [desc.Width as u32, desc.Height];
    let render_size = crate::dlss::live_sizes().map(|(render, _)| render);
    let Some(active) = resolve_active_size_for_tier(
        source_size,
        cbv_refl_size,
        render_size,
        FULL_RES_REFL.load(Relaxed),
    ) else {
        invalidate_for_frame(frame);
        static AMBIG: AtomicBool = AtomicBool::new(false);
        if !AMBIG.swap(true, Relaxed) {
            tracing::info!(
                source = format_args!("{}x{}", source_size[0], source_size[1]),
                "DLSS Ray Reconstruction: active reflection guide dimensions unavailable from resolve CBV (suppressing guide)"
            );
        }
        return;
    };
    let Some(host) = crate::host::host() else {
        invalidate_for_frame(frame);
        return;
    };
    let step = {
        let mut state = SNAPSHOT_TEX.lock().unwrap_or_else(|e| e.into_inner());
        state.try_acquire_existing(active, copy_format, frame)
    };
    let (installed, unused) = match step {
        AcquireStep::Ready(texture) => (Some(Installed { texture, retired: None }), None),
        AcquireStep::StaleOrInvalid => (None, None),
        AcquireStep::NeedAlloc { generation } => {
            let Some(candidate) = snapshot_texture(&host.device, active, copy_format) else {
                let mut state = SNAPSHOT_TEX.lock().unwrap_or_else(|e| e.into_inner());
                state.on_alloc_failed(active, copy_format, frame);
                return;
            };
            let mut state = SNAPSHOT_TEX.lock().unwrap_or_else(|e| e.into_inner());
            state.install(active, copy_format, frame, generation, candidate)
        }
    };
    drop(unused);
    let Some(Installed { texture: snap, retired }) = installed else {
        return;
    };
    if let Some(old) = retired {
        list.keep(&old);
    }
    let [to, back] = crate::barriers::around(
        texture,
        crate::barriers::WHOLE,
        layout,
        crate::barriers::ACCESS_COPY_SOURCE,
    );
    let region = copy_box(active);
    // SAFETY: an open list; both textures live (held by the list below); the source goes to copy source and
    // back around the copy, ours from its rest state (`NON_PIXEL_SHADER_RESOURCE`, valid on both Direct and
    // Compute lists) to `COPY_DEST` and back.
    unsafe {
        let dst = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(&snap),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
        };
        let src = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(texture),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
        };
        list.list.ResourceBarrier(&[crate::host::transition(&snap, REST, D3D12_RESOURCE_STATE_COPY_DEST)]);
        crate::barriers::record_textures(&list.list, std::slice::from_ref(&to));
        list.list.CopyTextureRegion(&dst, 0, 0, 0, &src, Some(&region));
        crate::barriers::record_textures(&list.list, std::slice::from_ref(&back));
        list.list.ResourceBarrier(&[crate::host::transition(&snap, D3D12_RESOURCE_STATE_COPY_DEST, REST)]);
    }
    list.keep(&snap);
    list.hold(Box::new(copy));
    static SAID: AtomicBool = AtomicBool::new(false);
    if !SAID.swap(true, Relaxed) {
        tracing::info!(
            active = format_args!("{}x{}", active[0], active[1]),
            source = format_args!("{}x{}", source_size[0], source_size[1]),
            "DLSS Ray Reconstruction: the reflections' hit distance is taken at their temporal resolve (MOTHERCORE_RR_HIT_DISTANCE)"
        );
    }
}

/// Returns the single persistent snapshot texture paired with its active guide dimensions and
/// format when fresh and unsuppressed for the current frame.
pub(crate) fn take_for_decode() -> Option<Snapshot> {
    if !wanted() {
        return None;
    }
    let frame = crate::frame::current();
    let result = {
        let state = SNAPSHOT_TEX.lock().unwrap_or_else(|e| e.into_inner());
        state.take_for_decode_for_frame(frame)
    };
    match result {
        Ok((texture, size, format)) => Some(Snapshot { texture, size, format }),
        Err(miss) => {
            note_take_miss(miss);
            None
        }
    }
}
