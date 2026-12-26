//! Indirect execution's arguments, bounded before the GPU reads them. The
//! title's own compute passes write most of them; a pass we drop or
//! translate wrongly leaves whatever the memory held (a slot nothing wrote
//! holds all ones), and a dispatch of billions of groups runs until the
//! host resets the display driver. So active records are copied and
//! bounded on the GPU into a device-local scratch buffer, just before
//! execution, by a compute shader of ours (HLSL compiled by the system's
//! compiler; a 5.1 shader with its root signature inside), leaving the
//! title's argument and count buffers untouched.
//!
//! Each clamp of a recording writes a place of the list's scratch buffer
//! of its own (`HostList::indirect_slot`), which stays in the common state
//! as the host copies do: what orders the record's write before the
//! clamp's read is the title's barrier to execute-indirect, widened to the
//! clamp's compute read (`crate::barriers` `Read::widen`), and the clamp's
//! write before the fetch one global barrier after it
//! (`crate::barriers::Wait::ClampAfter`). The notes' words are touched by
//! atomics only (in the source below), between clamps unordered. The
//! executions that read the scratch record no barrier of their own.
//!
//! When a count buffer is given, threads at or past `min(max, count)` return
//! immediately without reading uninitialized tail slots.
//!
//! The clamp runs the console's work: it keeps no budget of work and no
//! bound of its own, and a record that can be work runs in full, every
//! dimension kept. It changes a record in two cases only, each counted in
//! the list's notes (the words after word 0, which is not used):
//!
//! - A draw whose argument words are all ones (`0xFFFFFFFF`), or a dispatch
//!   with a dimension of all ones, is a slot the title has not filled: four
//!   billion groups in a dimension is no work any card finishes, and cut to
//!   the limit it would run millions of groups of garbage. Such a record
//!   runs empty (word 4 counts them). This is the garbage the clamp was
//!   made for (a record is not judged otherwise by how much work it asks).
//! - A dispatch's dimension over what the host runs: D3D12 runs at most
//!   65,535 groups in one (word 3 counts the records cut). A dispatch of a
//!   program that takes its first group's number is made in parts along x
//!   ([`bound_split`]), as many as the record asks ([`parts_for`]), so its x
//!   is never cut; y and z cannot be made in parts and are cut at the
//!   limit, as is the x of a dispatch made whole.
//!
//! Word 5 counts the records whose arguments the clamp changed in any way,
//! word 6 the records it read, words 1 and 2 the mesh groups asked (the
//! largest, the sum), words 7 to 9 the check of records executed as made.
//! What the notes hold at the end of a list's run is read by `crate::host`
//! (`HostList::budget`), which hands words 3 and 4 to [`noted`].
//!
//! The CPU does not know what a record the GPU wrote asks. It records as many
//! parts as the render size takes ([`ahead`]), each an execution of its own,
//! and one more execution for the rest (the tail): the clamp writes the rest's
//! parts and their count, and each sets its group base as an argument of the
//! signature ([`tail_signature`]). The count is 0 for every record the
//! parts ahead hold. Only where the host refuses that signature (or the
//! tail's memory) is x cut at what the parts ahead hold, counted as above.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D12::*;
use windows::core::{Interface, s};

use crate::host::{HostList, host};

// Written for both compilers `D3DCompile` may be: Microsoft's and, under
// Wine, vkd3d-shader's, which lacks `ByteAddressBuffer`/`RWByteAddressBuffer`
// methods, `[allow_uav_condition]`, and embedded `[RootSignature(...)]`.
// Root SRVs/UAVs take structured word buffers identically.
const SOURCE: &str = r#"
cbuffer Record : register(b0) {
    uint kind;
    uint stride;
    uint records;
    uint args_offset;
    // Bit 0: a count buffer bounds the records. Bit 2: one dispatch,
    // written as records of at most 65,535 groups in x each, as many as
    // the bits from 8 up say. Bit 3: the check below. Bit 4: the parts
    // past those go to the tail, their count after those.
    uint has_count;
    // (In the check: the program's tag.)
    uint count_offset;
    // The records of the execution before this dispatch's first: a count
    // buffer counts them too.
    uint first_record;
};
StructuredBuffer<uint> src_args : register(t0);
StructuredBuffer<uint> count_buf : register(t1);
RWStructuredBuffer<uint> dst_args : register(u0);
// The list's notes (word 0 is not used; the rest are in the module's
// documentation), touched by atomics only.
RWStructuredBuffer<uint> notes : register(u1);
// The tail's records: the group base, then the three counts.
RWStructuredBuffer<uint> tail_args : register(u2);
// The most groups D3D12 runs in one dimension of a dispatch.
static const uint LIMIT = 65535u;
// A word nothing wrote.
static const uint UNFILLED = 0xFFFFFFFFu;
// Whether the `words` argument words at `at` are all ones: a slot the title
// has not filled. No record that is work has every word so.
bool unfilled(uint at, uint words) {
    for (uint k = 0; k < words; k++) {
        if (src_args[at + k] != UNFILLED) {
            return false;
        }
    }
    return true;
}
// Whether a dimension of a dispatch is all ones.
bool unfilled_groups(uint3 g) {
    return g.x == UNFILLED || g.y == UNFILLED || g.z == UNFILLED;
}
// Each group notes its records' counts once, in group-shared memory, and
// one thread adds them to the list's notes: a global atomic a record, 64
// threads racing for one word, cost a round for each, and in memory the CPU
// maps every atomic crosses the bus on a card of its own.
groupshared uint largest_asked;
groupshared uint all_asked;
groupshared uint changed_count;
groupshared uint cut_count;
groupshared uint empty_count;
[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID, uint gi : SV_GroupIndex) {
    uint eff_count = records;
    // Bit 3: the check of one dispatch record executed as made (one group,
    // diagnostics): note word 7 counts a record that asks more than
    // 65,535 groups in a dimension, word 8 takes the largest x, word 9 the
    // tag of a program whose record did. No record is active then: nothing
    // else is written.
    if ((has_count & 8u) != 0) {
        if (id.x == 0) {
            uint at = args_offset / 4u;
            uint3 given = uint3(src_args[at], src_args[at + 1u], src_args[at + 2u]);
            uint was;
            if (max(given.x, max(given.y, given.z)) > LIMIT) {
                InterlockedAdd(notes[7], 1u, was);
                InterlockedMax(notes[9], count_offset, was);
            }
            InterlockedMax(notes[8], given.x, was);
        }
        eff_count = 0;
    }
    bool split = (has_count & 4u) != 0;
    bool tail = (has_count & 16u) != 0;
    uint parts = has_count >> 8;
    if ((has_count & 1u) != 0) {
        uint counted = count_buf[count_offset / 4u];
        eff_count = counted > first_record ? min(eff_count, counted - first_record) : 0u;
    }
    // Threads past the records take part in the group's sums (as 0)
    // and store nothing.
    bool active = id.x < eff_count;
    uint stride_words = stride / 4u;
    uint src_at = (args_offset / 4u) + id.x * stride_words;
    uint dst_at = id.x * stride_words;
    uint rkind = kind;
    uint asked = 0;
    bool cut = false;
    bool empty = false;
    uint2 draw_counts = uint2(0, 0);
    uint3 groups = uint3(0, 0, 0);
    uint3 orig = uint3(0, 0, 0);
    if (gi == 0) {
        largest_asked = 0;
        all_asked = 0;
        changed_count = 0;
        cut_count = 0;
        empty_count = 0;
    }
    if (active && rkind <= 1) {
        // Draws: vertex or index count, then instances; kept as they are
        // (a count is not a bound on work), but for a record nothing wrote.
        uint2 want = uint2(src_args[src_at], src_args[src_at + 1u]);
        orig = uint3(want.x, want.y, 0u);
        if (unfilled(src_at, rkind == 0 ? 4u : 5u)) {
            want = uint2(0, 0);
            empty = true;
        }
        draw_counts = want;
    } else if (active && rkind == 2) {
        uint3 given = uint3(src_args[src_at], src_args[src_at + 1u], src_args[src_at + 2u]);
        orig = given;
        if (unfilled_groups(given)) {
            empty = true;
        } else {
            // Every dimension as it is, but at the limit of the host's (the
            // title's counts are 32 bits).
            uint3 g = min(given, uint3(LIMIT, LIMIT, LIMIT));
            if (split) {
                // In parts, x is whole with a tail, else as much as the
                // parts hold (65,537 hold any x).
                uint most = (tail || parts > 65537u) ? 0xFFFFFFFFu : parts * LIMIT;
                g.x = min(given.x, most);
            }
            cut = g.x != given.x || g.y != given.y || g.z != given.z;
            groups = g;
        }
    } else if (active) {
        // Mesh dispatches, every dimension kept to the host's limit.
        uint3 g = uint3(src_args[src_at], src_args[src_at + 1u], src_args[src_at + 2u]);
        orig = g;
        if (unfilled_groups(g)) {
            g = uint3(0, 0, 0);
            empty = true;
        } else {
            uint3 c = min(g, uint3(LIMIT, LIMIT, LIMIT));
            cut = c.x != g.x || c.y != g.y || c.z != g.z;
            g = c;
        }
        asked = g.x;
        groups = g;
    }
    GroupMemoryBarrierWithGroupSync();
    if (active) {
        uint was;
        if (rkind > 2 && asked != 0) {
            // Diagnostics, in the notes' next words (below): the largest
            // group count a mesh record asked for, and the groups asked in
            // all.
            InterlockedMax(largest_asked, asked, was);
            InterlockedAdd(all_asked, min(asked, 1u << 24), was);
        }
        // Diagnostics: aggregate changed records in group-shared memory
        // instead of issuing per-thread global atomics, reusing the cached
        // original words instead of re-reading src_args.
        bool changed;
        if (rkind <= 1) {
            changed = draw_counts.x != orig.x || draw_counts.y != orig.y;
        } else {
            changed = groups.x != orig.x || groups.y != orig.y || groups.z != orig.z;
        }
        if (changed) {
            InterlockedAdd(changed_count, 1u, was);
        }
        if (cut) {
            InterlockedAdd(cut_count, 1u, was);
        }
        if (empty) {
            InterlockedAdd(empty_count, 1u, was);
        }
    }
    GroupMemoryBarrierWithGroupSync();
    // The group's own records: none for a group past a count buffer's
    // count (an execution may ask for thousands and count a few), which
    // touches the notes not at all.
    uint first = id.x - gi;
    uint n = eff_count > first ? min(64u, eff_count - first) : 0u;
    if (gi == 0 && n > 0) {
        uint was;
        if (rkind > 2 && all_asked != 0) {
            InterlockedMax(notes[1], largest_asked, was);
            InterlockedAdd(notes[2], all_asked, was);
        }
        InterlockedAdd(notes[6], n, was);
        if (changed_count != 0) {
            InterlockedAdd(notes[5], changed_count, was);
        }
        if (cut_count != 0) {
            InterlockedAdd(notes[3], cut_count, was);
        }
        if (empty_count != 0) {
            InterlockedAdd(notes[4], empty_count, was);
        }
    }
    if (!active) {
        return;
    }
    if (rkind <= 1) {
        dst_args[dst_at] = draw_counts.x;
        dst_args[dst_at + 1u] = draw_counts.y;
        for (uint off = 2u; off < stride_words; off += 1u) {
            dst_args[dst_at + off] = src_args[src_at + off];
        }
    } else {
        if (split) {
            for (uint part = 0; part < parts; part++) {
                uint before = part * LIMIT;
                uint x = groups.x > before ? min(groups.x - before, LIMIT) : 0u;
                dst_args[dst_at + part * 3u] = x;
                dst_args[dst_at + part * 3u + 1u] = groups.y;
                dst_args[dst_at + part * 3u + 2u] = groups.z;
            }
            if (tail) {
                uint held = parts * LIMIT;
                uint more = groups.x > held ? (groups.x - held - 1u) / LIMIT + 1u : 0u;
                dst_args[dst_at + parts * 3u] = more;
                for (uint k = 0; k < more; k++) {
                    uint base = held + k * LIMIT;
                    tail_args[k * 4u] = base;
                    tail_args[k * 4u + 1u] = min(groups.x - base, LIMIT);
                    tail_args[k * 4u + 2u] = groups.y;
                    tail_args[k * 4u + 3u] = groups.z;
                }
            }
            return;
        }
        dst_args[dst_at] = groups.x;
        dst_args[dst_at + 1u] = groups.y;
        dst_args[dst_at + 2u] = groups.z;
        for (uint off = 3u; off < stride_words; off += 1u) {
            dst_args[dst_at + off] = src_args[src_at + off];
        }
    }
}
"#;

struct Clamp {
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Clamp {}
// SAFETY: as above.
unsafe impl Sync for Clamp {}

fn clamp() -> Option<&'static Clamp> {
    static CLAMP: std::sync::OnceLock<Option<Clamp>> = std::sync::OnceLock::new();
    CLAMP
        .get_or_init(|| match make() {
            Ok(c) => Some(c),
            Err(e) => {
                tracing::warn!(error = %e, "no argument clamp: indirect execution dropped");
                None
            }
        })
        .as_ref()
}

/// Makes the clamp ahead of the title's first indirect call
/// (`MOTHERCORE_CLAMP_AHEAD`, on by default): [`clamp`] compiles HLSL with
/// the system's compiler and makes a pipeline, tens of milliseconds that
/// the first recording thread to execute indirectly otherwise spends inside
/// its recording, with every other recording thread that reaches an
/// indirect call meanwhile waiting on the same cell. Called when the title
/// makes its device (`crate::device::create`); the thread waits for the
/// host device another caller makes and never makes it itself, so the
/// device still comes from the thread it always came from.
pub(crate) fn prepare() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        if cfg!(test) || !crate::perf_flags::clamp_ahead() {
            return;
        }
        let spawned = std::thread::Builder::new().name("mothercore-clamp".into()).spawn(|| {
            let until = std::time::Instant::now() + std::time::Duration::from_secs(120);
            while crate::host::host_cell().get().is_none() {
                if std::time::Instant::now() >= until {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            let began = std::time::Instant::now();
            if clamp().is_some() {
                tracing::info!(
                    ms = format_args!("{:.1}", began.elapsed().as_secs_f64() * 1000.0),
                    "indirect: the argument clamp is made, ahead of its first use"
                );
            }
        });
        if let Err(e) = spawned {
            tracing::warn!(error = %e, "indirect: no thread to make the argument clamp ahead; made at its first use");
        }
    });
}

/// The clamp's pipeline: one of our own that any run can make, for what
/// the host says of itself in a pipeline's cached blob
/// (`crate::pipeline::blobs`).
pub(crate) fn own_pipeline() -> Option<&'static ID3D12PipelineState> {
    clamp().map(|c| &c.pso)
}

fn make() -> windows::core::Result<Clamp> {
    let device = &host().ok_or_else(windows::core::Error::empty)?.device;
    make_for(device)
}

fn make_for(device: &ID3D12Device) -> windows::core::Result<Clamp> {
    make_from(device, SOURCE)
}

/// The clamp compiled from `source`.
fn make_from(device: &ID3D12Device, source: &str) -> windows::core::Result<Clamp> {
    let mut code: Option<ID3DBlob> = None;
    let mut errors: Option<ID3DBlob> = None;
    // SAFETY: the source and names live through the call; out pointers ours.
    let compiled = unsafe {
        D3DCompile(
            source.as_ptr().cast(),
            source.len(),
            s!("clamp"),
            None,
            None,
            s!("main"),
            s!("cs_5_1"),
            0,
            0,
            &mut code,
            Some(&mut errors),
        )
    };
    if let Err(e) = compiled {
        if let Some(errors) = errors {
            // SAFETY: the blob's own bytes.
            let text = unsafe {
                std::slice::from_raw_parts(
                    errors.GetBufferPointer().cast::<u8>(),
                    errors.GetBufferSize(),
                )
            };
            tracing::warn!("argument clamp: its shader did not compile: {}", String::from_utf8_lossy(text));
        }
        return Err(e);
    }
    let code = code.ok_or_else(windows::core::Error::empty)?;
    let root = root_signature(device)?;
    // SAFETY: the blob's own bytes.
    unsafe {
        let bytes =
            std::slice::from_raw_parts(code.GetBufferPointer().cast::<u8>(), code.GetBufferSize());
        let pso = device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::transmute_copy(&root),
            CS: D3D12_SHADER_BYTECODE {
                pShaderBytecode: bytes.as_ptr().cast(),
                BytecodeLength: bytes.len(),
            },
            ..Default::default()
        })?;
        Ok(Clamp { root, pso })
    }
}

/// Constants b0 (seven words), SRVs t0..t1, and UAVs u0..u2.
fn root_signature(device: &ID3D12Device) -> windows::core::Result<ID3D12RootSignature> {
    crate::host::root_signature_from_params(
        device,
        &[
            crate::host::root_param_constants(0, 7),
            crate::host::root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_SRV, 0),
            crate::host::root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_SRV, 1),
            crate::host::root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 0),
            crate::host::root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 1),
            crate::host::root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 2),
        ],
    )
}

/// Minimum record byte stride for a supported PC indirect argument `kind`.
fn min_stride(kind: u32) -> Option<u32> {
    match kind {
        0 => Some(16),
        1 => Some(20),
        2 | 10 => Some(12),
        _ => None,
    }
}

/// Validates record alignment and returns the scratch byte size `stride * records`.
fn validate_layout(
    (kind, stride, records): (u32, u32, u32),
    src_offset: u64,
    count_offset: Option<u64>,
) -> Option<u64> {
    let min = min_stride(kind)?;
    if stride < min || !stride.is_multiple_of(4) || !src_offset.is_multiple_of(4) {
        return None;
    }
    if count_offset.is_some_and(|off| !off.is_multiple_of(4)) {
        return None;
    }
    let bytes = u64::from(stride).checked_mul(u64::from(records))?;
    (bytes <= u64::from(u32::MAX)).then_some(bytes)
}

/// The most groups of each part [`bound_split`] makes of a dispatch, and the
/// bytes between the parts' records.
pub(crate) const PART: u32 = 65_535;
pub(crate) const PART_BYTES: u64 = 12;

/// The parts a dispatch of `x` groups takes: D3D12's limit of [`PART`] groups
/// in a dimension is all that sets them, never the render size.
const fn parts_for(x: u32) -> u32 {
    x.div_ceil(PART)
}

/// The parts that hold any `x` a record can ask (65,537).
pub(crate) const MOST_PARTS: u32 = parts_for(u32::MAX);

/// The bytes of a record of the tail: the group base, then the three counts.
const TAIL_RECORD_BYTES: u32 = 16;

/// The bytes of the most records a tail can have: the parts past the fewest
/// the CPU records ahead.
pub(crate) const TAIL_BYTES: u64 = (MOST_PARTS - FEWEST_PARTS) as u64 * TAIL_RECORD_BYTES as u64;

/// The groups the largest record of [`OVER`] asks for each 16x16 tile of the
/// render size: the title's final gather of indirect light.
const TILE_GROUPS: u32 = 8;

/// The fewest parts recorded ahead: what every size up to 2560x1440 takes
/// (115,200 groups there).
const FEWEST_PARTS: u32 = 2;

/// The parts recorded ahead where the render size is not known yet: what
/// 7680x4320 takes (1,036,800 groups), the largest size the settings give.
/// 16384x16384, the largest plane D3D12 makes, takes 129.
const UNKNOWN_SIZE_PARTS: u32 = 16;

/// The 16x16 tiles of the render size the layer last gave the title
/// ([`renders_at`]), and of the largest plane the title presented
/// ([`presented`]); 0, none yet.
static RENDERED: AtomicU32 = AtomicU32::new(0);
static PRESENTED: AtomicU32 = AtomicU32::new(0);

/// The 16x16 tiles that cover `width` x `height` pixels.
fn tiles_of(width: u32, height: u32) -> u32 {
    width.div_ceil(16).saturating_mul(height.div_ceil(16))
}

/// The title's frame reset begins: what it renders at from here on is not
/// said yet ([`renders_at`] follows where DLSS or FSR answers; the title's
/// own upscaler picks a size of its own).
pub(crate) fn sizes_reset() {
    RENDERED.store(0, Relaxed);
}

/// The title is told to render at `width` x `height` (`crate::dlss`
/// `render_size`).
pub(crate) fn renders_at(width: u32, height: u32) {
    RENDERED.fetch_max(tiles_of(width, height), Relaxed);
}

/// The title presented a plane of `width` x `height`. It renders at no more
/// than its output's size, whichever upscaler it runs.
pub(crate) fn presented(width: u32, height: u32) {
    PRESENTED.fetch_max(tiles_of(width, height), Relaxed);
}

/// The most 16x16 tiles the title's render size can have now; 0, not known.
fn tiles() -> u32 {
    match RENDERED.load(Relaxed) {
        0 => PRESENTED.load(Relaxed),
        n => n,
    }
}

/// The parts the CPU records ahead of a dispatch's tail, by the title's render
/// size: how the parts are recorded, not how many a record may have
/// ([`parts_for`]).
pub(crate) fn ahead() -> u32 {
    ahead_at(tiles())
}

/// [`ahead`] at a render size of `tiles` tiles: the parts that hold the
/// groups of [`TILE_GROUPS`] for each, and at least [`FEWEST_PARTS`];
/// [`UNKNOWN_SIZE_PARTS`] where the size is not known (0).
fn ahead_at(tiles: u32) -> u32 {
    if tiles == 0 {
        return UNKNOWN_SIZE_PARTS;
    }
    parts_for(tiles.saturating_mul(TILE_GROUPS)).max(FEWEST_PARTS)
}

/// The signature of a dispatch's tail: a record sets the group base (the
/// dword `base.1` of root parameter `base.0` of `root`), then dispatches.
/// Made once for each; `None` where the host refuses it, said once.
pub(crate) fn tail_signature(root: &ID3D12RootSignature, base: (u32, u32)) -> Option<ID3D12CommandSignature> {
    // (The root signature is held, so that its address stays its own.)
    type Made = Vec<(ID3D12RootSignature, (u32, u32), Option<ID3D12CommandSignature>)>;
    static MADE: std::sync::Mutex<Made> = std::sync::Mutex::new(Vec::new());
    let mut made = MADE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, _, signature)) = made.iter().find(|(r, b, _)| r.as_raw() == root.as_raw() && *b == base) {
        return signature.clone();
    }
    let signature = match make_tail_signature(&host()?.device, root, base) {
        Ok(signature) => {
            #[cfg(feature = "diagnostics")]
            crate::passes::signature(&signature, D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH.0 as u32);
            Some(signature)
        }
        Err(e) => {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| {
                tracing::warn!(
                    error = %e,
                    "indirect dispatch: the host refused the signature that sets a part's first group; x past the parts \
                     recorded ahead is cut, and counted"
                );
            });
            None
        }
    };
    made.push((root.clone(), base, signature.clone()));
    signature
}

fn make_tail_signature(
    device: &ID3D12Device,
    root: &ID3D12RootSignature,
    (param, dword): (u32, u32),
) -> windows::core::Result<ID3D12CommandSignature> {
    let arguments = [
        D3D12_INDIRECT_ARGUMENT_DESC {
            Type: D3D12_INDIRECT_ARGUMENT_TYPE_CONSTANT,
            Anonymous: D3D12_INDIRECT_ARGUMENT_DESC_0 {
                Constant: D3D12_INDIRECT_ARGUMENT_DESC_0_1 {
                    RootParameterIndex: param,
                    DestOffsetIn32BitValues: dword,
                    Num32BitValuesToSet: 1,
                },
            },
        },
        D3D12_INDIRECT_ARGUMENT_DESC { Type: D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH, ..Default::default() },
    ];
    let desc = D3D12_COMMAND_SIGNATURE_DESC {
        ByteStride: TAIL_RECORD_BYTES,
        NumArgumentDescs: arguments.len() as u32,
        pArgumentDescs: arguments.as_ptr(),
        NodeMask: 0,
    };
    let mut signature: Option<ID3D12CommandSignature> = None;
    // SAFETY: the description and its arguments live through the call.
    unsafe { device.CreateCommandSignature(&desc, root, &mut signature)? };
    signature.ok_or_else(windows::core::Error::empty)
}

/// Where [`bound_split`] put a dispatch's parts.
pub(crate) struct Split {
    /// The parts recorded ahead, [`PART_BYTES`] apart from the offset on. With a
    /// tail, the count of its records is the word after them.
    pub(crate) ahead: (ID3D12Resource, u64),
    /// The tail's records.
    pub(crate) tail: Option<(ID3D12Resource, u64)>,
}

/// Records, in `list`, the non-destructive clamp of the record at `src` of
/// one dispatch that a program with a group base runs
/// (`mothercore_shader::emit::USER_GROUP_BASE`), one of [`OVER`], into a
/// device-local scratch buffer ([`record_clamp_at`]): `parts` ([`ahead`])
/// records follow each
/// other in the scratch buffer, of which the first has the first [`PART`]
/// groups in x and the next the ones after (empty if there are none). With
/// `tail` (the caller has the [`tail_signature`]) the groups past those have
/// records of their own, and a count. The
/// console runs 115,200 groups in one dispatch (the title's final
/// gather of indirect light: 8 for each 16x16 tile of 2560x1440); clamped
/// to what the host runs, the tiles at the bottom of the screen kept what
/// they showed before. 3840x2160 asks 259,200, more than two parts hold:
/// with two at every size, the record was cut to its first 65,535 and three
/// quarters of the screen kept old light. x is whole with a tail, and
/// without one cut past what the `parts` hold (counted, [`noted`]); y and z
/// are cut at [`PART`], and a record of all ones runs empty.
/// Where the records are. `None`, with
/// nothing recorded, for a number of parts the clamp's constants cannot
/// hold (more than the 2^24 its bits from [`PARTS_SHIFT`] up take, which a
/// render size never asks).
pub(crate) fn bound_split(list: &HostList, src: (&ID3D12Resource, u64), parts: u32, tail: bool) -> Option<Split> {
    let spec = (2, 12, 1);
    if parts >= 1u32 << (32 - PARTS_SHIFT) {
        return None;
    }
    validate_layout(spec, src.1, None)?;
    let (c, budget) = (clamp()?, list.budget()?);
    let tail = if tail && parts < MOST_PARTS { list.indirect_tail() } else { None };
    let bytes = u64::from(parts) * PART_BYTES + if tail.is_some() { 4 } else { 0 };
    let (dst, at) = list.indirect_slot(bytes)?;
    if let Some((records, _, true)) = &tail {
        crate::barriers::clamp_before(list, records);
    }
    let tail = tail.map(|(records, at, _)| (records, at));
    let to = tail.as_ref().map(|(records, at)| (records, *at));
    clamp_into_at(list, c, (&dst, at), to, budget, src, None, spec, in_parts(parts))
        .then_some(Split { ahead: (dst, at), tail })
}

/// Bits of the clamp's `has_count`: one dispatch in parts, whose number is
/// in the bits from [`PARTS_SHIFT`] up ([`in_parts`]).
const IN_PARTS: u32 = 4;
const PARTS_SHIFT: u32 = 8;
/// Bit of the clamp's `has_count`: the parts past those go to the tail.
const TAIL: u32 = 16;

/// The clamp's `how` for one dispatch in `parts` parts.
fn in_parts(parts: u32) -> u32 {
    IN_PARTS | parts << PARTS_SHIFT
}
/// The check of a record executed as made ([`record_check`]).
#[cfg(feature = "diagnostics")]
const CHECK: u32 = 8;

/// Records the clamp cut at the host's limit of groups in a dimension, and
/// records of all ones it ran empty, since the start (the notes' words 3 and
/// 4, as lists finish; see [`noted`]).
pub(crate) static CUT: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// The clamp's notes of a list's last run: `cut` records had a dimension
/// cut to [`PART`] (or x to what the parts hold, without a tail), `empty` records were all
/// ones (a slot the title had not filled) and ran empty. Counted ([`CUT`]),
/// and the first of each said. Called with the notes' words 3 and 4 where
/// the host takes the list's notes (`HostList::budget`).
pub(crate) fn noted(cut: u32, empty: u32) {
    if cut != 0 {
        CUT[0].fetch_add(u64::from(cut), Relaxed);
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::warn!(
                records = cut,
                limit = PART,
                "indirect dispatch: a dimension past the host's limit of groups, which could not be made in parts, is cut; \
                 counted"
            );
        });
    }
    if empty != 0 {
        CUT[1].fetch_add(u64::from(empty), Relaxed);
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::warn!(
                records = empty,
                "indirect execution: a record of all ones, a slot the title did not fill, runs empty; counted"
            );
        });
    }
}

/// Why an indirect dispatch of a program with a group base is executed as
/// the title made it, not in parts ([`bounded`]): what keeps its record at
/// or below [`PART`] groups in x (the numbers are for 3840x2160: 240 x 136
/// tiles of 16 pixels), or that nothing read says it can pass them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Bound {
    /// The CPU writes the count and caps it: the batch cull's blocks
    /// (at most 17 and 1,024).
    Cpu = 0,
    /// The writer adds a fixed amount once per group of a dispatch of its
    /// own (the classified gathers, at most 9,180 at 2160p; the
    /// reconstruction, 1,170 at 1080p; the water simulation, 1,024).
    Writer = 1,
    /// The writer adds once per 16x16 tile of the screen (at most 32,640;
    /// in parts at a size of more than [`PART`] tiles).
    Screen = 2,
    /// No bound is read for it, and nothing read says its record can pass
    /// the limit (it is not one of [`OVER`]); a diagnostics build checks
    /// every such record ([`record_check`]).
    Unread = 3,
}

/// The programs whose indirect dispatches are executed in parts
/// ([`bound_split`]): by their writer's arithmetic the record can pass
/// [`PART`] groups in x at a render size the layer gives.
/// By hash, in order.
const OVER: &[&str] = &[
    "0ea6fac38d096770", // DenoiseShadowMaskLDSPacked: by content
    "1f1fbd86759b3da2", // ProjDecalReduceClassification_Scalarized: 129,600 at 2160p
    "2dc364df5d3278b8", // FinalGather_0_1_1_0: 115,200 at 1440p
    "34992f2b65a789a5", // TemporalResolve1_Alpha: 129,600 at 2160p
    "559d9f0184e15fe3", // TraceShadowRays_Checkerboard: by content
    "71883e40620a567a", // TemporalResolve2_Opaque_FrameStatistics: 129,600 at 2160p
    "940c2635dc1312f4", // FinalGather_1_1_1_0: 115,200 at 1440p
    "b96880482a17f632", // ProjDecalReduceClassification_Vectorized
    "c4183d3cbee28e8e", // ProjDecalResolve_Vectorized
    "cad2edef5ecea3ba", // Transmission: 129,600 at 2160p
    "e4a9f58e3acfcf7b", // ProjDecalResolve_Scalarized
];

/// The programs whose record's bound is read ([`Bound`]), by hash, in
/// order.
const BOUNDED: &[(&str, Bound)] = &[
    ("0184869d6e47e5fa", Bound::Writer), // Gather_Classified_8
    ("037ba4fa5aecbf89", Bound::Writer), // Gather_Classified_15
    ("06796b9a23b4a7b1", Bound::Writer), // GatherRaymarchedLocalLightsClassified13
    ("0a4eca09cad151c0", Bound::Writer), // Gather_Classified_31
    ("0d6e8ac93ccea91b", Bound::Writer), // GatherRaymarchedLocalLightsClassified6
    ("13f18b271bfdaca6", Bound::Writer), // GatherRaymarchedLocalLightsClassified28
    ("1ac5f63486c4698b", Bound::Writer), // GatherRaymarchedLocalLightsClassified30
    ("20ab5ea44cad8dca", Bound::Writer), // GatherRaymarchedLocalLightsClassified3
    ("26cf79a814c4a7c8", Bound::Writer), // Gather_Classified_25
    ("2854b7f2e22168ed", Bound::Screen), // NearPlaneTileClassificationSingleRender_UseEarlyOut
    ("2862e80ae0bfbd1f", Bound::Writer), // Gather_Classified_5
    ("2d1a812e23c2b70f", Bound::Writer), // GatherRaymarchedLocalLightsClassified11
    ("2dc1a06791036e46", Bound::Writer), // GatherRaymarchedLocalLightsClassified8
    ("374e035a642e7955", Bound::Screen), // NearPlaneTileClassificationSingleRender_BoundsCheck_UseEarlyOut
    ("38c735dff962d023", Bound::Writer), // Sweep
    ("3b471c122be79b3e", Bound::Cpu), // BatchCullMeshlets
    ("481d8caa494c661c", Bound::Writer), // Gather_Classified_22
    ("4a88a9732b2f30c4", Bound::Writer), // GatherRaymarchedLocalLightsClassified10
    ("4c97c2ac777ebc3c", Bound::Writer), // GatherRaymarchedLocalLightsClassified5
    ("4c9cd93d98b9347f", Bound::Writer), // GatherRaymarchedLocalLightsClassified15
    ("4fed4bf6248dbea2", Bound::Writer), // GatherRaymarchedLocalLightsClassified29
    ("542917a7b1af4dcd", Bound::Writer), // GatherRaymarchedLocalLightsClassified21
    ("5b919f378a79b1a1", Bound::Writer), // GatherRaymarchedLocalLightsClassified19
    ("5d31643ffcd84085", Bound::Writer), // Gather_Classified_27
    ("5d6ccbb896943e8f", Bound::Screen), // NearPlaneTileClassificationSingleRender
    ("5e197ce95da2d6ad", Bound::Writer), // GatherRaymarchedLocalLightsClassified22
    ("63381c3250b287fa", Bound::Screen), // SpatialFilter_Std
    ("6697dff15287e544", Bound::Writer), // GatherRaymarchedLocalLightsClassified16
    ("6f47c21364591991", Bound::Screen), // NearPlaneTileClassificationSingleRender_BoundsCheck
    ("7398df71d31fc190", Bound::Writer), // GatherRaymarchedLocalLightsClassified4
    ("756fa3f4e4b4e935", Bound::Writer), // Gather_Classified_29
    ("764ca63daec9c616", Bound::Cpu), // BatchCullMeshlets_ParaboloidShadows
    ("776d835da5ffa646", Bound::Writer), // Gather_Classified_18
    ("782e8e19cfa21ce1", Bound::Writer), // GatherRaymarchedLocalLightsClassified12
    ("7a071f906f98311b", Bound::Writer), // GatherRaymarchedLocalLightsClassified20
    ("7c1419b5888b6d38", Bound::Writer), // Gather_Classified_4
    ("7cd148448c6f5f5e", Bound::Screen), // ClearTileSingleRender
    ("84eafa50504bc9ef", Bound::Writer), // Gather_Classified_16
    ("85f8e9aba7fde2a6", Bound::Writer), // Gather_Classified_20
    ("87df99711607dd60", Bound::Writer), // Gather_Classified_19
    ("8a7b68076089f7a8", Bound::Writer), // Gather_Classified_17
    ("8bbcbda6008eaa37", Bound::Writer), // Gather_Classified_2
    ("8d0899ce5fcf72a7", Bound::Writer), // GatherRaymarchedLocalLightsClassified9
    ("90f66a7ce8cd6085", Bound::Writer), // Gather_Classified_7
    ("9146291b38ea9ce1", Bound::Cpu), // BatchCullInitArgs
    ("915ed81ea580a276", Bound::Writer), // Gather_Classified_3
    ("919bafe017d59512", Bound::Writer), // Gather_Classified_11
    ("95233550c259a69e", Bound::Writer), // GatherRaymarchedLocalLightsClassified31
    ("962a7cfc5520cf4f", Bound::Writer), // GatherRaymarchedLocalLightsClassified7
    ("982f3cccd5c04294", Bound::Writer), // ReconstructRaymarchClassifiedNoAlpha
    ("9c15f00bc28065f6", Bound::Writer), // GatherRaymarchedLocalLightsClassified0
    ("9c6637ef8c1f1d96", Bound::Writer), // Gather_Classified_13
    ("a76402b7158613cf", Bound::Writer), // Gather_Classified_23
    ("a9983f75e1e974a1", Bound::Writer), // GatherRaymarchedLocalLightsClassified14
    ("aa1b3f9d32f16240", Bound::Screen), // FillTileSingleRender
    ("ab8bd5a9904baf76", Bound::Writer), // GatherRaymarchedLocalLightsClassified2
    ("b3077d23eaff71b8", Bound::Writer), // Gather_Classified_14
    ("b461734931c923ed", Bound::Writer), // GatherRaymarchedLocalLightsClassified18
    ("b4939788e50c1ed7", Bound::Writer), // Gather_Classified_12
    ("b90ad53ea8b086b0", Bound::Writer), // GatherRaymarchedLocalLightsClassified26
    ("bba90b2f0ff2eada", Bound::Writer), // Gather_Classified_9
    ("bc6ca78d5425c179", Bound::Writer), // Gather_Classified_1
    ("c33149466b5352ed", Bound::Writer), // Gather_Classified_28
    ("c5c4a7e31b5aa399", Bound::Writer), // GatherRaymarchedLocalLightsClassified27
    ("c7feccae4e01e454", Bound::Writer), // Gather_Classified_0
    ("ce30cb330ef34306", Bound::Writer), // Gather_Classified_10
    ("d1934235b4c1a802", Bound::Writer), // GatherRaymarchedLocalLightsClassified17
    ("d6328cc01ebc6026", Bound::Screen), // FillTileSingleRender_BoundsCheck
    ("d650520811a54b13", Bound::Screen), // ClearTileSingleRender_BoundsCheck
    ("d9978c76c746d809", Bound::Writer), // ReconstructRaymarchClassifiedFull
    ("dafaedf3b3cf3c09", Bound::Writer), // GatherRaymarchedLocalLightsClassified1
    ("db18772fff8e2c62", Bound::Writer), // Gather_Classified_21
    ("dd1a1a8167ae636e", Bound::Writer), // Gather_Classified_24
    ("df3aef23e6df0b24", Bound::Writer), // Gather_Classified_6
    ("e1efefa86dc88889", Bound::Writer), // ComputeTimestep
    ("e5008781a83e9e6d", Bound::Writer), // Gather_Classified_26
    ("e510f34f4e2abadb", Bound::Writer), // GatherRaymarchedLocalLightsClassified23
    ("e71c92f2a86c8760", Bound::Writer), // GatherRaymarchedLocalLightsClassified24
    ("e8dae012dd07a9ba", Bound::Cpu), // BatchCullMeshlets_ParaboloidShadows_Prev
    ("ede59e0c382bd4d9", Bound::Writer), // Gather_Classified_30
    ("fb251bdc3c450bd3", Bound::Writer), // GatherRaymarchedLocalLightsClassified25
    ("fc5e66f8f873d3bb", Bound::Cpu), // BatchCullMeshlets_Prev
    ("ff6fdf23ce0b9048", Bound::Screen), // SpatialFilter
];

/// Whether an indirect dispatch of program `hash` is executed as the title
/// made it, and why: every program but those of [`OVER`].
pub(crate) fn bounded(hash: &str) -> Option<Bound> {
    bounded_at(hash, tiles())
}

/// [`bounded`] at a render size of `tiles` 16x16 tiles.
fn bounded_at(hash: &str, tiles: u32) -> Option<Bound> {
    if OVER.binary_search(&hash).is_ok() {
        return None;
    }
    let bound = BOUNDED.binary_search_by(|(h, _)| (*h).cmp(hash)).map_or(Bound::Unread, |i| BOUNDED[i].1);
    (bound != Bound::Screen || tiles <= PART).then_some(bound)
}

/// Diagnostics: in `list`, before the execution of the record at `src` of a
/// program [`bounded`] exempts, one group of the clamp's pipeline that reads
/// the record and notes in the list's notes whether a dimension
/// passes [`PART`] (word 7) and the largest x (word 8). It writes no record
/// and charges nothing: no barrier after it. The title's barrier that
/// orders the clamp's read of a record (`crate::barriers` `Read::widen`)
/// orders it. Replaces the list's compute root signature and pipeline
/// (callers bind theirs after). False, with nothing recorded, if the
/// record or the clamp is not there.
#[cfg(feature = "diagnostics")]
pub(crate) fn record_check(list: &HostList, (src, src_offset): (&ID3D12Resource, u64), tag: u32) -> bool {
    let Some(bytes) = validate_layout((2, 12, 1), src_offset, None) else { return false };
    let (Some(c), Some(budget)) = (clamp(), list.budget()) else { return false };
    // SAFETY: a live D3D12 buffer resource.
    let base = unsafe { src.GetGPUVirtualAddress() };
    let (src_gpu, args_offset) = match src_offset.checked_add(bytes).filter(|&end| end <= u64::from(u32::MAX)) {
        Some(_) => (base, src_offset as u32),
        None => (base + src_offset, 0),
    };
    if !src_gpu.is_multiple_of(4) || !budget.is_multiple_of(4) {
        return false;
    }
    list.note_op(|| "check (ours, the group counts of a record executed as made by its count's bound)".to_owned());
    let constants = [2u32, 12, 1, args_offset, CHECK, tag, 0];
    // SAFETY: an open list; our root signature and pipeline; the record's
    // buffer and the list's notes, live. Nothing is written but the
    // notes' words 7 to 9, by atomics.
    unsafe {
        let l = &list.list;
        l.SetComputeRootSignature(&c.root);
        l.SetPipelineState(&c.pso);
        l.SetComputeRootUnorderedAccessView(4, budget);
        l.SetComputeRoot32BitConstants(0, 7, constants.as_ptr().cast(), 0);
        l.SetComputeRootShaderResourceView(1, src_gpu);
        l.SetComputeRootShaderResourceView(2, src_gpu);
        // Not written in the check mode.
        l.SetComputeRootUnorderedAccessView(3, budget);
        l.SetComputeRootUnorderedAccessView(5, budget);
        l.Dispatch(1, 1, 1);
    }
    true
}

/// Diagnostics, from the notes' words of a list's last run (word 7: exempt
/// records that asked more than [`PART`] groups in a dimension; word 8: the
/// largest x one asked; word 9: the tag of a program one of them was of,
/// its hash's first eight digits), since the last report.
#[cfg(feature = "diagnostics")]
pub(crate) static EXEMPT_ASKED: [std::sync::atomic::AtomicU64; 3] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 3];

/// The clamp into `list`'s scratch buffer `dst` from `at` bytes on, a place
/// no earlier clamp of the recording wrote (`HostList::indirect_slot`):
/// the scratch stays common, nothing orders the clamp's write after earlier
/// work (the title's barrier, widened, orders the record it reads), and one
/// global barrier orders it before the fetch.
#[allow(clippy::too_many_arguments)]
fn clamp_into_at(
    list: &HostList,
    c: &Clamp,
    (dst, at): (&ID3D12Resource, u64),
    tail: Option<(&ID3D12Resource, u64)>,
    budget: u64,
    src: (&ID3D12Resource, u64),
    count: Option<(&ID3D12Resource, u64)>,
    spec: (u32, u32, u32),
    how: u32,
) -> bool {
    let recorded = record_clamp_at(c, &list.list, (dst, at), tail, budget, src, count, spec, how);
    if recorded {
        crate::barriers::clamp_after(list, dst);
        if let Some((records, _)) = tail.filter(|(records, _)| records.as_raw() != dst.as_raw()) {
            crate::barriers::clamp_after(list, records);
        }
    }
    recorded
}

/// The most records one dispatch of the clamp runs: one thread a record, 64 to
/// a group, in D3D12's most groups of a dispatch (4,194,240).
const BATCH: u32 = PART * 64;

/// The dispatches of the clamp that run `records` records: the first record of
/// each, and how many it runs.
fn batches(records: u32) -> impl Iterator<Item = (u32, u32)> {
    (0..records.div_ceil(BATCH)).map(move |batch| {
        let first = batch * BATCH;
        (first, (records - first).min(BATCH))
    })
}

/// Records the clamp, the records written from `dst_at` bytes into `dst`,
/// with no barrier and no transition ([`record_passes`]), in as many
/// dispatches as the records take ([`batches`]). `how`:
/// [`in_parts`], one dispatch in parts ([`bound_split`], the parts past
/// those into `tail`); 0, not. False,
/// with nothing recorded, if the layout or the addresses do not fit the
/// clamp.
#[allow(clippy::too_many_arguments)]
fn record_clamp_at(
    c: &Clamp,
    l: &ID3D12GraphicsCommandList,
    (dst, dst_at): (&ID3D12Resource, u64),
    tail: Option<(&ID3D12Resource, u64)>,
    budget: u64,
    (src, src_offset): (&ID3D12Resource, u64),
    count: Option<(&ID3D12Resource, u64)>,
    (kind, stride, records): (u32, u32, u32),
    how: u32,
) -> bool {
    let Some(bytes) = validate_layout(
        (kind, stride, records),
        src_offset,
        count.map(|(_, off)| off),
    ) else {
        return false;
    };
    // SAFETY: live D3D12 buffer resources.
    let (src_base, dst_gpu) = unsafe { (src.GetGPUVirtualAddress(), dst.GetGPUVirtualAddress() + dst_at) };
    // (Without a tail nothing is written there.)
    // SAFETY: as above.
    let tail_gpu = tail.map_or(budget, |(records, at)| unsafe { records.GetGPUVirtualAddress() } + at);
    if ![src_base, dst_gpu, tail_gpu, budget].iter().all(|at| at.is_multiple_of(4)) {
        return false;
    }
    let how = how | if tail.is_some() { TAIL } else { 0 };
    let (src_gpu, args_offset) = match src_offset
        .checked_add(bytes)
        .filter(|&end| end <= u64::from(u32::MAX))
    {
        Some(_) => (src_base, src_offset as u32),
        None => {
            let Some(rebased) = src_base.checked_add(src_offset) else {
                return false;
            };
            (rebased, 0)
        }
    };
    let (count_gpu, has_count, count_offset) = match count {
        Some((buf, off)) => {
            // SAFETY: a live D3D12 buffer resource.
            let base = unsafe { buf.GetGPUVirtualAddress() };
            if !base.is_multiple_of(4) {
                return false;
            }
            match off.checked_add(4).filter(|&end| end <= u64::from(u32::MAX)) {
                Some(_) => (base, 1u32, off as u32),
                None => {
                    let Some(rebased) = base.checked_add(off) else {
                        return false;
                    };
                    (rebased, 1u32, 0u32)
                }
            }
        }
        None => (src_gpu, 0u32, 0u32),
    };
    let passes = batches(records).map(|(first, records)| {
        // (The layout's bytes fit 32 bits, from `args_offset` on too.)
        let before = first * stride;
        let constants = [kind, stride, records, args_offset + before, has_count | how, count_offset, first];
        (src_gpu, count_gpu, [dst_gpu + u64::from(before), tail_gpu], constants, records)
    });
    record_passes(c, l, budget, passes);
    true
}

/// One pass of the clamp: the source, count (or table) and destination (the
/// records', the tail's) GPU addresses, its constants, and its records.
type Pass = (u64, u64, [u64; 2], [u32; 7], u32);

/// Records `passes` into `l`, the passes alone (the caller orders them,
/// [`clamp_into_at`]).
fn record_passes(c: &Clamp, l: &ID3D12GraphicsCommandList, budget: u64, passes: impl Iterator<Item = Pass>) {
    // Diagnostics: counted.
    #[cfg(feature = "diagnostics")]
    crate::copystat::add(crate::copystat::C::IndirectBounded, 1);
    // SAFETY: an open list; our root signature and pipeline; live source,
    // count, scratch destination, and budget buffers. `src` and `count` stay
    // in `COMMON` / `GENERIC_READ` via implicit buffer promotion, and the
    // scratch destination stays `COMMON`, as the host copies do.
    unsafe {
        let mut bound = false;
        for (src_gpu, count_gpu, [dst_gpu, tail_gpu], constants, records) in passes {
            if !bound {
                l.SetComputeRootSignature(&c.root);
                l.SetPipelineState(&c.pso);
                l.SetComputeRootUnorderedAccessView(4, budget);
                bound = true;
            }
            l.SetComputeRoot32BitConstants(0, 7, constants.as_ptr().cast(), 0);
            l.SetComputeRootShaderResourceView(1, src_gpu);
            l.SetComputeRootShaderResourceView(2, count_gpu);
            l.SetComputeRootUnorderedAccessView(3, dst_gpu);
            l.SetComputeRootUnorderedAccessView(5, tail_gpu);
            l.Dispatch(records.div_ceil(64), 1, 1);
        }
    }
}

#[cfg(test)]
mod parts_tests {
    use super::{
        BATCH, BOUNDED, Bound, FEWEST_PARTS, MOST_PARTS, OVER, PART, TAIL_BYTES, TILE_GROUPS, UNKNOWN_SIZE_PARTS, ahead,
        ahead_at, batches, bounded_at, parts_for, presented, renders_at, sizes_reset, tiles_of,
    };

    /// The parts of a dispatch follow what its record asks and D3D12's limit
    /// alone: any 32-bit x is held, whatever the render size.
    #[test]
    fn the_parts_of_a_record_have_no_limit_but_the_hosts() {
        for (x, parts) in [
            (0, 0),
            (1, 1),
            (65_535, 1),
            (65_536, 2),
            (259_200, 4),
            // Past what 16384x16384 takes, the most a render size gave.
            (129 * PART + 1, 130),
            (1 << 24, 257),
            (1 << 31, 32_769),
            (u32::MAX - 1, 65_537),
        ] {
            assert_eq!(parts_for(x), parts, "{x}");
            assert!(u64::from(parts) * u64::from(PART) >= u64::from(x), "{x}");
        }
        assert_eq!(MOST_PARTS, 65_537);
        assert_eq!(u64::from(MOST_PARTS) * u64::from(PART), u64::from(u32::MAX));
        // The tail's memory holds the rest whatever was recorded ahead.
        assert_eq!(TAIL_BYTES, u64::from(MOST_PARTS - FEWEST_PARTS) * 16);
    }

    /// More records than one dispatch of the clamp runs go in more dispatches:
    /// each record once, in order, none refused.
    #[test]
    fn records_past_one_dispatch_of_the_clamp_are_batched() {
        assert_eq!(BATCH, 4_194_240);
        assert_eq!(batches(0).count(), 0);
        assert_eq!(batches(1).collect::<Vec<_>>(), [(0, 1)]);
        assert_eq!(batches(4_194_240).collect::<Vec<_>>(), [(0, 4_194_240)]);
        assert_eq!(batches(4_194_241).collect::<Vec<_>>(), [(0, 4_194_240), (4_194_240, 1)]);
        for records in [4_194_241, 10_000_000, u32::MAX] {
            let mut next = 0u32;
            for (first, n) in batches(records) {
                assert_eq!(first, next, "{records}");
                assert!(n > 0 && n.div_ceil(64) <= PART, "{records}");
                next += n;
            }
            assert_eq!(next, records);
        }
    }

    /// Rendered natively at each output size the settings give, at the
    /// largest they take typed in, and at DLSS's ultra quality of 3840x2160,
    /// the parts hold every group the final gather of indirect light asks.
    #[test]
    fn the_parts_ahead_hold_the_final_gather_at_every_size() {
        for (width, height, groups, parts) in [
            (1280, 720, 28_800, 2),
            (1920, 1080, 65_280, 2),
            (2560, 1440, 115_200, 2),
            (2960, 1664, 153_920, 3),
            (3440, 1440, 154_800, 3),
            (3840, 1600, 192_000, 3),
            (5120, 1440, 230_400, 4),
            (3840, 2160, 259_200, 4),
            (5120, 2160, 345_600, 6),
            (7680, 4320, 1_036_800, 16),
            // Past the 16 parts the clamp once had: a size the settings do
            // not give, up to the largest plane D3D12 makes.
            (15_360, 8_640, 4_147_200, 64),
            (16_384, 16_384, 8_388_608, 129),
        ] {
            let tiles = tiles_of(width, height);
            assert_eq!(tiles * TILE_GROUPS, groups, "{width}x{height}");
            assert_eq!(ahead_at(tiles), parts, "{width}x{height}");
            assert!(parts * PART >= groups, "{width}x{height}");
        }
    }

    /// The render size the layer gives the title counts; where it gives
    /// none (the title's own upscaler), the largest plane presented.
    #[test]
    fn the_parts_ahead_follow_the_render_size_over_a_frame_reset() {
        assert_eq!(ahead(), UNKNOWN_SIZE_PARTS, "no size known yet");
        presented(3840, 2160);
        assert_eq!(ahead(), 4);
        renders_at(1920, 1088);
        assert_eq!(ahead(), 2, "DLSS performance of 3840x2160");
        presented(1280, 720);
        sizes_reset();
        assert_eq!(ahead(), 4, "the title's own upscaler, up to the output's size");
        renders_at(2960, 1664);
        assert_eq!(ahead(), 3);
        sizes_reset();
        renders_at(3840, 2160);
        assert_eq!(ahead(), 4, "native");
    }

    /// One group a tile passes what the host runs in a dimension only at a
    /// size of more tiles than that.
    #[test]
    fn a_program_of_one_group_a_tile_goes_in_parts_only_past_the_limit() {
        let (screen, _) = BOUNDED.iter().find(|(_, bound)| *bound == Bound::Screen).unwrap();
        assert_eq!(bounded_at(screen, tiles_of(5120, 2160)), Some(Bound::Screen));
        assert_eq!(bounded_at(screen, tiles_of(7680, 4320)), None);
        assert_eq!(bounded_at(OVER[0], tiles_of(1280, 720)), None);
        assert_eq!(bounded_at("no such program", tiles_of(7680, 4320)), Some(Bound::Unread));
    }

    /// Both lists are searched by halves.
    #[test]
    fn the_programs_are_listed_in_order() {
        assert!(OVER.is_sorted());
        assert!(BOUNDED.is_sorted_by_key(|(hash, _)| *hash));
    }
}

/// What the clamp makes of one record, as its shader does (the tests of
/// the records, and the check of the shader on hardware, are made against
/// it).
#[cfg(test)]
struct Made {
    /// The words the execution reads from the record's place: a draw's two
    /// counts, a dispatch's three, and for a dispatch in parts three for
    /// each part.
    words: Vec<u32>,
    /// The counts after the clamp, before the parts (a draw's count and
    /// instances, then 0; a dispatch's groups).
    counts: [u32; 3],
    /// A dimension cut (word 3 of the notes).
    cut: bool,
    /// All ones: run empty (word 4).
    empty: bool,
}

/// [`Made`] for `record` (its words) of `kind` (0 draw, 1 indexed draw, 2
/// dispatch, 10 mesh dispatch), in `parts` parts if it is a dispatch.
#[cfg(test)]
fn reference(kind: u32, parts: Option<u32>, record: &[u32]) -> Made {
    let args = match kind {
        0 => 4,
        1 => 5,
        _ => 3,
    };
    let ones = |w: &u32| *w == u32::MAX;
    let empty = if kind <= 1 { record[..args].iter().all(ones) } else { record[..args].iter().any(ones) };
    if kind <= 1 {
        let counts = if empty { [0; 3] } else { [record[0], record[1], 0] };
        return Made { words: counts[..2].to_vec(), counts, cut: false, empty };
    }
    let given = [record[0], record[1], record[2]];
    let mut counts = if empty { [0; 3] } else { given.map(|g| g.min(PART)) };
    if let (Some(parts), false) = (parts, empty) {
        counts[0] = given[0].min(if parts > 65_537 { u32::MAX } else { parts * PART });
    }
    let cut = !empty && counts != given;
    let words = match parts {
        Some(parts) => (0..parts)
            .flat_map(|part| {
                let before = part * PART;
                let x = if counts[0] > before { (counts[0] - before).min(PART) } else { 0 };
                [x, counts[1], counts[2]]
            })
            .collect(),
        None => counts.to_vec(),
    };
    Made { words, counts, cut, empty }
}

/// What the clamp makes of a dispatch record in `parts` parts and a tail: the
/// record as if in as many parts as hold any, of which the first `parts` are
/// ahead, and the rest that have groups are the tail's records.
#[cfg(test)]
fn reference_with_tail(parts: u32, record: &[u32]) -> (Made, Vec<[u32; 4]>) {
    let mut made = reference(2, Some(MOST_PARTS), record);
    let rest = made.words.split_off(parts as usize * 3);
    let tail = (parts..)
        .zip(rest.chunks_exact(3))
        .filter(|(_, c)| c[0] != 0)
        .map(|(part, c)| [part * PART, c[0], c[1], c[2]])
        .collect();
    (made, tail)
}

#[cfg(test)]
mod record_tests {
    use super::{PART, SOURCE, reference, reference_with_tail};

    const ONES: u32 = u32::MAX;

    /// Records the old clamp cut or emptied for the work they ask run in
    /// full now: draws past 2^23 vertices, 2^26 instances and the old budget;
    /// dispatches past 2^20 groups in all, of every shape; mesh dispatches
    /// of every shape.
    #[test]
    fn records_over_the_old_caps_run_in_full() {
        for (kind, record) in [
            (0, vec![1 << 23, 1, 0, 0]),
            (0, vec![1 << 24, 1 << 27, 7, 11]),
            (0, vec![100_000, 1 << 20, 0, 0]),
            (0, vec![ONES, 1, 0, 0]),
            (0, vec![1, ONES, 0, 0]),
            (1, vec![1 << 23, 1 << 26, 1, 2, 3]),
        ] {
            let made = reference(kind, None, &record);
            assert_eq!(made.words, [record[0], record[1]], "{kind} {record:?}");
            assert!(!made.cut && !made.empty, "{kind} {record:?}");
        }
        // A dispatch made whole: any shape up to the host's limit in each dimension.
        for record in [[65_535, 65_535, 65_535], [65_535, 65_535, 1], [1, 65_535, 65_535], [4_096, 4_096, 64]] {
            let made = reference(2, None, &record);
            assert_eq!(made.words, record, "{record:?}");
            assert!(!made.cut && !made.empty, "{record:?}");
        }
        // In parts: y and z kept (the old clamp kept only a record of one group a dimension), and
        // x past the old 2^20 groups and the old 16 parts, with the parts a size takes.
        let made = reference(2, Some(4), &[259_200, 3, 2]);
        assert_eq!(made.words, [65_535, 3, 2, 65_535, 3, 2, 65_535, 3, 2, 62_595, 3, 2]);
        assert!(!made.cut);
        let made = reference(2, Some(19), &[1_200_000, 1, 1]);
        assert_eq!(made.words.len(), 19 * 3);
        assert_eq!(made.words.chunks(3).map(|c| u64::from(c[0])).sum::<u64>(), 1_200_000);
        assert!(!made.cut && !made.empty);
        let made = reference(2, Some(129), &[8_388_608, 1, 1]);
        assert_eq!(made.words.chunks(3).map(|c| u64::from(c[0])).sum::<u64>(), 8_388_608);
        assert!(!made.cut);
        // Mesh: y and z kept (the old clamp forced them to 1), x at the limit and not past it.
        for record in [[10, 7, 5], [65_535, 1, 1], [1, 65_535, 65_535]] {
            let made = reference(10, None, &record);
            assert_eq!(made.words, record, "{record:?}");
            assert!(!made.cut && !made.empty, "{record:?}");
        }
    }

    /// A record of all ones is a slot nothing wrote, and runs empty, of every
    /// kind; so does a dispatch with one dimension of ones, but not a draw
    /// with one word of ones among words of work.
    #[test]
    fn all_ones_records_run_empty_and_others_do_not() {
        assert_eq!(reference(0, None, &[ONES; 4]).words, [0, 0]);
        assert_eq!(reference(1, None, &[ONES; 5]).words, [0, 0]);
        for kind in [2, 10] {
            for parts in [None, Some(4)] {
                let made = reference(kind, parts, &[ONES; 3]);
                assert!(made.empty && !made.cut, "{kind} {parts:?}");
                assert!(made.words.iter().all(|&w| w == 0), "{kind} {parts:?}: {:?}", made.words);
                assert_eq!(made.words.len(), 3 * parts.unwrap_or(1) as usize);
            }
        }
        // Not all ones: the draw runs as asked. A dimension of ones: the dispatch runs empty.
        let made = reference(0, None, &[ONES, 1, 0, 0]);
        assert_eq!(made.words, [ONES, 1]);
        assert!(!made.empty);
        let made = reference(2, None, &[ONES, 1, 1]);
        assert_eq!(made.words, [0, 0, 0]);
        assert!(made.empty && !made.cut);
        let made = reference(10, None, &[1, ONES, 1]);
        assert_eq!(made.words, [0, 0, 0]);
        assert!(made.empty && !made.cut);
        // One group fewer is a count, cut to the limit.
        let made = reference(2, None, &[ONES - 1, 1, 1]);
        assert_eq!(made.words, [PART, 1, 1]);
        assert!(made.cut && !made.empty);
        // A draw's other words do not make it a record of work or not: the first two with
        // the rest all ones is a draw.
        let made = reference(0, None, &[3, 1, ONES, ONES]);
        assert_eq!(made.words, [3, 1]);
        assert!(!made.empty);
    }

    /// The host's limit of 65,535 groups in a dimension, where a record
    /// cannot be made in parts: counted as cut, not emptied.
    #[test]
    fn a_dimension_past_the_limit_is_cut_where_it_cannot_be_split() {
        for (kind, record, want) in [
            (2, [65_536, 1, 1], [65_535, 1, 1]),
            (2, [1, 65_536, 1], [1, 65_535, 1]),
            (2, [1, 1, 100_000], [1, 1, 65_535]),
            (2, [70_000, 70_000, 70_000], [65_535, 65_535, 65_535]),
            (10, [65_536, 2, 3], [65_535, 2, 3]),
            (10, [2, 65_536, 3], [2, 65_535, 3]),
        ] {
            let made = reference(kind, None, &record);
            assert_eq!(made.words, want, "{kind} {record:?}");
            assert!(made.cut && !made.empty, "{kind} {record:?}");
        }
        // In parts: y and z at the limit, x at what the parts hold.
        let made = reference(2, Some(2), &[259_200, 65_536, 1]);
        assert_eq!(made.words, [65_535, 65_535, 1, 65_535, 65_535, 1]);
        assert!(made.cut);
        let made = reference(2, Some(3), &[ONES - 1, 1, 1]);
        assert_eq!(made.words, [65_535, 1, 1, 65_535, 1, 1, 65_535, 1, 1]);
        assert!(made.cut);
        // Within the parts: nothing cut, and the parts after the record's last group are empty.
        let made = reference(2, Some(3), &[40_000, 1, 1]);
        assert_eq!(made.words, [40_000, 1, 1, 0, 1, 1, 0, 1, 1]);
        assert!(!made.cut);
    }

    /// With a tail, x past what the parts ahead hold runs in full, each group
    /// once; within them the tail is empty.
    #[test]
    fn no_x_is_cut_with_a_tail() {
        for x in [0, 1, 40_000, 131_070, 131_071, 259_200, 8_388_608, 1 << 31, ONES - 1] {
            let (made, tail) = reference_with_tail(2, &[x, 3, 2]);
            assert!(!made.cut && !made.empty, "{x}");
            assert_eq!(tail.is_empty(), x <= 2 * PART, "{x}");
            let mut next = u64::from(made.words[0]) + u64::from(made.words[3]);
            for [base, groups, y, z] in tail {
                assert_eq!(u64::from(base), next, "{x}");
                assert!((1..=PART).contains(&groups) && [y, z] == [3, 2], "{x}");
                next += u64::from(groups);
            }
            assert_eq!(next, u64::from(x));
        }
        // An unfilled record is still empty, and y and z still have the host's limit.
        let (made, tail) = reference_with_tail(2, &[ONES, 1, 1]);
        assert!(made.empty && tail.is_empty());
        let (made, _) = reference_with_tail(2, &[10, 65_536, 1]);
        assert!(made.cut);
    }

    /// What the notes say of cuts and empty records is counted, apart.
    #[test]
    fn cuts_and_empty_records_are_counted() {
        use super::{CUT, noted};
        use std::sync::atomic::Ordering::Relaxed;
        let before = [CUT[0].load(Relaxed), CUT[1].load(Relaxed)];
        noted(0, 0);
        assert_eq!([CUT[0].load(Relaxed), CUT[1].load(Relaxed)], before);
        noted(3, 0);
        noted(0, 2);
        assert_eq!([CUT[0].load(Relaxed) - before[0], CUT[1].load(Relaxed) - before[1]], [3, 2]);
    }

    /// The shader keeps none of the old bounds of work.
    #[test]
    fn the_shader_has_no_budget_and_no_caps_of_work() {
        for gone in [
            "BUDGET",
            "MOST_DRAW",
            "GROUPS",
            "1u << 27",
            "1u << 26",
            "1u << 23",
            "min(g.y, 1u)",
            "min(g.z, 1u)",
            "total_cost",
            "costs[",
            "fits[",
        ] {
            assert!(!SOURCE.contains(gone), "{gone}");
        }
        // What it keeps: the host's limit and the unfilled record.
        assert!(SOURCE.contains("static const uint LIMIT = 65535u;"));
        assert!(SOURCE.contains("static const uint UNFILLED = 0xFFFFFFFFu;"));
        assert_eq!(PART, 65_535);
    }
}

#[cfg(test)]
mod clamp_shader_tests {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
    use windows::Win32::Graphics::Direct3D::{D3D_FEATURE_LEVEL_12_0, ID3DBlob};
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
    use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
    use windows::core::{Interface, PCSTR, s};

    use super::{
        BATCH, PART, SOURCE, TAIL_BYTES, in_parts, make_for, make_tail_signature, record_clamp_at, reference,
        reference_with_tail,
    };

    #[test]
    fn clamp_shader_compiles_and_uses_group_aggregated_atomics() {
        assert!(SOURCE.contains("InterlockedAdd(notes[6], n, was)"));
        assert!(SOURCE.contains("InterlockedAdd(notes[5], changed_count, was)"));
        assert!(SOURCE.contains("InterlockedAdd(notes[3], cut_count, was)"));
        assert!(SOURCE.contains("InterlockedAdd(notes[4], empty_count, was)"));
        assert!(!SOURCE.contains("InterlockedAdd(notes[6], 1u"));
        assert!(!SOURCE.contains("InterlockedAdd(notes[5], 1u"));

        let mut code: Option<ID3DBlob> = None;
        let mut errors: Option<ID3DBlob> = None;
        // SAFETY: static source string and entry/target literals live for the call.
        let res = unsafe {
            D3DCompile(
                SOURCE.as_ptr().cast(),
                SOURCE.len(),
                PCSTR::null(),
                None,
                None,
                s!("main"),
                s!("cs_5_1"),
                0,
                0,
                &mut code,
                Some(&mut errors),
            )
        };
        assert!(res.is_ok(), "indirect clamp shader failed to compile: {res:?}");
        let blob = code.expect("compiled DXBC blob");
        // SAFETY: valid COM blob returned by D3DCompile.
        assert!(unsafe { blob.GetBufferSize() } > 0);
    }

    #[test]
    #[ignore = "requires a D3D12 device"]
    fn clamp_shader_executes_bit_exact_on_hardware() {
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: plain device creation on the default adapter.
        unsafe { D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device) }
            .expect("D3D12CreateDevice failed");
        let device = device.expect("D3D12 device");
        let clamp = make_for(&device).expect("compile clamp pipeline");

        // Helper for a mapped shared UAV buffer (CPU write-back + GPU read/write).
        let make_shared = |bytes: u64| -> (ID3D12Resource, *mut u32) {
            let heap = D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_CUSTOM,
                CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_WRITE_BACK,
                MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
                ..Default::default()
            };
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: bytes,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                ..Default::default()
            };
            let mut buf: Option<ID3D12Resource> = None;
            let mut ptr = std::ptr::null_mut();
            // SAFETY: plain creation and mapping of a CPU-accessible UAV buffer.
            unsafe {
                device
                    .CreateCommittedResource(
                        &heap,
                        D3D12_HEAP_FLAG_NONE,
                        &desc,
                        D3D12_RESOURCE_STATE_COMMON,
                        None,
                        &mut buf,
                    )
                    .expect("CreateCommittedResource failed");
                let b = buf.unwrap();
                b.Map(0, None, Some(&mut ptr)).expect("Map failed");
                std::ptr::write_bytes(ptr.cast::<u8>(), 0, bytes as usize);
                (b, ptr.cast::<u32>())
            }
        };

        const ONES: u32 = u32::MAX;
        // The argument words of a record of each kind.
        let words_of = |kind: u32| -> usize {
            match kind {
                0 => 4,
                1 => 5,
                _ => 3,
            }
        };
        // (name, kind, parts and whether a tail follows, records): the cases, each with buffers of
        // its own, clamped in one list and checked against `reference` and the notes it implies.
        let mut cases: Vec<(String, u32, Option<(u32, bool)>, Vec<Vec<u32>>)> = Vec::new();
        // 1. 70 draws across 2 groups: one of all ones (empty), one over the old caps (2^24
        // vertices in 2^27 instances: runs), one with a word of ones among work (runs).
        let draws: Vec<Vec<u32>> = (0..70u32)
            .map(|i| match i {
                5 => vec![ONES; 4],
                6 => vec![1 << 24, 1 << 27, 7, 11],
                7 => vec![ONES, 1, 0, 0],
                _ => vec![100, 3, 7, 11],
            })
            .collect();
        cases.push(("draws".to_owned(), 0, None, draws));
        // 2. Indexed draws: over the old caps, all ones, empty, and an ordinary one.
        cases.push((
            "indexed draws".to_owned(),
            1,
            None,
            vec![vec![1 << 23, 1 << 26, 1, 2, 3], vec![ONES; 5], vec![0; 5], vec![500, 2, 4, 5, 6]],
        ));
        // 3. 64 draws of 2^26 instances: the old budget of 2^27 let two run; all do.
        cases.push((
            "64 draws of 2^26 instances".to_owned(),
            0,
            None,
            (0..64u32).map(|i| vec![1, 1 << 26, i, i + 1]).collect(),
        ));
        // 4. One dispatch in parts: the groups asked in x (and y, z), the parts, and the groups
        // each part gets: the final gather of indirect light at 2560x1440 and 3840x2160,
        // fewer than the first part holds, more than the parts hold, past the old 2^20 groups
        // and 16 parts, the garbage of an argument nothing wrote, a dimension past the limit.
        for (x, y, z, parts) in [
            (115_200, 1, 1, 2),
            (259_200, 1, 1, 4),
            (40_000, 1, 1, 3),
            (259_200, 1, 1, 2),
            (1_200_000, 3, 2, 19),
            (8_388_608, 1, 1, 129),
            (ONES, 1, 1, 4),
            (ONES - 1, 1, 1, 2),
            (ONES, ONES, ONES, 4),
            (10, 65_536, 7, 2),
            (0, 0, 0, 2),
        ] {
            for tail in [false, true] {
                let name = format!("{x}x{y}x{z} in {parts} parts, tail {tail}");
                cases.push((name, 2, Some((parts, tail)), vec![vec![x, y, z]]));
            }
        }
        // 5. Dispatches made whole.
        cases.push((
            "dispatches".to_owned(),
            2,
            None,
            vec![
                vec![65_535, 65_535, 65_535],
                vec![65_536, 3, 2],
                vec![9, 65_536, 65_537],
                vec![ONES; 3],
                vec![ONES, 1, 1],
                vec![0; 3],
            ],
        ));
        // 6. Mesh dispatches: ordinary, over the old shape (y, z), all ones, over the limit.
        cases.push((
            "mesh".to_owned(),
            10,
            None,
            vec![vec![10, 1, 1], vec![50, 1, 1], vec![ONES; 3], vec![10, 7, 5], vec![100_000, 1, 1]],
        ));

        let bufs: Vec<_> = cases
            .iter()
            .map(|(_, kind, _, records)| {
                let (src, dst, notes) = (make_shared(4096), make_shared(4096), make_shared(256));
                let tail = make_shared(TAIL_BYTES);
                let w = words_of(*kind);
                // SAFETY: the records fit the 4096-byte mapped buffer.
                unsafe {
                    for (i, record) in records.iter().enumerate() {
                        for (k, word) in record.iter().enumerate() {
                            *src.1.add(i * w + k) = *word;
                        }
                    }
                }
                (src, dst, notes, tail)
            })
            .collect();

        // SAFETY: plain D3D12 command queue/list execution and fence sync.
        unsafe {
            let queue: ID3D12CommandQueue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                    Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                    ..Default::default()
                })
                .expect("CreateCommandQueue");
            let alloc: ID3D12CommandAllocator = device
                .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
                .expect("CreateCommandAllocator");
            let list: ID3D12GraphicsCommandList = device
                .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None)
                .expect("CreateCommandList");

            for ((name, kind, parts, records), (src, dst, notes, tail)) in cases.iter().zip(&bufs) {
                let stride = words_of(*kind) as u32 * 4;
                assert!(
                    record_clamp_at(
                        &clamp,
                        &list,
                        (&dst.0, 0),
                        matches!(parts, Some((_, true))).then_some((&tail.0, 0)),
                        notes.0.GetGPUVirtualAddress(),
                        (&src.0, 0),
                        None,
                        (*kind, stride, records.len() as u32),
                        parts.map_or(0, |(parts, _)| in_parts(parts)),
                    ),
                    "{name}"
                );
            }

            list.Close().expect("Close");
            queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("CreateFence");
            let event = CreateEventW(None, false, false, None).expect("CreateEventW");
            queue.Signal(&fence, 1).expect("Signal");
            fence.SetEventOnCompletion(1, event).expect("SetEventOnCompletion");
            WaitForSingleObject(event, INFINITE);
            let _ = CloseHandle(event);

            for ((name, kind, parts, records), (_, dst, notes, tail)) in cases.iter().zip(&bufs) {
                let w = words_of(*kind);
                // The notes' words: 1 and 2 the mesh groups asked (largest, sum), 3 the records
                // cut, 4 the records of all ones, 5 the records changed, 6 the records read.
                let mut sums = [0u32; 7];
                for (i, record) in records.iter().enumerate() {
                    let (made, rest) = match parts {
                        Some((parts, true)) => reference_with_tail(*parts, record),
                        _ => (reference(*kind, parts.map(|(parts, _)| parts), record), Vec::new()),
                    };
                    for (k, want) in rest.iter().enumerate() {
                        let got: [u32; 4] = std::array::from_fn(|word| *tail.1.add(k * 4 + word));
                        assert_eq!(got, *want, "{name}: tail record {k}");
                    }
                    if let Some((parts, true)) = parts {
                        assert_eq!(*dst.1.add(*parts as usize * 3), rest.len() as u32, "{name}: the tail's count");
                    }
                    let at = i * w;
                    for (k, want) in made.words.iter().enumerate() {
                        assert_eq!(*dst.1.add(at + k), *want, "{name}: record {i} word {k}");
                    }
                    if parts.is_none() {
                        // The words past the counts are the title's, as it wrote them.
                        for k in made.words.len()..w {
                            assert_eq!(*dst.1.add(at + k), record[k], "{name}: record {i} word {k}");
                        }
                    }
                    let orig = &record[..if *kind <= 1 { 2 } else { 3 }];
                    sums[3] += u32::from(made.cut);
                    sums[4] += u32::from(made.empty);
                    sums[5] += u32::from(&made.counts[..orig.len()] != orig);
                    sums[6] += 1;
                    if *kind == 10 && made.counts[0] != 0 {
                        sums[1] = sums[1].max(made.counts[0]);
                        sums[2] += made.counts[0].min(1 << 24);
                    }
                }
                if let Some((parts, tail)) = parts {
                    let past = *parts as usize * 3 + usize::from(*tail);
                    assert_eq!(*dst.1.add(past), 0, "{name}: nothing past the last part");
                }
                assert_eq!(*notes.1.add(0), 0, "{name}: word 0 is not used");
                for (k, want) in sums.iter().enumerate().skip(1) {
                    assert_eq!(*notes.1.add(k), *want, "{name}: notes word {k}");
                }
            }
        }
    }

    /// A device, a direct list to record into, and what runs it and waits.
    struct Run {
        device: ID3D12Device,
        queue: ID3D12CommandQueue,
        _alloc: ID3D12CommandAllocator,
        list: ID3D12GraphicsCommandList,
    }

    impl Run {
        fn new() -> Run {
            let mut device: Option<ID3D12Device> = None;
            // SAFETY: plain creation on the default adapter.
            unsafe {
                D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device).expect("D3D12CreateDevice");
                let device = device.expect("D3D12 device");
                let kind = D3D12_COMMAND_LIST_TYPE_DIRECT;
                let queue = device
                    .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: kind, ..Default::default() })
                    .expect("CreateCommandQueue");
                let alloc: ID3D12CommandAllocator = device.CreateCommandAllocator(kind).expect("CreateCommandAllocator");
                let list = device.CreateCommandList(0, kind, &alloc, None).expect("CreateCommandList");
                Run { device, queue, _alloc: alloc, list }
            }
        }

        /// A zeroed buffer the card writes and the CPU reads.
        fn buffer(&self, bytes: u64) -> (ID3D12Resource, *mut u32) {
            let heap = D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_CUSTOM,
                CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_WRITE_BACK,
                MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
                ..Default::default()
            };
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: bytes,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                ..Default::default()
            };
            let mut made: Option<ID3D12Resource> = None;
            let mut at = std::ptr::null_mut();
            // SAFETY: plain creation and mapping of a CPU-accessible buffer of `bytes` bytes.
            unsafe {
                self.device
                    .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut made)
                    .expect("CreateCommittedResource");
                let made = made.expect("buffer");
                made.Map(0, None, Some(&mut at)).expect("Map");
                std::ptr::write_bytes(at.cast::<u8>(), 0, bytes as usize);
                (made, at.cast())
            }
        }

        /// The clamp's writes to `buffer` before the fetch of an execution.
        fn fetch_after(&self, buffer: &ID3D12Resource) {
            // SAFETY: an open list; the barrier borrows the live buffer.
            unsafe {
                self.list.ResourceBarrier(&[D3D12_RESOURCE_BARRIER {
                    Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
                    Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                    Anonymous: D3D12_RESOURCE_BARRIER_0 {
                        Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                            pResource: std::mem::transmute_copy(buffer),
                            Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                            StateBefore: D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                            StateAfter: D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT,
                        }),
                    },
                }]);
            }
        }

        fn finish(&self) {
            // SAFETY: plain submission and wait on a fence.
            unsafe {
                self.list.Close().expect("Close");
                self.queue.ExecuteCommandLists(&[Some(self.list.cast().unwrap())]);
                let fence: ID3D12Fence = self.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("CreateFence");
                let event = CreateEventW(None, false, false, None).expect("CreateEventW");
                self.queue.Signal(&fence, 1).expect("Signal");
                fence.SetEventOnCompletion(1, event).expect("SetEventOnCompletion");
                WaitForSingleObject(event, INFINITE);
                let _ = CloseHandle(event);
                self.device.GetDeviceRemovedReason().expect("the device is still there");
            }
        }
    }

    /// A dispatch in two parts and a tail runs each group once with its own
    /// number, whatever its x: the clamp, the signature that sets the group
    /// base and the count, executed.
    #[test]
    #[ignore = "requires a D3D12 device"]
    fn a_tail_runs_every_group_past_the_parts_ahead_on_hardware() {
        const GROUPS: &str = "cbuffer Base : register(b0) { uint pad; uint base; };
            RWStructuredBuffer<uint> seen : register(u0);
            [numthreads(1, 1, 1)] void main(uint3 g : SV_GroupID) {
                uint was;
                InterlockedAdd(seen[0], 1u, was);
                InterlockedAdd(seen[1], base + g.x, was);
                InterlockedMax(seen[2], base + g.x, was);
            }";
        const AHEAD: u32 = 2;
        for x in [40_000u32, 131_070, 131_071, 300_000, 10_000_003] {
            let run = Run::new();
            let clamp = make_for(&run.device).expect("clamp");
            let root = crate::host::root_signature_from_params(
                &run.device,
                &[
                    crate::host::root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 0),
                    crate::host::root_param_constants(0, 2),
                ],
            )
            .expect("root signature");
            let signature = make_tail_signature(&run.device, &root, (1, 1)).expect("tail signature");
            let mut code: Option<ID3DBlob> = None;
            let (src, words) = run.buffer(4096);
            let (dst, _) = run.buffer(4096);
            let (tail, _) = run.buffer(TAIL_BYTES);
            let (notes, _) = run.buffer(256);
            let (seen, got) = run.buffer(256);
            // SAFETY: a list of ours, live buffers of ours, the record in the mapped source.
            unsafe {
                D3DCompile(
                    GROUPS.as_ptr().cast(),
                    GROUPS.len(),
                    PCSTR::null(),
                    None,
                    None,
                    s!("main"),
                    s!("cs_5_1"),
                    0,
                    0,
                    &mut code,
                    None,
                )
                .expect("compile");
                let code = code.expect("code");
                let pso: ID3D12PipelineState = run
                    .device
                    .CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                        pRootSignature: std::mem::transmute_copy(&root),
                        CS: D3D12_SHADER_BYTECODE {
                            pShaderBytecode: code.GetBufferPointer(),
                            BytecodeLength: code.GetBufferSize(),
                        },
                        ..Default::default()
                    })
                    .expect("pipeline");
                for (k, word) in [x, 1, 1].into_iter().enumerate() {
                    *words.add(k) = word;
                }
                let notes = notes.GetGPUVirtualAddress();
                let to = Some((&tail, 0));
                assert!(record_clamp_at(
                    &clamp, &run.list, (&dst, 0), to, notes, (&src, 0), None, (2, 12, 1), in_parts(AHEAD)
                ));
                run.fetch_after(&dst);
                run.fetch_after(&tail);
                run.list.SetComputeRootSignature(&root);
                run.list.SetPipelineState(&pso);
                run.list.SetComputeRootUnorderedAccessView(0, seen.GetGPUVirtualAddress());
                let argument =
                    D3D12_INDIRECT_ARGUMENT_DESC { Type: D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH, ..Default::default() };
                let mut plain: Option<ID3D12CommandSignature> = None;
                let desc = D3D12_COMMAND_SIGNATURE_DESC {
                    ByteStride: 12,
                    NumArgumentDescs: 1,
                    pArgumentDescs: &argument,
                    NodeMask: 0,
                };
                run.device.CreateCommandSignature(&desc, None::<&ID3D12RootSignature>, &mut plain).expect("signature");
                let plain = plain.expect("signature");
                for part in 0..AHEAD {
                    run.list.SetComputeRoot32BitConstant(1, part * PART, 1);
                    run.list.ExecuteIndirect(&plain, 1, &dst, u64::from(part) * 12, None, 0);
                }
                run.list.ExecuteIndirect(&signature, super::MOST_PARTS - AHEAD, &tail, 0, &dst, u64::from(AHEAD) * 12);
                run.finish();
                let sum = (0..x).fold(0u32, u32::wrapping_add);
                assert_eq!([*got, *got.add(1), *got.add(2)], [x, sum, x - 1], "{x}");
            }
        }
    }

    /// One record more than a dispatch of the clamp runs, and a count buffer
    /// that counts all but the last: every counted record is clamped, in both
    /// dispatches, and the one past the count is not touched.
    #[test]
    #[ignore = "requires a D3D12 device"]
    fn records_past_one_dispatch_of_the_clamp_are_clamped_on_hardware() {
        const RECORDS: u32 = BATCH + 70;
        let run = Run::new();
        let clamp = make_for(&run.device).expect("clamp");
        let bytes = u64::from(RECORDS) * 16;
        let ((src, given), (dst, got)) = (run.buffer(bytes), run.buffer(bytes));
        let ((notes, noted), (count, counted)) = (run.buffer(256), run.buffer(256));
        // SAFETY: a list of ours; the mapped buffers hold `RECORDS` records of four words.
        unsafe {
            *counted = RECORDS - 1;
            for i in 0..RECORDS as usize {
                for k in 0..4 {
                    *given.add(i * 4 + k) = i as u32 + 1 + k as u32;
                }
            }
            let notes = notes.GetGPUVirtualAddress();
            let spec = (0, 16, RECORDS);
            assert!(record_clamp_at(&clamp, &run.list, (&dst, 0), None, notes, (&src, 0), Some((&count, 0)), spec, 0));
            run.finish();
            for i in 0..RECORDS as usize {
                for k in 0..4 {
                    let want = if i as u32 == RECORDS - 1 { 0 } else { i as u32 + 1 + k as u32 };
                    assert_eq!(*got.add(i * 4 + k), want, "record {i} word {k}");
                }
            }
            assert_eq!(*noted.add(6), RECORDS - 1, "the records read");
        }
    }
}
