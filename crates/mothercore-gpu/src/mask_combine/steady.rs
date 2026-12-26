//! Distant lights held steady for DLSS Super Resolution: a light smaller than
//! a pixel, far brighter than what is around it, is held down before the
//! evaluation as the title's own TAAU does. Without it traffic lights and
//! headlights far away flash at night.
//!
//! Ported from PengVIn (`a9a718c0`, `crates/pengvin-gpu/src/external/steady.comp`
//! and `steady.rs`, GPL-3.0-or-later).

use super::*;

const VIEWS_IN: u32 = 2;
const ROOT: &str = "RootConstants(num32BitConstants=2, b0), DescriptorTable(SRV(t0, numDescriptors=2), UAV(u0))";

const SOURCE: &str = r#"
cbuffer Constants : register(b0)
{
    uint width;
    uint height;
};
Texture2D<float4> color_in : register(t0);
Texture2D<float4> exposure_in : register(t1);
RWTexture2D<float4> steadied : register(u0);

static const float3 LUMA = float3(0.2125, 0.7154, 0.0721);
// The title's exposed white, over the room a light has above it.
static const float EXPOSED = 1024.0 / 9.6 / 4.0;
static const float ROOM = 4.0;
static const float BRIGHTEST = 65504.0;

float light(float3 c)
{
    float l = dot(c, LUMA);
    return isfinite(l) ? clamp(l, 0.0, BRIGHTEST) : (l > 0.0 ? BRIGHTEST : 0.0);
}

[RootSignature(MC_STEADY_ROOT)]
[numthreads(8, 8, 1)]
void mc_steady_lights(uint3 id : SV_DispatchThreadID)
{
    if (id.x >= width || id.y >= height)
        return;
    int2 p = int2(id.xy);
    int2 last = int2(int(width) - 1, int(height) - 1);
    float4 c = color_in.Load(int3(p, 0));
    float k = exposure_in.Load(int3(0, 0, 0)).x * EXPOSED;
    float l = light(c.rgb);
    if (k > 0.0 && k < 1e30 && l * k > 1.0)
    {
        float held = 0.0;
        float weight = 0.0;
        [unroll] for (int y = -1; y <= 1; ++y)
        {
            [unroll] for (int x = -1; x <= 1; ++x)
            {
                float near = light(color_in.Load(int3(clamp(p + int2(x, y), int2(0, 0), last), 0)).rgb);
                float w = float((2 - abs(x)) * (2 - abs(y))) / (1.0 + k * near);
                held += w * near;
                weight += w;
            }
        }
        float limit = max(ROOM * held / weight, 1.0 / k);
        if (l > limit)
            c.rgb = min(c.rgb, BRIGHTEST) * (limit / l);
    }
    steadied[id.xy] = c;
}
"#;

/// `MOTHERCORE_STEADY_LIGHTS` (default on).
fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("MOTHERCORE_STEADY_LIGHTS").ok().is_none_or(|v| {
            !matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no")
        })
    })
}

/// The formats of a linear HDR colour, the only ones the exposure applies to.
fn hdr_format(format: DXGI_FORMAT) -> Option<DXGI_FORMAT> {
    sanitize_color_format(format).filter(|f| {
        matches!(*f, DXGI_FORMAT_R16G16B16A16_FLOAT | DXGI_FORMAT_R11G11B10_FLOAT | DXGI_FORMAT_R32G32B32A32_FLOAT)
    })
}

fn make(device: &ID3D12Device) -> Option<Pass> {
    let source = format!("#define MC_STEADY_ROOT \"{ROOT}\"\n{SOURCE}");
    make_for_device(device, &source, s!("mc_steady_lights"), "distant lights")
}

/// Records the pass: `color` and `exposure` readable, `out` enters and leaves
/// in [`REST`], `heap` holds at least three views and is this call's alone.
///
/// # Safety
/// `raw_list` is open, and all resources live until it has run.
unsafe fn dispatch(
    device: &ID3D12Device,
    raw_list: &ID3D12GraphicsCommandList,
    pass: &Pass,
    heap: &ID3D12DescriptorHeap,
    [color, exposure]: [(&ID3D12Resource, DXGI_FORMAT); 2],
    (out, out_format): (&ID3D12Resource, DXGI_FORMAT),
    render: [u32; 2],
) {
    // SAFETY: the caller's.
    unsafe {
        let step = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) as usize;
        let cpu = heap.GetCPUDescriptorHandleForHeapStart();
        let at = |i: u32| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu.ptr + i as usize * step };
        for (i, (resource, format)) in (0..VIEWS_IN).zip([color, exposure]) {
            let view = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: format,
                ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Texture2D: D3D12_TEX2D_SRV { MipLevels: 1, ..Default::default() },
                },
            };
            device.CreateShaderResourceView(Some(resource), Some(&view), at(i));
        }
        let view = D3D12_UNORDERED_ACCESS_VIEW_DESC {
            Format: out_format,
            ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
            Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                Texture2D: D3D12_TEX2D_UAV { MipSlice: 0, PlaneSlice: 0 },
            },
        };
        device.CreateUnorderedAccessView(Some(out), None::<&ID3D12Resource>, Some(&view), at(VIEWS_IN));

        let uav = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
        raw_list.ResourceBarrier(&[crate::host::transition(out, REST, uav)]);
        raw_list.SetDescriptorHeaps(&[Some(heap.clone())]);
        raw_list.SetComputeRootSignature(&pass.root);
        raw_list.SetPipelineState(&pass.pso);
        raw_list.SetComputeRoot32BitConstants(0, 2, render.as_ptr().cast(), 0);
        raw_list.SetComputeRootDescriptorTable(1, heap.GetGPUDescriptorHandleForHeapStart());
        raw_list.Dispatch(render[0].div_ceil(GROUP), render[1].div_ceil(GROUP), 1);
        raw_list.ResourceBarrier(&[crate::host::transition(out, uav, REST)]);
    }
}

/// `color` with its distant lights held steady, for an evaluation recorded
/// into `list` after this; none (the evaluation takes `color` itself) when
/// off, without the title's exposure, or for a colour that is not HDR. The
/// list's state is changed: the caller restores it after the evaluation.
pub(crate) fn record(
    list: &crate::host::HostList,
    color: &ID3D12Resource,
    exposure: Option<&ID3D12Resource>,
    render: [u32; 2],
    alloc_render: [u32; 2],
) -> Option<ID3D12Resource> {
    let exposure = exposure.filter(|_| enabled())?;
    // SAFETY: live resources of the caller's.
    let (color_desc, exposure_desc) = unsafe { (color.GetDesc(), exposure.GetDesc()) };
    let format = hdr_format(color_desc.Format)?;
    let (color_view, _, color_size) = valid_srv_desc(&color_desc)?;
    let (exposure_view, ..) = valid_srv_desc(&exposure_desc)?;
    if render.contains(&0) || render[0] > color_size[0] || render[1] > color_size[1] {
        return None;
    }
    let device = &crate::host::host()?.device;
    static MADE: OnceLock<Option<Pass>> = OnceLock::new();
    let pass = MADE.get_or_init(|| make(device)).as_ref()?;
    let size = [alloc_render[0].max(render[0]), alloc_render[1].max(render[1])];
    let out = acquire_from_pool(&COLOR_POOL, device, size, format)?;
    let heap = acquire_heap(device)?;
    list.flush_pending_barriers();
    // SAFETY: an open list, which keeps the output and the heap below; the
    // title's inputs are readable (`dlss::input_resource`).
    unsafe {
        let inputs = [(color, color_view), (exposure, exposure_view)];
        dispatch(device, &list.list, pass, &heap, inputs, (&out, format), render);
    }
    list.keep(&heap);
    list.keep(&out);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter, IDXGIFactory4};

    const SIDE: u32 = 16;

    fn buffer(device: &ID3D12Device, kind: D3D12_HEAP_TYPE, state: D3D12_RESOURCE_STATES, size: u64) -> ID3D12Resource {
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: size,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        let heap = D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() };
        let mut made: Option<ID3D12Resource> = None;
        unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made) }.unwrap();
        made.unwrap()
    }

    /// Runs the pass on WARP over a `SIDE` square of `color`; the red values.
    fn run(color: impl Fn(u32, u32) -> f32, exposure: f32) -> Vec<f32> {
        const FORMAT: DXGI_FORMAT = DXGI_FORMAT_R32G32B32A32_FLOAT;
        // A row of 16 such texels is the copy's 256 byte row.
        const ROW: usize = SIDE as usize * 4;
        let bytes = (ROW * SIDE as usize * 4) as u64;
        unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).unwrap();
            let warp: IDXGIAdapter = factory.EnumWarpAdapter().unwrap();
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(&warp, D3D_FEATURE_LEVEL_11_0, &mut device).unwrap();
            let device = device.unwrap();
            let kind = D3D12_COMMAND_LIST_TYPE_DIRECT;
            let queue: ID3D12CommandQueue =
                device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: kind, ..Default::default() }).unwrap();
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(kind).unwrap();
            let list: ID3D12GraphicsCommandList =
                device.CreateCommandList(0, kind, &allocator, None::<&ID3D12PipelineState>).unwrap();

            let copy = |texture: &ID3D12Resource, buffer: &ID3D12Resource, up: bool| {
                let image = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(texture),
                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
                };
                let linear = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(buffer),
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                        PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                            Offset: 0,
                            Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                                Format: FORMAT,
                                Width: SIDE,
                                Height: SIDE,
                                Depth: 1,
                                RowPitch: ROW as u32 * 4,
                            },
                        },
                    },
                };
                let (to, from) = if up { (&image, &linear) } else { (&linear, &image) };
                list.CopyTextureRegion(to, 0, 0, 0, from, None);
            };
            let mut kept = Vec::new();
            let mut input = |value: &dyn Fn(u32, u32) -> f32| {
                let texture = make_uav_texture(&device, [SIDE; 2], FORMAT, false).unwrap();
                let upload = buffer(&device, D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ, bytes);
                let mut at = std::ptr::null_mut();
                upload.Map(0, None, Some(&mut at)).unwrap();
                for y in 0..SIDE {
                    for x in 0..SIDE {
                        let v = value(x, y);
                        at.cast::<[f32; 4]>().add((y * SIDE + x) as usize).write([v, v, v, 0.5]);
                    }
                }
                upload.Unmap(0, None);
                let write = D3D12_RESOURCE_STATE_COPY_DEST;
                list.ResourceBarrier(&[crate::host::transition(&texture, REST, write)]);
                copy(&texture, &upload, true);
                list.ResourceBarrier(&[crate::host::transition(&texture, write, REST)]);
                kept.push(upload);
                texture
            };
            let color = input(&color);
            let exposure = input(&|_, _| exposure);
            let out = make_uav_texture(&device, [SIDE; 2], FORMAT, false).unwrap();
            let back = buffer(&device, D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST, bytes);
            let heap = device
                .CreateDescriptorHeap::<ID3D12DescriptorHeap>(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                    NumDescriptors: VIEWS,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    NodeMask: 0,
                })
                .unwrap();
            let pass = make(&device).unwrap();
            let inputs = [(&color, FORMAT), (&exposure, FORMAT)];
            dispatch(&device, &list, &pass, &heap, inputs, (&out, FORMAT), [SIDE; 2]);
            list.ResourceBarrier(&[crate::host::transition(&out, REST, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            copy(&out, &back, false);
            list.Close().unwrap();
            queue.ExecuteCommandLists(&[Some(windows::core::Interface::cast(&list).unwrap())]);
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            queue.Signal(&fence, 1).unwrap();
            // (A null event: the call returns when the fence is reached.)
            fence.SetEventOnCompletion(1, windows::Win32::Foundation::HANDLE::default()).unwrap();
            device.GetDeviceRemovedReason().unwrap();
            let mut at = std::ptr::null_mut();
            back.Map(0, None, Some(&mut at)).unwrap();
            let texels = std::slice::from_raw_parts(at.cast::<[f32; 4]>(), (SIDE * SIDE) as usize).to_vec();
            back.Unmap(0, None);
            assert!(texels.iter().all(|t| t[3] == 0.5), "the alpha is kept");
            texels.iter().map(|t| t[0]).collect()
        }
    }

    #[test]
    fn a_lone_light_is_held_down_and_the_rest_is_kept() {
        let at = |x: u32, y: u32| (y * SIDE + x) as usize;
        // Exposure 1: what is over 9.6 * 4 / 1024 may be held.
        let lone = run(|x, y| if (x, y) == (8, 8) { 1000.0 } else { 0.01 }, 1.0);
        assert!(lone[at(8, 8)] < 10.0 && lone[at(8, 8)] > 0.03, "{}", lone[at(8, 8)]);
        for (i, v) in lone.iter().enumerate().filter(|&(i, _)| i != at(8, 8)) {
            assert_eq!(*v, 0.01, "texel {i}");
        }
        // As wide as the pixels around it, it is no lone light.
        assert!(run(|_, _| 1000.0, 1.0).iter().all(|&v| v == 1000.0));
        // An exposure of nothing, or none at all, changes nothing.
        for exposure in [0.0, f32::INFINITY, f32::NAN] {
            let same = run(|x, y| if (x, y) == (8, 8) { 1000.0 } else { 0.01 }, exposure);
            assert_eq!(same[at(8, 8)], 1000.0, "{exposure}");
        }
    }

    #[test]
    fn only_hdr_colours_are_taken() {
        assert_eq!(hdr_format(DXGI_FORMAT_R16G16B16A16_TYPELESS), Some(DXGI_FORMAT_R16G16B16A16_FLOAT));
        assert_eq!(hdr_format(DXGI_FORMAT_R11G11B10_FLOAT), Some(DXGI_FORMAT_R11G11B10_FLOAT));
        for ldr in [DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R10G10B10A2_UNORM, DXGI_FORMAT_R16G16B16A16_UNORM] {
            assert_eq!(hdr_format(ldr), None);
        }
    }
}
