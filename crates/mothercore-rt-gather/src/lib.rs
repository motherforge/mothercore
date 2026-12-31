//! The walk that turns a scene's entities into ray-tracing instances,
//! written again from the title's own rules.
//!
//! Two steps. The *look* only reads: for one entity it works out everything
//! that does not depend on the entities before it. The *commit* takes the
//! looks in the list's order and does what changes state. Nothing here
//! names an address of the title: the seam passes the places in.
//!
//! It reproduces the title's results bit by bit, fused operations with them, so
//! it is compiled for processors with FMA only (`tools/build-release.ps1`'s
//! x86-64-v3); a baseline build has an empty crate here, and the title keeps its
//! own walk.
#![cfg(all(target_arch = "x86_64", target_feature = "avx2", target_feature = "fma", target_feature = "f16c", target_feature = "sse4.1"))]
// The shape of the code it was brought over from, kept so the two can be compared.
#![allow(clippy::all)]

pub mod after;
pub mod again;
pub mod ahead;
pub mod commit;
pub mod compare;
pub mod composites;
pub mod entry;
pub mod fade;
pub mod handover;
pub mod head;
pub mod heights;
pub mod kind9;
pub mod lanes;
pub mod mem;
pub mod merged;
pub mod simple;
pub mod parts;
pub mod pieces;
pub mod place;
pub mod prep;
pub mod sse;
pub mod strands;
pub mod tail;
pub mod title;
pub mod vec;
pub mod walk;
pub mod world;
