use std::cell::{Cell, RefCell};

use windows::Win32::Foundation::{E_ABORT, E_INVALIDARG};

use super::{D16_S8, Fallback, GraphicsState, d16_bias, d16_bias_on, with_rect_fallback};

/// What a creation does: made, refused by the host, or passed over
/// because its blob is on disk (`super::super::blobs::unless_on_disk`).
#[derive(Clone, Copy)]
enum Outcome {
    Made,
    Refused,
    PassedOver,
}

/// Runs [`with_rect_fallback`] with creations that end as `outcomes`, in
/// order; returns how it ended, the stages asked for, and the retries.
fn run(gs: bool, outcomes: &[Outcome]) -> (Fallback<u32>, Vec<bool>, u32) {
    // Like `super::super::blobs::passed_over`: about the last creation.
    let passed = Cell::new(false);
    let asked = RefCell::new(Vec::new());
    let retries = Cell::new(0);
    let made = with_rect_fallback(
        gs,
        |with_gs| {
            let mut asked = asked.borrow_mut();
            let outcome = outcomes[asked.len()];
            asked.push(with_gs);
            passed.set(matches!(outcome, Outcome::PassedOver));
            match outcome {
                Outcome::Made => Ok(7),
                Outcome::Refused => Err(E_INVALIDARG.into()),
                Outcome::PassedOver => Err(E_ABORT.into()),
            }
        },
        || passed.get(),
        || retries.set(retries.get() + 1),
    );
    (made, asked.into_inner(), retries.get())
}

#[test]
fn a_16_bit_depth_bias_counts_24_bit_steps() {
    assert_eq!(d16_bias(0), 0);
    assert_eq!(d16_bias(2), 512);
    assert_eq!(d16_bias(-4), -1024);
    assert_eq!(d16_bias(i32::MAX), i32::MAX);
    assert_eq!(d16_bias(i32::MIN), i32::MIN);
}

#[test]
fn d16_bias_uses_the_title_format_in_either_stream_order() {
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_RASTERIZER_DESC, D3D12_DEPTH_STENCIL_DESC,
    };
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_D24_UNORM_S8_UINT;

    #[repr(C)]
    struct Raster {
        kind: u32,
        desc: D3D12_RASTERIZER_DESC,
    }
    #[repr(C)]
    struct Depth {
        kind: u32,
        desc: D3D12_DEPTH_STENCIL_DESC,
    }
    let raster = Raster {
        kind: 10,
        desc: D3D12_RASTERIZER_DESC {
            DepthBias: -4,
            DepthBiasClamp: 0.5,
            SlopeScaledDepthBias: 1.5,
            ..Default::default()
        },
    };
    let depth = Depth {
        kind: 11,
        desc: D3D12_DEPTH_STENCIL_DESC::default(),
    };
    assert_eq!(std::mem::offset_of!(Raster, desc), 4);
    assert_eq!(std::mem::offset_of!(Depth, desc), 4);
    let d16 = [16, D16_S8];
    let d24 = [16, 45]; // The title's native D24_UNORM_S8_UINT.
    let subobjects = [
        (10, std::ptr::from_ref(&raster).cast()),
        (16, d16.as_ptr().cast()),
    ];
    for order in [subobjects, [subobjects[1], subobjects[0]]] {
        let mut g = GraphicsState::default();
        for (kind, data) in order {
            assert!(unsafe { g.read(kind, data) });
        }
        assert_eq!(g.depth_format, DXGI_FORMAT_D24_UNORM_S8_UINT);
        assert_eq!(
            g.rasterizer.DepthBias,
            if d16_bias_on() { -1024 } else { -4 }
        );
        assert_eq!(g.rasterizer.DepthBiasClamp, 0.5);
        assert_eq!(g.rasterizer.SlopeScaledDepthBias, 1.5);
        let d16_key = g.described().to_owned();
        assert!(unsafe { g.read(16, d24.as_ptr().cast()) });
        assert_eq!(g.depth_format, DXGI_FORMAT_D24_UNORM_S8_UINT);
        assert_eq!(g.rasterizer.DepthBias, -4);
        let d24_key = g.described().to_owned();
        if d16_bias_on() {
            assert_ne!(d16_key, d24_key, "cache key must follow the hosted depth bias");
        }
        // Reading the rasterizer after the depth format keeps the same scaling.
        assert!(unsafe { g.read(10, std::ptr::from_ref(&raster).cast()) });
        assert!(unsafe { g.read(16, d16.as_ptr().cast()) });
        assert_eq!(
            g.rasterizer.DepthBias,
            if d16_bias_on() { -1024 } else { -4 }
        );
    }
}

#[test]
fn the_fallback_without_the_geometry_stage_passed_over_is_not_refused() {
    // The geometry stage refused, the pipeline without it on disk: a warm
    // start, nothing for the host to refuse.
    let (made, asked, retries) = run(true, &[Outcome::Refused, Outcome::PassedOver]);
    assert!(matches!(made, Fallback::PassedOver), "{made:?}");
    assert_eq!(asked, [true, false]);
    assert_eq!(retries, 1);
}

#[test]
fn a_pipeline_passed_over_with_the_geometry_stage_is_not_tried_without_it() {
    let (made, asked, retries) = run(true, &[Outcome::PassedOver]);
    assert!(matches!(made, Fallback::PassedOver), "{made:?}");
    assert_eq!(asked, [true]);
    assert_eq!(retries, 0);
}

#[test]
fn a_geometry_stage_the_host_refuses_falls_back_without_it() {
    let (made, asked, retries) = run(true, &[Outcome::Refused, Outcome::Made]);
    assert!(matches!(made, Fallback::Made(7, false)), "{made:?}");
    assert_eq!(asked, [true, false]);
    assert_eq!(retries, 1);
}

#[test]
fn refused_with_and_without_the_geometry_stage_is_refused() {
    let (made, asked, _) = run(true, &[Outcome::Refused, Outcome::Refused]);
    assert!(
        matches!(made, Fallback::Refused(ref e) if e.code() == E_INVALIDARG),
        "{made:?}"
    );
    assert_eq!(asked, [true, false]);
}

#[test]
fn a_pipeline_made_with_the_geometry_stage_keeps_it() {
    let (made, asked, retries) = run(true, &[Outcome::Made]);
    assert!(matches!(made, Fallback::Made(7, true)), "{made:?}");
    assert_eq!(asked, [true]);
    assert_eq!(retries, 0);
}

#[test]
fn without_a_geometry_stage_a_refusal_is_not_retried() {
    let (made, asked, retries) = run(false, &[Outcome::Refused]);
    assert!(matches!(made, Fallback::Refused(_)), "{made:?}");
    assert_eq!(asked, [false]);
    assert_eq!(retries, 0);
    let (made, ..) = run(false, &[Outcome::PassedOver]);
    assert!(matches!(made, Fallback::PassedOver), "{made:?}");
}
