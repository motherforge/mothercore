//! Where the title's walk of a ray-tracing scene is, what it calls and what it
//! reads, for the build of [`super::BUILD_1_0_2_1`]: offsets in the image, and
//! slots of a class's table where a field says so.

use mothercore_rt_gather::fade::Fades;
use mothercore_rt_gather::mem::Memory;
use mothercore_rt_gather::world::World;

/// A call of the title's: which one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Form {
    /// The one call of the walk.
    Walk,
    /// Inside the walk, all below: "find or make the geometry".
    Geometry,
    /// "Add an instance".
    Instance,
    /// The instance of one place of a kind 9 entity.
    Spot,
    /// The instance of one strand of an entity with pieces of its own.
    Strand,
    /// The instance of one strand of a merged body: of the body's own
    /// geometry (0) or of the entity's (1).
    Body(usize),
    /// The scene's own instance, after the loop.
    Scene,
    /// The function that does a record of one arm; which of
    /// `mothercore_rt_gather::compare::ARMS`.
    Given(usize),
    /// The simple-model function for one strand of an entity with parts of
    /// its own.
    Part,
    /// The "near" function for a whole entity (0) or for one strand (1).
    Near(usize),
    /// The walk's last function.
    Tail,
    /// The row for a kind 12h or 13h entity of a tagging scene.
    Tagged,
}

/// A `call` of five bytes at `at` to the function at `calls`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Row {
    pub form: Form,
    pub at: usize,
    pub calls: usize,
}

impl Row {
    /// The instruction's bytes.
    pub(super) fn bytes(&self) -> [u8; 5] {
        let far = (self.calls as i64 - (self.at as i64 + 5)) as i32;
        let [a, b, c, d] = far.to_le_bytes();
        [0xE8, a, b, c, d]
    }
}

pub(super) const ROWS: [Row; 20] = [
    Row { form: Form::Walk, at: 0x16E_FAB6, calls: 0x326_1FD0 },
    Row { form: Form::Geometry, at: 0x326_AF31, calls: 0x29_1A00 },
    Row { form: Form::Instance, at: 0x326_B1BC, calls: 0x4E9_3BD0 },
    Row { form: Form::Spot, at: 0x326_447F, calls: 0x4E9_3BD0 },
    Row { form: Form::Body(0), at: 0x326_5669, calls: 0x4E9_3BD0 },
    Row { form: Form::Strand, at: 0x326_578C, calls: 0x4E9_3BD0 },
    Row { form: Form::Body(1), at: 0x326_5910, calls: 0x4E9_3BD0 },
    Row { form: Form::Scene, at: 0x326_5FBF, calls: 0x4E9_3BD0 },
    Row { form: Form::Given(0), at: 0x326_28E2, calls: 0x326_6D10 },
    Row { form: Form::Given(2), at: 0x326_293F, calls: 0x515_F6E0 },
    Row { form: Form::Given(1), at: 0x326_2985, calls: 0x6A_8870 },
    Row { form: Form::Given(3), at: 0x326_2997, calls: 0x326_8480 },
    Row { form: Form::Given(5), at: 0x326_2B2C, calls: 0x326_8D30 },
    Row { form: Form::Given(6), at: 0x326_2B54, calls: 0x326_94E0 },
    Row { form: Form::Given(4), at: 0x326_5D75, calls: 0x536_D5F0 },
    Row { form: Form::Part, at: 0x326_3480, calls: 0x536_D5F0 },
    Row { form: Form::Near(0), at: 0x326_306E, calls: 0x326_9CD0 },
    Row { form: Form::Near(1), at: 0x326_4DDF, calls: 0x326_9CD0 },
    Row { form: Form::Tail, at: 0x326_5FE5, calls: 0x326_BE60 },
    Row { form: Form::Tagged, at: 0x326_37B9, calls: 0x6A_8720 },
];

pub(super) const PLACES: Places = Places {
    tan: 0x5F4_0840,
    handle_flag: 0x4E3_E340,
    level_for: 0x52E_C9D0,
    model_test_a: 0x4EC_8070,
    model_test_b: 0x4EC_AFF0,
    kind9_pool: 0x4E9_29D0,
    kind9_second: 0x4E4_C850,
    kind9_key_at: 0x58,
    kind9_flags_at: 0x84,
    body_picture: 0x173_6B20,
    body_frame: 0x261_DF20,
    strand_room: 0x554_F7C0,
    slot_matrix: 0xA0,
    slot_bounds: 0xB0,
    slot_centre: 0xC0,
    slot_shape_switch: 0xE0,
    slot_shape: 0xF8,
    slot_shape_other: 0x100,
    slot_fade: 0x178,
    slot_fade_first: 0x180,
    fade_shared: 0x4E6_5350,
    fade_shared_first: 0x4E6_56E0,
    fade_own: 0x557_9B90,
    fade_own_first: 0x4ED_F480,
    fade_copies: 0xA15_E080,
    fade_step: 0x615_9CE0,
    fade_pick: 0x617_2270,
    thread_kind_at: 0x12D8,
    frame: 0x77A_E494,
    camera: 0x840_D8D0,
    camera_cell: 0x840_D8C0,
    fade: 0x6AD_B3C4,
    switches: 0x840_D8E1,
    scales: 0xAB4_A400,
    cell: 0x615_A290,
    one: 0x5FC_6ED8,
    cell_weights: 0x615_9C90,
    cell_back: 0x615_AD78,
    row1: 0x615_9BC0,
    row2: 0x615_AFB0,
    height_step: 0x615_9C28,
    piece_switch: 0x840_DC58,
    heights: 0x840_6468,
    heights_count: 0x840_647A,
    body_axis: 0x8FD_BDB0,
    strand_count: 0x840_647C,
    marked_count: 0x840_647E,
    marked_on: 0x840_D8E3,
    entity_records: 0x840_6440,
    scene_geometry: 0x840_DB40,
    build_word: 0x840_D918,
    body_geometry: 0x840_DBC0,
    marked_list: 0x840_63E8,
    marked_rows: 0x840_D890,
    mark_scale: 0x615_B98C,
    build_record: 0x4EE_0570,
    entity_record: 0x509_4FA0,
    tag_row: 0x531_0DD0,
    touch: 0x4E8_9F90,
    touch_second: 0x4E2_F880,
    height_place: 0x4E9_4180,
    kind_record: 0x6A_87C0,
    pool_room: 0x4EE_01B0,
    body_geometry_own_fn: 0x326_B1E0,
    body_geometry_fn: 0x552_D4C0,
    curve: 0x4DA_CF70,
    mark: 0x261_EE30,
    grow_marked_rows: 0x5D4_2850,
    part_near: 0x4E5_1EE0,
    part_far: 0x4E5_1ED0,
    slot_part_drawn: 0x60,
    slot_part_type: 0x68,
    head_owner: 0x856_26B0,
    head_words: 0x616_DE60,
    head_list: 0x840_6390,
    head_base: 0xA94_3AA0,
    build_records: 0x840_63D8,
    cleared_word: 0x840_DB58,
    kept_heap: 0x840_63E0,
    kept_heap_begin_at: 0x20,
    heights_halves: 0x840_6460,
    geometry_tables: 0x840_D850,
    geometry_current: 0x840_D8A8,
};

/// What the walk's row names beside its call: functions and globals (RVAs
/// in the row, absolute once installed) and the slots of an entity's class.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Places {
    pub tan: usize,
    pub handle_flag: usize,
    pub level_for: usize,
    pub model_test_a: usize,
    pub model_test_b: usize,
    pub kind9_pool: usize,
    pub kind9_second: usize,
    /// Offsets in the pool's record: what the second question is asked with.
    pub kind9_key_at: usize,
    pub kind9_flags_at: usize,
    pub body_picture: usize,
    pub body_frame: usize,
    pub strand_room: usize,
    pub slot_matrix: usize,
    pub slot_bounds: usize,
    pub slot_centre: usize,
    pub slot_shape_switch: usize,
    pub slot_shape: usize,
    pub slot_shape_other: usize,
    pub slot_fade: usize,
    pub slot_fade_first: usize,
    /// The two getters of the strands' fade, the one each asks first and
    /// what they read beside the entity.
    pub fade_shared: usize,
    pub fade_shared_first: usize,
    pub fade_own: usize,
    pub fade_own_first: usize,
    pub fade_copies: usize,
    pub fade_step: usize,
    pub fade_pick: usize,
    /// The thread's kind in the title's thread-local storage.
    pub thread_kind_at: usize,
    pub frame: usize,
    pub camera: usize,
    pub camera_cell: usize,
    pub fade: usize,
    pub switches: usize,
    pub scales: usize,
    pub cell: usize,
    pub one: usize,
    pub cell_weights: usize,
    pub cell_back: usize,
    pub row1: usize,
    pub row2: usize,
    pub height_step: usize,
    pub piece_switch: usize,
    pub heights: usize,
    pub heights_count: usize,
    pub body_axis: usize,
    pub strand_count: usize,
    pub marked_count: usize,
    pub marked_on: usize,
    pub entity_records: usize,
    pub scene_geometry: usize,
    pub build_word: usize,
    /// For the commit of merged bodies.
    pub body_geometry: usize,
    pub marked_list: usize,
    pub marked_rows: usize,
    pub mark_scale: usize,
    /// The title's functions the commit calls beside the walk's rows.
    pub build_record: usize,
    pub entity_record: usize,
    pub tag_row: usize,
    pub touch: usize,
    pub touch_second: usize,
    pub height_place: usize,
    pub kind_record: usize,
    pub pool_room: usize,
    pub body_geometry_own_fn: usize,
    pub body_geometry_fn: usize,
    pub curve: usize,
    pub mark: usize,
    pub grow_marked_rows: usize,
    /// What holds the model of a composite's part of type 0, when loaded:
    /// of the levels before 3, and of level 3; and the slots of a part's
    /// class that say whether it is drawn, and its type.
    pub part_near: usize,
    pub part_far: usize,
    pub slot_part_drawn: usize,
    pub slot_part_type: usize,
    /// For the commit: the title's globals its writes go through.
    pub head_owner: usize,
    pub head_words: usize,
    pub head_list: usize,
    pub head_base: usize,
    pub build_records: usize,
    pub cleared_word: usize,
    /// The pointer to the title's heap of kept build records, and where
    /// in it the heap keeps its begin.
    pub kept_heap: usize,
    pub kept_heap_begin_at: usize,
    pub heights_halves: usize,
    pub geometry_tables: usize,
    pub geometry_current: usize,
}

impl Places {
    /// The same with every RVA made absolute; the slots stay.
    pub(super) fn at(self, base: usize) -> Self {
        Self {
            tan: base + self.tan,
            handle_flag: base + self.handle_flag,
            level_for: base + self.level_for,
            model_test_a: base + self.model_test_a,
            model_test_b: base + self.model_test_b,
            kind9_pool: base + self.kind9_pool,
            kind9_second: base + self.kind9_second,
            body_picture: base + self.body_picture,
            body_frame: base + self.body_frame,
            strand_room: base + self.strand_room,
            fade_shared: base + self.fade_shared,
            fade_shared_first: base + self.fade_shared_first,
            fade_own: base + self.fade_own,
            fade_own_first: base + self.fade_own_first,
            fade_copies: base + self.fade_copies,
            fade_step: base + self.fade_step,
            fade_pick: base + self.fade_pick,
            frame: base + self.frame,
            camera: base + self.camera,
            camera_cell: base + self.camera_cell,
            fade: base + self.fade,
            switches: base + self.switches,
            scales: base + self.scales,
            cell: base + self.cell,
            one: base + self.one,
            cell_weights: base + self.cell_weights,
            cell_back: base + self.cell_back,
            row1: base + self.row1,
            row2: base + self.row2,
            height_step: base + self.height_step,
            piece_switch: base + self.piece_switch,
            heights: base + self.heights,
            heights_count: base + self.heights_count,
            body_axis: base + self.body_axis,
            strand_count: base + self.strand_count,
            marked_count: base + self.marked_count,
            marked_on: base + self.marked_on,
            entity_records: base + self.entity_records,
            scene_geometry: base + self.scene_geometry,
            build_word: base + self.build_word,
            body_geometry: base + self.body_geometry,
            marked_list: base + self.marked_list,
            marked_rows: base + self.marked_rows,
            mark_scale: base + self.mark_scale,
            build_record: base + self.build_record,
            entity_record: base + self.entity_record,
            tag_row: base + self.tag_row,
            touch: base + self.touch,
            touch_second: base + self.touch_second,
            height_place: base + self.height_place,
            kind_record: base + self.kind_record,
            pool_room: base + self.pool_room,
            body_geometry_own_fn: base + self.body_geometry_own_fn,
            body_geometry_fn: base + self.body_geometry_fn,
            curve: base + self.curve,
            mark: base + self.mark,
            grow_marked_rows: base + self.grow_marked_rows,
            part_near: base + self.part_near,
            part_far: base + self.part_far,
            head_owner: base + self.head_owner,
            head_words: base + self.head_words,
            head_list: base + self.head_list,
            head_base: base + self.head_base,
            build_records: base + self.build_records,
            cleared_word: base + self.cleared_word,
            kept_heap: base + self.kept_heap,
            heights_halves: base + self.heights_halves,
            geometry_tables: base + self.geometry_tables,
            geometry_current: base + self.geometry_current,
            ..self
        }
    }

    /// What the strands' fade goes through.
    pub(super) fn fades(&self) -> Fades {
        let at = |a: usize| a as u64;
        Fades {
            slot: at(self.slot_fade),
            slot_first: at(self.slot_fade_first),
            shared: at(self.fade_shared),
            shared_first: at(self.fade_shared_first),
            own: at(self.fade_own),
            own_first: at(self.fade_own_first),
            copies: at(self.fade_copies),
            one: at(self.one),
            step: at(self.fade_step),
            pick: at(self.fade_pick),
        }
    }

    /// The kind of the title's thread this is; `None` on a thread without
    /// the title's storage.
    pub(super) fn thread_kind(&self) -> Option<u32> {
        match crate::hooks::title_tls_block() {
            0 => None,
            // SAFETY: a live block of the title's storage, this thread's.
            block => Some(unsafe { ((block + self.thread_kind_at) as *const u32).read() }),
        }
    }

    /// What the walk reads outside the scene, read now.
    pub(super) fn world<M: Memory>(&self, m: &M) -> World {
        let at = |a: usize| a as u64;
        World {
            frame: m.u32(at(self.frame)),
            camera: m.v4(at(self.camera)),
            camera_cell: m.bytes(at(self.camera_cell)),
            fade: m.v4(at(self.fade)),
            switches: m.bytes(at(self.switches)),
            scales: at(self.scales),
            cell: m.f32(at(self.cell)),
            one: m.f32(at(self.one)),
            cell_weights: m.v4(at(self.cell_weights)),
            cell_back: m.f32(at(self.cell_back)),
            height_step: m.f32(at(self.height_step)),
            piece_switch: m.u8(at(self.piece_switch)),
            heights: at(self.heights),
            heights_count: at(self.heights_count),
            body_axis: m.v4(at(self.body_axis)),
            strand_count: at(self.strand_count),
            marked_count: at(self.marked_count),
            marked_on: at(self.marked_on),
            entity_records: at(self.entity_records),
            scene_geometry: at(self.scene_geometry),
            build_word: at(self.build_word),
            body_geometry: at(self.body_geometry),
            marked_list: at(self.marked_list),
            marked_rows: at(self.marked_rows),
            mark_scale: m.f32(at(self.mark_scale)),
            head_owner: at(self.head_owner),
            head_words: at(self.head_words),
            head_list: at(self.head_list),
            head_base: at(self.head_base),
            build_records: at(self.build_records),
            cleared_word: at(self.cleared_word),
            kept_records: match m.u64(at(self.kept_heap)) {
                0 => 0,
                heap => m.u64(heap + at(self.kept_heap_begin_at)),
            },
            heights_halves: at(self.heights_halves),
            geometry_tables: at(self.geometry_tables),
            geometry_current: at(self.geometry_current),
            row1: [m.f32(at(self.row1)), m.f32(at(self.row1) + 4)],
            row2: [m.i32(at(self.row2)), m.i32(at(self.row2) + 4)],
        }
    }
}
