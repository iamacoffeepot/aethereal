//! One document bakes to the same bytes, and one sculpt's file reads to the same, natively and in a guest on wasm32
//! (ICDR-0001, ICDR-0002).
#![cfg(all(feature = "bundled", not(target_arch = "wasm32")))]

mod figure;

use aethereal_actor::Answered;
use aethereal_chassis_headless::guest::Runtime;
use aethereal_data::{text, to_bytes};
use aethereal_guest_ichor_bake::{
    BakesDigested, DigestBakes, DigestSculpt, Digester, DigesterConfig, SculptDigested, digest, read_again,
};
use aethereal_ichor_mesh::{
    BakeRefused, Detail, FormBake, Level, NO_FLOW, Piece, Progress, RestVertex, Sculpt, SculptVertex,
};
use aethereal_ichor_sdf::MaterialId;
use aethereal_substrate::Engine;
use aethereal_substrate::harness::{Bench, Harness, Unheard};
use std::num::NonZeroUsize;
use std::sync::Arc;

/// The guest the build script built.
const GUEST: &[u8] = include_bytes!(env!("AETHEREAL_GUEST_ICHOR_BAKE"));

/// An engine that runs the guest.
fn hosted() -> Result<Harness<Bench>, Unheard> {
    let mut engine =
        Engine::new(NonZeroUsize::MIN, 1024, 1 << 20, 1 << 23, 0).with_guests(Arc::new(Runtime::default())).ready();
    let Ok(code) = engine.put_code(GUEST.to_vec()) else {
        panic!("the guest is fit to run");
    };
    engine.add_root_from::<Digester>(&code, &(), &DigesterConfig)?;
    let mut harness = Harness::bare(engine)?;
    harness.settle();
    Ok(harness)
}

#[test]
fn a_bake_has_the_same_bytes_on_every_host() -> Result<(), Unheard> {
    // Tripwire: a bake is found again by its key, so a change to these bytes counts `REVISION` up in the baker's worker.
    // Catches a fused multiply, a platform's own sine, or an order that is not the cells'.
    let detail = Detail { cell_meters: 0.02, halvings: 2 };
    let native = digest(figure::form(), figure::terrain(), detail);

    let mut harness = hosted()?;
    let form = harness.put(to_bytes(&figure::form())?)?;
    let terrain = harness.put(to_bytes(&figure::terrain())?)?;
    let digester = harness.root::<Digester>();
    let asked = harness.ask(digester, &DigestBakes { form, terrain, detail })?;
    let answered = harness.answer(asked)?;

    let Ok(native) = native else {
        panic!("the figure bakes: {native:?}");
    };
    assert!(matches!(answered, Answered::Yes(BakesDigested::Digested(wasm)) if wasm == native));
    assert_eq!(native.to_string(), "a3115170f2d5ba877e4fb3e3d9b8d943ce4fc0a5701544653e73116cae4bead4");

    Ok(())
}

/// The figure's closed surfaces as a sculpt of one piece.
fn sculpt() -> Result<Sculpt, BakeRefused> {
    let form = figure::form();
    let bones = form.skeleton.bones.iter().map(|bone| bone.name.clone()).collect();
    let mut bake = FormBake::new(form, Detail { cell_meters: 0.02, halvings: 2 })?;
    while bake.advance(1 << 16)? == Progress::More {}

    let piece = bake.finish().into_iter().next().map(|part| Piece {
        name: text!("body"),
        layer: part.layer,
        material: MaterialId(0),
        fineness: 14,
        vertices: part.vertices.iter().map(sculpted).collect(),
        levels: vec![Level {
            error_meters: 0.0,
            vertices: u32::try_from(part.vertices.len()).unwrap_or(u32::MAX),
            indices: part.indices,
        }],
        runs: Vec::new(),
        moves: Vec::new(),
    });
    Ok(Sculpt { bones, expressions: Vec::new(), pieces: piece.into_iter().collect() })
}

fn sculpted(vertex: &RestVertex) -> SculptVertex {
    SculptVertex {
        position: vertex.position,
        normal: vertex.normal,
        mass_normal: vertex.mass_normal,
        flow: if vertex.wash[3] == 0 {
            vertex.flow
        } else {
            NO_FLOW
        },
        bones: vertex.bones.map(|bone| bone.to_le_bytes()[0]),
        weights: vertex.weights,
        paint: vertex.paint,
        line: vertex.line,
        wash: vertex.wash,
    }
}

#[test]
fn a_sculpts_file_reads_to_the_same_on_every_host() -> Result<(), Unheard> {
    // Catches a place that a host rounds in its own way as it is read, and a file only the host that wrote it can read.
    let Ok(sculpt) = sculpt() else {
        panic!("the figure bakes");
    };
    let Ok(file) = sculpt.to_file() else {
        panic!("the figure is fit to be kept");
    };
    assert!(sculpt.pieces.iter().any(|piece| piece.vertices.len() > 1000), "there is a figure to compare");
    let Ok(native) = read_again(&file) else {
        panic!("what was kept reads");
    };

    let mut harness = hosted()?;
    let file = harness.put(file)?;
    let digester = harness.root::<Digester>();
    let asked = harness.ask(digester, &DigestSculpt { file })?;
    let answered = harness.answer(asked)?;
    assert!(matches!(answered, Answered::Yes(SculptDigested::Digested(wasm)) if wasm == native), "{answered:?}");

    Ok(())
}
