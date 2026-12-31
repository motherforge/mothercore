//! The title's walk that turns a ray-tracing scene's entities into instances,
//! done by ours (`mothercore-rt-gather`) at its one call
//! (`MOTHERCORE_RT_GATHER`: on unless `0` or `off`).
//!
//! Our walk looks at a block of the scene's records, reading only, and commits
//! it in the title's order through the title's own functions. A helper thread
//! of ours looks at blocks ahead of the walk's thread; the commit never leaves
//! that thread. The calls, their order and what they are given are the
//! title's, so the scene is the title's scene.
//!
//! - `MOTHERCORE_RT_GATHER=0`: the title's walk, nothing written into it.
//! - `MOTHERCORE_RT_GATHER_HELPER=0`: our walk without the helper.
//!
//! Every call it relies on is compared with the build's bytes before anything
//! is written; any difference leaves the title's walk. The walk and what
//! drives it come from EngineHook (see NOTICE).

mod hand;
mod helpers;
mod ours;
mod places;

use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use mothercore_rt_gather::compare::ARMS;
use mothercore_rt_gather::fade::fade;
use mothercore_rt_gather::head::Tangent;
use mothercore_rt_gather::lanes;
use mothercore_rt_gather::mem::Process;
use mothercore_rt_gather::title::Title;

use places::{Form, PLACES, Places, ROWS};

/// The build whose places these are, by the start of its hash.
const BUILD_1_0_2_1: &str = "b99f876b74d4a77f";

/// Records of a block: looked at together, then committed.
const BLOCK: u32 = 64;

/// The title's functions (absolute), set by `install`: its walk, "find or
/// make the geometry", "add an instance", the function of each arm (in the
/// order of [`ARMS`]), the simple models' for a strand, "near", the walk's last
/// one and the row of the tagged kinds.
static WALK: AtomicUsize = AtomicUsize::new(0);
static GEOMETRY: AtomicUsize = AtomicUsize::new(0);
static INSTANCE: AtomicUsize = AtomicUsize::new(0);
static GIVEN: [AtomicUsize; ARMS.len()] = [const { AtomicUsize::new(0) }; ARMS.len()];
static PART: AtomicUsize = AtomicUsize::new(0);
static NEAR: AtomicUsize = AtomicUsize::new(0);
static TAIL: AtomicUsize = AtomicUsize::new(0);
static TAGGED: AtomicUsize = AtomicUsize::new(0);
/// [`PLACES`] as absolute addresses.
static AT: OnceLock<Places> = OnceLock::new();

/// The title's walk.
type WalkFn = extern "system" fn(usize, usize, usize, usize) -> usize;
type GeometryFn = extern "system" fn(
    usize, usize, usize, usize, usize, usize, usize, usize, usize, usize, usize,
    usize, usize, usize, usize, usize, usize, usize, usize, usize, usize,
) -> usize;
type InstanceFn =
    extern "system" fn(usize, usize, usize, usize, usize, usize, usize, usize, usize, usize, usize, usize, usize) -> usize;
type GivenFn = extern "system" fn(usize, usize, usize, usize, usize, usize, usize, usize) -> usize;
type NearFn = extern "system" fn(usize, usize, usize, usize, usize, usize, usize, usize) -> usize;
type TailFn = extern "system" fn(usize) -> usize;
type TaggedFn = extern "system" fn(usize, usize, usize) -> usize;

/// Whether ours does the walk.
fn ours_asked(value: Option<&str>) -> bool {
    !value.map(str::trim).is_some_and(|v| v == "0" || v.eq_ignore_ascii_case("off"))
}

/// Puts the walk in place of the title's, on the build it is for. Call before
/// the title runs.
pub fn install(blake3_hex: &str, base: usize) {
    if !ours_asked(std::env::var("MOTHERCORE_RT_GATHER").ok().as_deref()) {
        tracing::info!("ray-tracing instances: the title's own walk (MOTHERCORE_RT_GATHER=0)");
        return;
    }
    if !blake3_hex.to_ascii_lowercase().starts_with(BUILD_1_0_2_1) {
        return;
    }
    if !lanes::fits() {
        tracing::info!("ray-tracing instances: no AVX2 and FMA here; the title's own walk");
        return;
    }
    // Every call first, before the first write.
    for row in &ROWS {
        // SAFETY: inside the image of the build the places are of.
        let found = unsafe { ((base + row.at) as *const [u8; 5]).read_unaligned() };
        if found != row.bytes() {
            tracing::warn!("ray-tracing instances: title+{:#x} is not the build's code; the title's own walk", row.at);
            return;
        }
    }
    // The functions before the calls: a call sent to ours finds them set.
    for row in &ROWS {
        let slot = match row.form {
            Form::Walk => &WALK,
            Form::Geometry => &GEOMETRY,
            Form::Instance | Form::Spot | Form::Strand | Form::Body(_) | Form::Scene => &INSTANCE,
            Form::Given(which) => &GIVEN[which],
            Form::Part => &PART,
            Form::Near(_) => &NEAR,
            Form::Tail => &TAIL,
            Form::Tagged => &TAGGED,
        };
        slot.store(base + row.calls, Ordering::Release);
    }
    let _ = AT.set(PLACES.at(base));
    let logical = std::thread::available_parallelism().map_or(1, |n| n.get());
    helpers::take(logical >= helpers::PROCESSORS && !std::env::var("MOTHERCORE_RT_GATHER_HELPER").is_ok_and(|v| matches!(v.trim(), "0" | "off")));
    // Ours calls the title's functions itself, so only the walk's own call is written.
    for row in ROWS.iter().filter(|row| row.form == Form::Walk) {
        let hook = ours::walk as *const () as usize;
        // SAFETY: a call just compared with the build's; no title thread runs yet.
        if let Err(error) = unsafe { mothercore_loader::call_site(base + row.at, &row.bytes(), hook) } {
            tracing::warn!(%error, "ray-tracing instances: the call at title+{:#x} is not ours", row.at);
        }
    }
    tracing::info!(
        form = lanes::form().0,
        helper = helpers::taken(),
        "ray-tracing instances: gathered by our walk (MOTHERCORE_RT_GATHER=0: the title's own)"
    );
}

/// A function of the title at `at` (absolute), as `F`.
///
/// # Safety
/// `at` is the address of a function of the title with the signature `F`.
unsafe fn title<F: Copy>(at: usize) -> F {
    debug_assert_eq!(size_of::<F>(), size_of::<usize>());
    // SAFETY: by contract.
    unsafe { std::mem::transmute_copy(&at) }
}

/// The title's function kept in `slot`, as `F`.
///
/// # Safety
/// `F` is the signature of the function whose address `install` puts there.
unsafe fn kept<F: Copy>(slot: &AtomicUsize) -> F {
    // SAFETY: by contract; `install` fills the slots before it writes a call.
    unsafe { title(slot.load(Ordering::Acquire)) }
}

/// Room the title's getters write whole rows into with aligned stores.
#[repr(C, align(16))]
struct Rows([[f32; 4]; 4]);

/// The title's pure functions, asked on the thread that runs its walk.
struct Asked(&'static Places);

impl Asked {
    /// The function at `slot` of the class of `entity`.
    ///
    /// # Safety
    /// `entity` is a live entity of the title.
    unsafe fn slot(entity: u64, slot: usize) -> usize {
        // SAFETY: by contract; an entity begins with its class's table.
        unsafe { (((entity as *const usize).read() + slot) as *const usize).read() }
    }

    fn rows(&self, entity: u64, slot: usize) -> Rows {
        let mut out = Rows([[0.0; 4]; 4]);
        // SAFETY: the look asks for live entities only; the getter of every class
        // writes its answer into the room given and nothing else.
        unsafe {
            let f: unsafe extern "system" fn(u64, *mut Rows) = std::mem::transmute(Self::slot(entity, slot));
            f(entity, &mut out);
        }
        out
    }

    fn word(&self, entity: u64, slot: usize) -> u64 {
        // SAFETY: as `rows`; these getters only answer.
        unsafe {
            let f: unsafe extern "system" fn(u64) -> u64 = std::mem::transmute(Self::slot(entity, slot));
            f(entity)
        }
    }
}

impl Tangent for Asked {
    fn tan(&self, radians: f32) -> f32 {
        // SAFETY: the title's `tanf`, set from the verified row.
        unsafe { std::mem::transmute::<usize, unsafe extern "C" fn(f32) -> f32>(self.0.tan)(radians) }
    }
}

impl Title for Asked {
    fn centre(&self, entity: u64) -> [f32; 4] {
        self.rows(entity, self.0.slot_centre).0[0]
    }
    fn matrix(&self, entity: u64) -> [[f32; 4]; 4] {
        self.rows(entity, self.0.slot_matrix).0
    }
    fn bounds(&self, entity: u64) -> [[f32; 4]; 4] {
        self.rows(entity, self.0.slot_bounds).0
    }
    fn body_picture(&self, id: u32) -> u64 {
        let mut out = [0u64; 3];
        // SAFETY: a search of the title's tables that fills the room given and writes
        // nothing else.
        unsafe {
            let f = std::mem::transmute::<usize, unsafe extern "system" fn(*mut [u64; 3], u32) -> usize>(self.0.body_picture);
            f(&mut out, id);
        }
        out[0]
    }
    fn body_frame(&self, rows: &[[f32; 4]; 4], axis: [f32; 4], place: [f32; 4], n: [f32; 5], turn: u32, number: u32) -> [[f32; 4]; 4] {
        type Frame = unsafe extern "system" fn(*mut Rows, *const Rows, *const Rows, *const Rows, f32, f32, f32, u32, u32, f32, f32);
        let one = |v: [f32; 4]| Rows([v, [0.0; 4], [0.0; 4], [0.0; 4]]);
        let (mut out, rows, axis, place) = (Rows([[0.0; 4]; 4]), Rows(*rows), one(axis), one(place));
        // SAFETY: the function and its callees only read what they are
        // given and the title's constants and fill the answer (contract);
        // the rows and the axis are aligned as it reads them.
        unsafe { std::mem::transmute::<usize, Frame>(self.0.body_frame)(&mut out, &rows, &axis, &place, n[0], n[1], n[2], turn, number, n[3], n[4]) };
        out.0
    }
    fn strand_room(&self) -> u32 {
        // SAFETY: a constant of the process, read through the title's own
        // function.
        unsafe { std::mem::transmute::<usize, unsafe extern "system" fn() -> u32>(self.0.strand_room)() }
    }
    fn fade(&self, entity: u64) -> [f32; 4] {
        self.rows(entity, self.0.slot_fade).0[0]
    }
    fn fade_of(&self, entity: u64, kind: u32) -> Option<[f32; 4]> {
        // SAFETY: what the title's getter of the same entity reads.
        let m = unsafe { Process::new() };
        fade(&m, &self.0.fades(), kind, entity)
    }
    fn shape_switch(&self, entity: u64) -> bool {
        self.word(entity, self.0.slot_shape_switch) as u8 != 0
    }
    fn shape_other(&self, entity: u64) -> u64 {
        self.word(entity, self.0.slot_shape_other)
    }
    fn shape(&self, entity: u64) -> u64 {
        self.word(entity, self.0.slot_shape)
    }
    fn kind9_record(&self, id: u32) -> u64 {
        // SAFETY: two pure functions of the title, set from the verified
        // row; the walk asks them the same way for the same entity.
        unsafe {
            let record = std::mem::transmute::<usize, unsafe extern "system" fn(u32) -> usize>(self.0.kind9_pool)(id);
            if record == 0 {
                return 0;
            }
            let key = ((record + self.0.kind9_key_at) as *const u32).read_unaligned();
            let flags = ((record + self.0.kind9_flags_at) as *const u8).read();
            std::mem::transmute::<usize, unsafe extern "system" fn(u32, u8) -> u64>(self.0.kind9_second)(key, flags)
        }
    }
    fn model_test_a(&self, model: u64, flag: u8) -> bool {
        // SAFETY: a pure function of the title, set from the verified row.
        unsafe { std::mem::transmute::<usize, unsafe extern "system" fn(u64, u8) -> u8>(self.0.model_test_a)(model, flag) != 0 }
    }
    fn model_test_b(&self, model: u64, flag: u8) -> u8 {
        // SAFETY: as above.
        unsafe { std::mem::transmute::<usize, unsafe extern "system" fn(u64, u8) -> u8>(self.0.model_test_b)(model, flag) }
    }
    fn handle_flag(&self, handle: u32) -> u32 {
        // SAFETY: as above.
        unsafe { std::mem::transmute::<usize, unsafe extern "system" fn(u32) -> u32>(self.0.handle_flag)(handle) }
    }
    fn part_drawn(&self, part: u64) -> bool {
        self.word(part, self.0.slot_part_drawn) as u8 != 0
    }
    fn part_type(&self, part: u64) -> u32 {
        self.word(part, self.0.slot_part_type) as u32
    }
    fn part_model(&self, part: u64, far: bool) -> u64 {
        let at = if far { self.0.part_far } else { self.0.part_near };
        // SAFETY: a pure function of the title, set from the verified row,
        // for a part of a live composite; the composite function asks it
        // the same way.
        unsafe { std::mem::transmute::<usize, unsafe extern "system" fn(u64) -> u64>(at)(part) }
    }
    fn level_for(&self, mask: u32, levels: u64) -> u32 {
        // SAFETY: as above.
        unsafe { std::mem::transmute::<usize, unsafe extern "system" fn(u32, u64) -> u32>(self.0.level_for)(mask, levels) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_is_on_unless_told() {
        assert_eq!([None, Some("1"), Some("")].map(ours_asked), [true; 3]);
        assert_eq!([Some("0"), Some(" Off ")].map(ours_asked), [false; 2]);
    }

    #[test]
    fn each_call_is_named_once_and_the_shared_functions_agree() {
        let of = |form: Form| ROWS.iter().filter(|row| row.form == form).collect::<Vec<_>>();
        let single = [Form::Walk, Form::Geometry, Form::Instance, Form::Spot, Form::Strand, Form::Body(0), Form::Body(1), Form::Scene, Form::Part, Form::Near(0), Form::Near(1), Form::Tail, Form::Tagged];
        assert!(single.into_iter().chain((0..ARMS.len()).map(Form::Given)).all(|form| of(form).len() == 1));
        assert_eq!(ROWS.len(), single.len() + ARMS.len());
        for form in [Form::Spot, Form::Strand, Form::Body(0), Form::Body(1), Form::Scene] {
            assert_eq!(of(form)[0].calls, of(Form::Instance)[0].calls, "{form:?}");
        }
        assert_eq!(of(Form::Near(0))[0].calls, of(Form::Near(1))[0].calls);
        assert_eq!(ROWS[0].bytes(), [0xE8, 0x15, 0x25, 0xB7, 0x01]);
        assert!(ARMS.iter().enumerate().all(|(at, (arm, _))| *arm as usize == at), "the arms' functions are kept in their own order");
    }
}
