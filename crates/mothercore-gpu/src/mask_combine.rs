//! Internal D3D12 compute combiner for DLSS Ray Reconstruction reactive/bias masks
//! and `InColor` NaN/Inf/negative sanitization (`MOTHERCORE_RR_SANITIZE_COLOR`).
//!
//! Ported from Beer (`369235953275e4ca2d8cfc7c4b67c37031d09c15`,
//! `crates/beer-gpu/src/dlss/mask_combine.rs`, GPL-3.0-or-later):
//! - Continuous `[0, 1]` RR mask `max(max(title_reactive, title_transparency), firefly)`
//!   where `firefly` uses a local `3x3` spatial-contrast guard
//!   (`luma > 4.0` AND `luma > max(neighbor_mean * 2.5, 2.0)`, NaN-safe) so flat sunlit
//!   daylight facades output `0.0` while isolated specular fireflies stay protected, into
//!   `R8_UNORM` (`DLSS.Input.Bias.Current.Color.Mask`) or `R16_FLOAT` `[-1, 1]`
//!   (`DLSSD.ResponsivityMask`).
//! - RR `InColor` sanitization (`MOTHERCORE_RR_SANITIZE_COLOR=1` default): fuses
//!   `!isfinite(c) || c <= 0 -> 0`, `min(c, 65000.0)` into a ring-buffered `color_out`
//!   matching `color_in`'s exact format with zero WAR hazards (2 slots on `<= 16 GiB` or
//!   4K, 3 slots otherwise).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::s;

pub(crate) mod steady;

const GROUP: u32 = 8;
/// Adapter VRAM threshold (MiB) at or below which mask/color rings stay at 2 slots (`<= 16 GiB`).
const TIGHT_VRAM_MIB: u64 = 17_408;
/// Render dimension threshold at or above which mask/color rings stay at 2 slots (`4K`).
const FOUR_K_DIM: u32 = 3840;
/// Cooldown (in `acquire` calls) before retrying lazy slot growth after a transient allocation failure.
const GROWTH_RETRY_COOLDOWN: u32 = 60;
const HEAPS: usize = 16;
const VIEWS: u32 = 5;
const REST: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;

const TRANSPARENCY_ALPHA: u32 = 1 << 0;
const NO_REACTIVE: u32 = 1 << 1;
const NO_TRANSPARENCY: u32 = 1 << 2;
const CONTINUOUS_RR: u32 = 1 << 3;
const USE_COLOR_FIREFLY: u32 = 1 << 4;
const WRITE_MASK: u32 = 1 << 5;
const WRITE_COLOR: u32 = 1 << 6;
const RESPONSIVITY_MODE: u32 = 1 << 7;

const ROOT: &str = "RootConstants(num32BitConstants=9, b0), DescriptorTable(SRV(t0, numDescriptors=3), UAV(u0, numDescriptors=2))";

const SOURCE: &str = r#"
cbuffer Constants : register(b0)
{
    uint width;
    uint height;
    uint r_max_x;
    uint r_max_y;
    uint t_max_x;
    uint t_max_y;
    uint c_max_x;
    uint c_max_y;
    uint flags;
};
static const uint TRANSPARENCY_ALPHA = 1u << 0;
static const uint NO_REACTIVE        = 1u << 1;
static const uint NO_TRANSPARENCY    = 1u << 2;
static const uint CONTINUOUS_RR      = 1u << 3;
static const uint USE_COLOR_FIREFLY  = 1u << 4;
static const uint WRITE_MASK         = 1u << 5;
static const uint WRITE_COLOR        = 1u << 6;
static const uint RESPONSIVITY_MODE  = 1u << 7;

Texture2D<float4> reactive_in : register(t0);
Texture2D<float4> transparency_in : register(t1);
Texture2D<float4> color_in : register(t2);
RWTexture2D<float> mask_out : register(u0);
RWTexture2D<float4> color_out : register(u1);

float clean_mask(float v)
{
    return isfinite(v) ? saturate(v) : 0.0;
}

float clean_hdr(float v)
{
    return (isfinite(v) && v > 0.0) ? min(v, 65000.0) : 0.0;
}

float hdr_luma(float4 c)
{
    float3 rgb = float3(clean_hdr(c.x), clean_hdr(c.y), clean_hdr(c.z));
    return dot(rgb, float3(0.2126, 0.7152, 0.0722));
}

[RootSignature(MC_MASK_ROOT)]
[numthreads(8, 8, 1)]
void mc_dlss_mask_combine(uint3 id : SV_DispatchThreadID)
{
    if (id.x >= width || id.y >= height)
        return;

    float firefly = 0.0;
    if ((flags & (USE_COLOR_FIREFLY | WRITE_COLOR)) != 0u)
    {
        uint2 cq = min(id.xy, uint2(c_max_x, c_max_y));
        float4 c = color_in.Load(int3(cq, 0));
        float3 rgb = float3(clean_hdr(c.x), clean_hdr(c.y), clean_hdr(c.z));
        if ((flags & WRITE_COLOR) != 0u)
        {
            float alpha = isfinite(c.w) ? saturate(c.w) : 1.0;
            color_out[id.xy] = float4(rgb, alpha);
        }
        if ((flags & USE_COLOR_FIREFLY) != 0u)
        {
            float luma = dot(rgb, float3(0.2126, 0.7152, 0.0722));
            if (luma > 4.0)
            {
                // Local 3x3 spatial-contrast guard: average finite non-negative luma of
                // in-bounds 8-neighbors so flat sunlit facades (ratio ~ 1.0) stay at 0.0
                // while isolated specular fireflies / glints keep full reactive protection.
                float n_sum = 0.0;
                uint n_cnt = 0u;
                int2 ci = int2(cq);
                int2 c_max = int2(int(min(c_max_x, width - 1u)), int(min(c_max_y, height - 1u)));
                [unroll] for (int dy = -1; dy <= 1; ++dy)
                {
                    [unroll] for (int dx = -1; dx <= 1; ++dx)
                    {
                        if (dx == 0 && dy == 0)
                            continue;
                        int2 nq = ci + int2(dx, dy);
                        if (nq.x < 0 || nq.y < 0 || nq.x > c_max.x || nq.y > c_max.y)
                            continue;
                        n_sum += hdr_luma(color_in.Load(int3(nq, 0)));
                        n_cnt += 1u;
                    }
                }
                if (n_cnt > 0u)
                {
                    float neighbor_mean = n_sum / float(n_cnt);
                    if (luma > max(neighbor_mean * 2.5, 2.0))
                    {
                        float ratio = luma / max(neighbor_mean, 0.25);
                        float contrast = saturate((ratio - 2.5) / 1.5);
                        firefly = min(saturate((luma - 4.0) / 12.0) * 0.85 * contrast, FIREFLY_MOST);
                    }
                }
            }
        }
    }

    if ((flags & WRITE_MASK) != 0u)
    {
        uint2 rq = min(id.xy, uint2(r_max_x, r_max_y));
        uint2 tq = min(id.xy, uint2(t_max_x, t_max_y));
        float r = (flags & NO_REACTIVE) != 0u ? 0.0 : clean_mask(reactive_in.Load(int3(rq, 0)).x);
        float4 ts = transparency_in.Load(int3(tq, 0));
        float t = (flags & NO_TRANSPARENCY) != 0u ? 0.0 : clean_mask(ts.x);
        if ((flags & (TRANSPARENCY_ALPHA | NO_TRANSPARENCY)) == TRANSPARENCY_ALPHA)
            t = max(t, clean_mask(ts.w));
        float title_mask = max(r, t);
        if ((flags & CONTINUOUS_RR) != 0u)
        {
            float m = max(title_mask, firefly);
            mask_out[id.xy] = (flags & RESPONSIVITY_MODE) != 0u ? clamp(m, -1.0, 1.0) : saturate(m);
        }
        else
        {
            mask_out[id.xy] = title_mask >= 0.5 ? 1.0 : 0.0;
        }
    }
}
"#;

const FIREFLY_MOST: f32 = 0.85;

fn source() -> String {
    format!("#define MC_MASK_ROOT \"{ROOT}\"\n#define FIREFLY_MOST {FIREFLY_MOST:?}\n{SOURCE}")
}

/// Output format for the RR mask pass (`R8_UNORM` for `bias`, `R16_FLOAT` for `responsivity`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub(crate) enum RrMaskFormat {
    BiasR8Unorm,
    ResponsivityR16Float,
}

impl RrMaskFormat {
    pub(crate) fn dxgi(self) -> DXGI_FORMAT {
        match self {
            Self::BiasR8Unorm => DXGI_FORMAT_R8_UNORM,
            Self::ResponsivityR16Float => DXGI_FORMAT_R16_FLOAT,
        }
    }
}

/// Outputs produced by [`record_rr`], kept alive on the recording `HostList`.
pub(crate) struct RrPrep {
    pub(crate) mask: Option<ID3D12Resource>,
    pub(crate) color: Option<ID3D12Resource>,
}

struct Pass {
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Pass {}
// SAFETY: as above.
unsafe impl Sync for Pass {}

static MADE: OnceLock<Option<Pass>> = OnceLock::new();

/// VRAM- and resolution-gated ring depth for `MASK_POOL` and `COLOR_POOL`:
/// - `<= 16 GiB` or `4K` (`width.max(height) >= 3840`): `2` slots (GPU barriers order reuse on the same queue).
/// - `> 16 GiB` (or unknown VRAM `0`) at `< 4K`: `3` slots.
pub(crate) fn ring_depth_for(dedicated_mib: u64, size: [u32; 2]) -> usize {
    let is_4k = size[0].max(size[1]) >= FOUR_K_DIM;
    let tight_vram = dedicated_mib > 0 && dedicated_mib <= TIGHT_VRAM_MIB;
    if tight_vram || is_4k { 2 } else { 3 }
}

fn current_ring_depth(size: [u32; 2]) -> usize {
    let mib = crate::host::host().map_or(0, |h| h.adapter_memory() >> 20);
    ring_depth_for(mib, size)
}

struct RingPool<T> {
    size: [u32; 2],
    format: DXGI_FORMAT,
    cap: usize,
    next: usize,
    growth_cooldown: u32,
    textures: Vec<T>,
}
// SAFETY: D3D12 resources are free-threaded.
unsafe impl Send for RingPool<ID3D12Resource> {}
// SAFETY: as above.
unsafe impl Sync for RingPool<ID3D12Resource> {}

impl<T: Clone> RingPool<T> {
    fn new(size: [u32; 2], format: DXGI_FORMAT, cap: usize, first: T) -> Self {
        let cap = cap.max(1);
        let mut textures = Vec::with_capacity(cap);
        textures.push(first);
        Self { size, format, cap, next: 0, growth_cooldown: 0, textures }
    }

    fn matches(&self, alloc_size: [u32; 2], format: DXGI_FORMAT) -> bool {
        self.format == format
            && self.size[0] >= alloc_size[0]
            && self.size[1] >= alloc_size[1]
            && !self.textures.is_empty()
    }

    fn take_existing(&mut self) -> T {
        let len = self.textures.len();
        let idx = self.next % len;
        self.next = (idx + 1) % len;
        self.textures[idx].clone()
    }

    fn push_and_take(&mut self, tex: T) -> T {
        let prev_len = self.textures.len();
        self.textures.push(tex);
        self.growth_cooldown = 0;
        if prev_len > 0 {
            self.next %= prev_len;
        } else {
            self.next = 0;
        }
        self.textures[prev_len].clone()
    }
}

static MASK_POOL: Mutex<Option<RingPool<ID3D12Resource>>> = Mutex::new(None);
static COLOR_POOL: Mutex<Option<RingPool<ID3D12Resource>>> = Mutex::new(None);

struct Heaps(Vec<ID3D12DescriptorHeap>);
// SAFETY: D3D12 descriptor heaps are free-threaded when indexed round-robin.
unsafe impl Send for Heaps {}
static HEAP_LIST: Mutex<Heaps> = Mutex::new(Heaps(Vec::new()));
static NEXT_HEAP: AtomicUsize = AtomicUsize::new(0);

/// Retires pooled mask and sanitized-color textures via the host GPU fence when
/// an upscaler context is torn down or RR is disabled.
pub(crate) fn clear() {
    let old_mask = MASK_POOL.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(old) = old_mask {
        crate::host::retire(old);
    }
    let old_color = COLOR_POOL.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(old) = old_color {
        crate::host::retire(old);
    }
}

fn make_for_device(device: &ID3D12Device, src: &str, entry: windows::core::PCSTR, what: &str) -> Option<Pass> {
    let code = match crate::host::compile(src, entry, s!("cs_5_1")) {
        Ok(code) => code,
        Err(e) => {
            tracing::warn!(error = %e, "DLSS: the {what} shader did not compile");
            return None;
        }
    };
    // SAFETY: bytecode contains embedded root signature.
    let made = unsafe {
        device
            .CreateRootSignature::<ID3D12RootSignature>(0, &code)
            .and_then(|root| {
                let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
                    pRootSignature: std::mem::transmute_copy(&root),
                    CS: D3D12_SHADER_BYTECODE {
                        pShaderBytecode: code.as_ptr().cast(),
                        BytecodeLength: code.len(),
                    },
                    ..Default::default()
                };
                let pso = device.CreateComputePipelineState::<ID3D12PipelineState>(&desc)?;
                Ok(Pass { root, pso })
            })
    };
    match made {
        Ok(pass) => Some(pass),
        Err(e) => {
            tracing::warn!(error = %e, "DLSS: the {what} pipeline was not made");
            None
        }
    }
}

fn pass(device: &ID3D12Device) -> Option<&'static Pass> {
    MADE.get_or_init(|| make_for_device(device, &source(), s!("mc_dlss_mask_combine"), "mask combiner")).as_ref()
}

/// Maps a mask or HDR color texture's `DXGI_FORMAT` to `(srv_format, has_alpha_channel)`.
pub(crate) fn srv_format_and_alpha(format: DXGI_FORMAT) -> Option<(DXGI_FORMAT, bool)> {
    Some(match format {
        DXGI_FORMAT_R8_TYPELESS | DXGI_FORMAT_R8_UNORM => (DXGI_FORMAT_R8_UNORM, false),
        DXGI_FORMAT_R16_TYPELESS | DXGI_FORMAT_R16_FLOAT => (DXGI_FORMAT_R16_FLOAT, false),
        DXGI_FORMAT_R16_UNORM => (DXGI_FORMAT_R16_UNORM, false),
        DXGI_FORMAT_R32_TYPELESS | DXGI_FORMAT_R32_FLOAT => (DXGI_FORMAT_R32_FLOAT, false),
        DXGI_FORMAT_R8G8_TYPELESS | DXGI_FORMAT_R8G8_UNORM => (DXGI_FORMAT_R8G8_UNORM, false),
        DXGI_FORMAT_R16G16_TYPELESS | DXGI_FORMAT_R16G16_FLOAT => (DXGI_FORMAT_R16G16_FLOAT, false),
        DXGI_FORMAT_R16G16_UNORM => (DXGI_FORMAT_R16G16_UNORM, false),
        DXGI_FORMAT_R32G32_TYPELESS | DXGI_FORMAT_R32G32_FLOAT => (DXGI_FORMAT_R32G32_FLOAT, false),
        DXGI_FORMAT_R11G11B10_FLOAT => (DXGI_FORMAT_R11G11B10_FLOAT, false),
        DXGI_FORMAT_R8G8B8A8_TYPELESS
        | DXGI_FORMAT_R8G8B8A8_UNORM
        | DXGI_FORMAT_R8G8B8A8_UNORM_SRGB => (DXGI_FORMAT_R8G8B8A8_UNORM, true),
        DXGI_FORMAT_B8G8R8A8_TYPELESS
        | DXGI_FORMAT_B8G8R8A8_UNORM
        | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB => (DXGI_FORMAT_B8G8R8A8_UNORM, true),
        DXGI_FORMAT_R10G10B10A2_TYPELESS | DXGI_FORMAT_R10G10B10A2_UNORM => {
            (DXGI_FORMAT_R10G10B10A2_UNORM, true)
        }
        DXGI_FORMAT_R16G16B16A16_TYPELESS | DXGI_FORMAT_R16G16B16A16_FLOAT => {
            (DXGI_FORMAT_R16G16B16A16_FLOAT, true)
        }
        DXGI_FORMAT_R16G16B16A16_UNORM => (DXGI_FORMAT_R16G16B16A16_UNORM, true),
        DXGI_FORMAT_R32G32B32A32_TYPELESS | DXGI_FORMAT_R32G32B32A32_FLOAT => {
            (DXGI_FORMAT_R32G32B32A32_FLOAT, true)
        }
        _ => return None,
    })
}

/// Maps an HDR `InColor` texture format to its exact UAV-compatible typed format for NaN sanitization.
pub(crate) fn sanitize_color_format(format: DXGI_FORMAT) -> Option<DXGI_FORMAT> {
    Some(match format {
        DXGI_FORMAT_R16G16B16A16_TYPELESS | DXGI_FORMAT_R16G16B16A16_FLOAT => DXGI_FORMAT_R16G16B16A16_FLOAT,
        DXGI_FORMAT_R11G11B10_FLOAT => DXGI_FORMAT_R11G11B10_FLOAT,
        DXGI_FORMAT_R32G32B32A32_TYPELESS | DXGI_FORMAT_R32G32B32A32_FLOAT => DXGI_FORMAT_R32G32B32A32_FLOAT,
        DXGI_FORMAT_R10G10B10A2_TYPELESS | DXGI_FORMAT_R10G10B10A2_UNORM => DXGI_FORMAT_R10G10B10A2_UNORM,
        DXGI_FORMAT_R8G8B8A8_TYPELESS | DXGI_FORMAT_R8G8B8A8_UNORM => DXGI_FORMAT_R8G8B8A8_UNORM,
        DXGI_FORMAT_R16G16B16A16_UNORM => DXGI_FORMAT_R16G16B16A16_UNORM,
        _ => return None,
    })
}

fn valid_srv_desc(desc: &D3D12_RESOURCE_DESC) -> Option<(DXGI_FORMAT, bool, [u32; 2])> {
    if desc.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D
        || desc.DepthOrArraySize == 0
        || desc.SampleDesc.Count != 1
        || (desc.Flags & D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE) != D3D12_RESOURCE_FLAG_NONE
        || desc.Width == 0
        || desc.Width > u64::from(u32::MAX)
        || desc.Height == 0
    {
        return None;
    }
    let (fmt, has_alpha) = srv_format_and_alpha(desc.Format)?;
    Some((fmt, has_alpha, [desc.Width as u32, desc.Height]))
}

fn make_uav_texture(
    device: &ID3D12Device,
    size: [u32; 2],
    format: DXGI_FORMAT,
    track_hostmem: bool,
) -> Option<ID3D12Resource> {
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(size[0]),
        Height: size[1],
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..Default::default()
    };
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: plain committed resource creation in REST (`NON_PIXEL_SHADER_RESOURCE`).
    unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, REST, None, &mut made) }.ok()?;
    let made = made?;
    if track_hostmem {
        crate::hostmem::committed(crate::hostmem::Pool::RayTracing, &heap, &made);
        crate::residency::set_resource(device, &made, crate::residency::Priority::Critical);
    }
    Some(made)
}

/// Lazily acquires a pooled texture (allocating at most 1 texture per call outside `pool`,
/// up to `cap`). If lazy growth fails while at least one compatible texture already exists,
/// reuses an existing slot and backs off growth retries rather than failing the frame.
fn acquire_pool_slot<T: Clone>(
    pool: &Mutex<Option<RingPool<T>>>,
    alloc_size: [u32; 2],
    format: DXGI_FORMAT,
    cap: usize,
    cooldown_on_fail: u32,
    make: impl FnOnce([u32; 2]) -> Option<T>,
) -> (Option<T>, Vec<RingPool<T>>, Option<T>) {
    let cap = cap.max(1);
    let mut retired = Vec::new();
    let (target_size, target_cap) = {
        let mut guard = pool.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = guard.as_mut() {
            if existing.matches(alloc_size, format) {
                if existing.textures.len() >= existing.cap {
                    return (Some(existing.take_existing()), retired, None);
                }
                if existing.growth_cooldown > 0 {
                    existing.growth_cooldown -= 1;
                    return (Some(existing.take_existing()), retired, None);
                }
                (existing.size, existing.cap)
            } else {
                if let Some(old) = guard.take() {
                    retired.push(old);
                }
                (alloc_size, cap)
            }
        } else {
            (alloc_size, cap)
        }
    };

    let made = make(target_size);
    let mut guard = pool.lock().unwrap_or_else(|e| e.into_inner());
    match made {
        Some(tex) => {
            if let Some(existing) = guard.as_mut()
                && existing.matches(alloc_size, format)
            {
                if existing.size == target_size && existing.textures.len() < existing.cap {
                    return (Some(existing.push_and_take(tex)), retired, None);
                }
                return (Some(existing.take_existing()), retired, Some(tex));
            }
            let out = tex.clone();
            if let Some(old) = guard.replace(RingPool::new(target_size, format, target_cap, tex)) {
                retired.push(old);
            }
            (Some(out), retired, None)
        }
        None => {
            if let Some(existing) = guard.as_mut()
                && existing.matches(alloc_size, format)
            {
                existing.growth_cooldown = cooldown_on_fail;
                return (Some(existing.take_existing()), retired, None);
            }
            (None, retired, None)
        }
    }
}

fn acquire_from_pool(
    pool: &Mutex<Option<RingPool<ID3D12Resource>>>,
    device: &ID3D12Device,
    alloc_size: [u32; 2],
    format: DXGI_FORMAT,
) -> Option<ID3D12Resource> {
    let cap = current_ring_depth(alloc_size);
    let (tex, retired, discarded) = acquire_pool_slot(
        pool,
        alloc_size,
        format,
        cap,
        GROWTH_RETRY_COOLDOWN,
        |sz| make_uav_texture(device, sz, format, true),
    );
    drop(discarded);
    for old in retired {
        crate::host::retire(old);
    }
    tex
}

fn acquire_heap(device: &ID3D12Device) -> Option<ID3D12DescriptorHeap> {
    let mut heaps = HEAP_LIST.lock().unwrap_or_else(|e| e.into_inner());
    while heaps.0.len() < HEAPS {
        // SAFETY: plain shader-visible CBV/SRV/UAV descriptor heap creation.
        let made = unsafe {
            device.CreateDescriptorHeap::<ID3D12DescriptorHeap>(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                NumDescriptors: VIEWS,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })
        }
        .ok()?;
        heaps.0.push(made);
    }
    Some(heaps.0[NEXT_HEAP.fetch_add(1, Ordering::Relaxed) % HEAPS].clone())
}

struct DispatchArgs<'a> {
    reactive: Option<&'a ID3D12Resource>,
    transparency: Option<&'a ID3D12Resource>,
    color: Option<&'a ID3D12Resource>,
    mask_out: Option<(&'a ID3D12Resource, DXGI_FORMAT)>,
    color_out: Option<(&'a ID3D12Resource, DXGI_FORMAT)>,
    continuous_rr: bool,
    responsivity: bool,
    use_firefly: bool,
    render: [u32; 2],
}

/// Dispatches the mask combiner / color sanitizer onto `raw_list`. Outputs enter and exit in `REST`.
unsafe fn dispatch_into(
    device: &ID3D12Device,
    raw_list: &ID3D12GraphicsCommandList,
    pass: &Pass,
    heap: &ID3D12DescriptorHeap,
    args: &DispatchArgs<'_>,
) -> bool {
    if args.render[0] == 0 || args.render[1] == 0 {
        return false;
    }
    if args.mask_out.is_none() && args.color_out.is_none() {
        return false;
    }
    let Some(present) = args.reactive.or(args.transparency).or(args.color) else {
        return false;
    };
    let reactive_in = args.reactive.unwrap_or(present);
    let transparency_in = args.transparency.unwrap_or(present);
    let color_in = args.color.unwrap_or(present);

    // SAFETY: live D3D12 resources provided by caller.
    let (r_desc, t_desc, c_desc) = unsafe { (reactive_in.GetDesc(), transparency_in.GetDesc(), color_in.GetDesc()) };
    let Some((r_fmt, _, r_size)) = valid_srv_desc(&r_desc) else { return false };
    let Some((t_fmt, t_has_alpha, t_size)) = valid_srv_desc(&t_desc) else { return false };
    let Some((c_fmt, _, c_size)) = valid_srv_desc(&c_desc) else { return false };

    let flags = if t_has_alpha { TRANSPARENCY_ALPHA } else { 0 }
        | if args.reactive.is_none() { NO_REACTIVE } else { 0 }
        | if args.transparency.is_none() { NO_TRANSPARENCY } else { 0 }
        | if args.continuous_rr { CONTINUOUS_RR } else { 0 }
        | if args.use_firefly && args.color.is_some() { USE_COLOR_FIREFLY } else { 0 }
        | if args.mask_out.is_some() { WRITE_MASK } else { 0 }
        | if args.color_out.is_some() && args.color.is_some() { WRITE_COLOR } else { 0 }
        | if args.responsivity { RESPONSIVITY_MODE } else { 0 };

    let words: [u32; 9] = [
        args.render[0],
        args.render[1],
        r_size[0] - 1,
        r_size[1] - 1,
        t_size[0] - 1,
        t_size[1] - 1,
        c_size[0] - 1,
        c_size[1] - 1,
        flags,
    ];

    // SAFETY: writing views into an exclusive round-robin descriptor heap slot and recording CS + barriers.
    unsafe {
        let step = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) as usize;
        let cpu = heap.GetCPUDescriptorHandleForHeapStart();
        let at = |i: usize| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu.ptr + i * step };
        let srv_desc = |format: DXGI_FORMAT| D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: format,
            ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                Texture2D: D3D12_TEX2D_SRV { MipLevels: 1, ..Default::default() },
            },
        };
        device.CreateShaderResourceView(Some(reactive_in), Some(&srv_desc(r_fmt)), at(0));
        device.CreateShaderResourceView(Some(transparency_in), Some(&srv_desc(t_fmt)), at(1));
        device.CreateShaderResourceView(Some(color_in), Some(&srv_desc(c_fmt)), at(2));

        let uav_desc = |format: DXGI_FORMAT| D3D12_UNORDERED_ACCESS_VIEW_DESC {
            Format: format,
            ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
            Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                Texture2D: D3D12_TEX2D_UAV { MipSlice: 0, PlaneSlice: 0 },
            },
        };
        let (m_res, m_fmt) = match args.mask_out {
            Some((tex, fmt)) => (Some(tex), fmt),
            None => (None, DXGI_FORMAT_R8_UNORM),
        };
        let (c_res, c_out_fmt) = match args.color_out {
            Some((tex, fmt)) => (Some(tex), fmt),
            None => (None, DXGI_FORMAT_R16G16B16A16_FLOAT),
        };
        device.CreateUnorderedAccessView(m_res, None::<&ID3D12Resource>, Some(&uav_desc(m_fmt)), at(3));
        device.CreateUnorderedAccessView(c_res, None::<&ID3D12Resource>, Some(&uav_desc(c_out_fmt)), at(4));

        let uav = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
        let mut to_uav = Vec::with_capacity(2);
        let mut to_rest = Vec::with_capacity(2);
        if let Some((tex, _)) = args.mask_out {
            to_uav.push(crate::host::transition(tex, REST, uav));
            to_rest.push(crate::host::transition(tex, uav, REST));
        }
        if let Some((tex, _)) = args.color_out {
            to_uav.push(crate::host::transition(tex, REST, uav));
            to_rest.push(crate::host::transition(tex, uav, REST));
        }
        raw_list.ResourceBarrier(&to_uav);
        raw_list.SetDescriptorHeaps(&[Some(heap.clone())]);
        raw_list.SetComputeRootSignature(&pass.root);
        raw_list.SetPipelineState(&pass.pso);
        raw_list.SetComputeRoot32BitConstants(0, words.len() as u32, words.as_ptr().cast(), 0);
        raw_list.SetComputeRootDescriptorTable(1, heap.GetGPUDescriptorHandleForHeapStart());
        raw_list.Dispatch(args.render[0].div_ceil(GROUP), args.render[1].div_ceil(GROUP), 1);
        raw_list.ResourceBarrier(&to_rest);
    }
    true
}

/// `MOTHERCORE_RR_SANITIZE_COLOR` (default `1` / ON): sanitizes `InColor`
/// (`!isfinite(c) || c <= 0 -> 0`, `min(c, 65000.0)`) before DLSS-RR evaluation.
pub(crate) fn sanitize_color_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("MOTHERCORE_RR_SANITIZE_COLOR").ok().is_none_or(|v| {
            !matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no")
        });
        if !on {
            tracing::info!("DLSS Ray Reconstruction: InColor NaN/Inf sanitization disabled (MOTHERCORE_RR_SANITIZE_COLOR=0)");
        }
        on
    })
}

/// `MOTHERCORE_DLSS_RR_NO_FIREFLY=1` (default off): when on, the RR mask holds
/// the title's masks alone without the 3x3 spatial-contrast firefly term.
fn no_firefly() -> bool {
    static OFF: OnceLock<bool> = OnceLock::new();
    *OFF.get_or_init(|| {
        std::env::var("MOTHERCORE_DLSS_RR_NO_FIREFLY").ok().is_some_and(|v| {
            matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "on" | "true" | "yes")
        })
    })
}

/// Runs the fused RR continuous bias/responsivity mask (`max(max(title_reactive, title_transparency), firefly)`)
/// and/or `InColor` NaN/Inf/negative sanitization pass on `list`, restoring title recording state afterwards.
#[allow(clippy::too_many_arguments)]
pub(crate) fn record_rr(
    list: &crate::host::HostList,
    state: &mut crate::draw::State,
    reactive: Option<&ID3D12Resource>,
    transparency: Option<&ID3D12Resource>,
    color: &ID3D12Resource,
    mask_format: Option<RrMaskFormat>,
    sanitize_color: bool,
    render: [u32; 2],
    alloc_render: [u32; 2],
) -> RrPrep {
    let empty = RrPrep { mask: None, color: None };
    if render[0] == 0 || render[1] == 0 || (mask_format.is_none() && !sanitize_color) {
        return empty;
    }
    let Some(host) = crate::host::host() else { return empty };
    let device = &host.device;
    let Some(pass) = pass(device) else { return empty };
    let alloc_size = [alloc_render[0].max(render[0]), alloc_render[1].max(render[1])];

    let mask_target = mask_format.and_then(|fmt| {
        let dxgi = fmt.dxgi();
        let tex = acquire_from_pool(&MASK_POOL, device, alloc_size, dxgi)?;
        Some((tex, dxgi, fmt == RrMaskFormat::ResponsivityR16Float))
    });

    let color_target = if sanitize_color {
        // SAFETY: live D3D12 resource provided by caller.
        let c_desc = unsafe { color.GetDesc() };
        sanitize_color_format(c_desc.Format).and_then(|dxgi| {
            let tex = acquire_from_pool(&COLOR_POOL, device, alloc_size, dxgi)?;
            Some((tex, dxgi))
        })
    } else {
        None
    };

    if mask_target.is_none() && color_target.is_none() {
        return empty;
    }
    let Some(heap) = acquire_heap(device) else { return empty };
    let args = DispatchArgs {
        reactive,
        transparency,
        color: Some(color),
        mask_out: mask_target.as_ref().map(|(t, fmt, _)| (t, *fmt)),
        color_out: color_target.as_ref().map(|(t, fmt)| (t, *fmt)),
        continuous_rr: true,
        responsivity: mask_target.as_ref().is_some_and(|(_, _, resp)| *resp),
        use_firefly: mask_target.is_some() && !no_firefly(),
        render,
    };
    // SAFETY: `list` is open; `color`, `reactive`, `transparency` are already in `NON_PIXEL_SHADER_RESOURCE`.
    let ok = unsafe { dispatch_into(device, &list.list, pass, &heap, &args) };
    state.after_foreign(list);
    if !ok {
        return empty;
    }
    list.keep(&heap);
    let mask = mask_target.map(|(tex, _, _)| {
        list.keep(&tex);
        tex
    });
    let color = color_target.map(|(tex, _)| {
        list.keep(&tex);
        tex
    });
    RrPrep { mask, color }
}
