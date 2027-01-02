use super::contents::{Contents, KeptLayer, KeptLevel, KeptRun};
use super::file::{Packed, headed};
use super::lattice::Lattice;
use super::*;
use crate::{Delta, RestVertex, pack_direction};
use aethereal_data::{Kind, KindId, Migrate, Plain, text, to_envelope_bytes, wrap_in_envelope};
use aethereal_ichor_sdf::{Bone, Expression, Parent, RigidPose, Skeleton};
use aethereal_math::Quat;

/// The side of the patches the tests keep, in vertices: enough that the vertices of one, and the indices of its finest
/// level, are cut into two blocks each.
const SIDE: u16 = 58;

/// The last vertex of a patch.
const LAST: usize = SIDE as usize * SIDE as usize - 1;

/// A file of [`sculpt`] kept as a fixture with its `Envelope`-wrapped [`Contents`] header.
const KEPT: &[u8] = include_bytes!("kept.sculpt");

/// A curved patch at a head's height, whose every column differs from vertex to vertex. Its coarser level has the first
/// half of its rows.
fn patch(name: Str, layer: Layer, material: u16) -> Piece {
    let vertices = (0..SIDE).flat_map(|row| (0..SIDE).map(move |column| vertex(row, column))).collect();
    let quads = |rows: u16| {
        let corner = |row: u16, column: u16| u32::from(row * SIDE + column);
        let quads = (0..rows - 1).flat_map(|row| (0..SIDE - 1).map(move |column| (row, column)));
        let triangles = quads.flat_map(move |(row, column)| {
            let [near, right] = [corner(row, column), corner(row, column + 1)];
            let [far, across] = [corner(row + 1, column), corner(row + 1, column + 1)];
            [near, right, far, right, across, far]
        });
        triangles.collect()
    };
    let level =
        |rows: u16, error_meters: f32| Level { error_meters, vertices: u32::from(rows * SIDE), indices: quads(rows) };
    // The second expression moves an earlier row than the first, and less far.
    let expressions = [(2, 0.011), (1, 0.004)];
    let run = |(expression, (row, _)): (u16, (u16, f32))| Run {
        expression: ExpressionId(expression),
        first_vertex: u32::from(row * SIDE),
        vertices: u32::from(SIDE),
    };
    let moves = expressions.into_iter().flat_map(|(row, down)| {
        (0..SIDE).map(move |column| {
            let from = vertex(row, column);
            Moved { position: from.position - Vec3::new(0.0, down, 0.0), normal: from.normal }
        })
    });

    Piece {
        name,
        layer,
        material: MaterialId(material),
        fineness: 16,
        vertices,
        levels: vec![level(SIDE, 0.0), level(SIDE / 2, 0.0004)],
        runs: (0..).zip(expressions).map(run).collect(),
        moves: moves.collect(),
    }
}

fn vertex(row: u16, column: u16) -> SculptVertex {
    let turn = f32::from(column) * 0.11 - 1.2;
    let outward = Vec3::new(libm::sinf(turn), 0.013 * f32::from(row), libm::cosf(turn)).normalize();
    let around = Vec3::new(libm::cosf(turn), 0.0, -libm::sinf(turn));
    let light = 500 * column + row;
    let byte = |number: u16| number.to_le_bytes()[0];
    SculptVertex {
        position: Vec3::new(0.0, 1.61, 0.0) + outward * 0.094,
        normal: pack_direction(outward),
        mass_normal: pack_direction(outward + Vec3::new(0.0, 0.2, 0.0)),
        flow: if column == 0 {
            NO_FLOW
        } else {
            pack_direction(around)
        },
        bones: [1, 0, 1, 1],
        weights: [u16::MAX - light, light, 0, 0],
        paint: [byte(200 + row), byte(140 + column), byte(250 + column), byte(row.wrapping_mul(column))],
        line: [byte(row), byte(90 + column), 128, 131],
        wash: [byte(128 + column), byte(255 - row), 0, byte(row * 7)],
    }
}

/// `place` as a refusal says it.
fn number(place: usize) -> u32 {
    u32::try_from(place).unwrap_or(u32::MAX)
}

/// A sculpt with a piece of every layer and two expressions.
fn sculpt() -> Sculpt {
    let face = patch(text!("face"), Layer::Solid, 0);
    let hair = patch(text!("hair"), Layer::Veil, 1);
    let collar = patch(text!("collar"), Layer::Sheet, 2);
    Sculpt {
        bones: vec![text!("neck"), text!("head")],
        expressions: vec![text!("blink"), text!("smile")],
        pieces: vec![face, hair, collar],
    }
}

fn form(bones: &[Str], materials: u16) -> Form {
    let rest = RigidPose { rotation: Quat::IDENTITY, translation: Vec3::ZERO };
    let bone = |name: &Str| Bone { name: name.clone(), parent: Parent::Root, rest };
    Form {
        skeleton: Skeleton { bones: bones.iter().map(bone).collect() },
        materials,
        nodes: Vec::new(),
        solids: Vec::new(),
        ribbons: Vec::new(),
        expressions: [text!("smile"), text!("blink")].map(|name| Expression { name, changes: Vec::new() }).into(),
        glows: Vec::new(),
    }
}

#[test]
fn a_file_gives_back_all_but_half_a_step_of_a_place_and_is_written_the_same_again() -> Result<(), SculptRefused> {
    // Catches a column read in another order than it was written, a fold that loses a number's highest bit, a layer or
    // an expression taken for another, and a rounding that creeps each time a sculpt is read and kept again.
    let given = sculpt();
    let file = given.to_file()?;
    let read = Sculpt::from_file(&file)?;

    let half_step = 0.5 / 65536.0;
    let is_near = |one: Vec3, other: Vec3| (one - other).to_array().into_iter().all(|apart| apart.abs() <= half_step);
    for (given, read) in given.pieces.iter().zip(&read.pieces) {
        for (given, read) in given.vertices.iter().zip(&read.vertices) {
            assert!(is_near(given.position, read.position), "{given:?} came back {read:?}");
            assert_eq!(SculptVertex { position: read.position, ..*given }, *read);
        }
        for (given, read) in given.moves.iter().zip(&read.moves) {
            assert!(is_near(given.position, read.position), "{given:?} came back {read:?}");
            assert_eq!(given.normal, read.normal);
        }
        assert_eq!(given.levels, read.levels);
        assert_eq!(given.runs, read.runs);
        assert_eq!((&given.name, given.layer, given.material), (&read.name, read.layer, read.material));
    }
    assert_eq!(read.to_file()?, file);
    assert_eq!(Sculpt::from_file(&file)?, read);

    Ok(())
}

#[test]
fn a_column_holds_every_step_between_two_numbers() {
    // Catches a step that wraps past the ends of its column, as from 0 to the highest and back.
    let ends = [0, 0xffff, 0, 0x8000, 0x7fff, 1, 0xfffe, 0x8000, 0x8000, 0];
    let mut bytes = Vec::new();
    columns::write::<2>(ends.into_iter(), &mut bytes);
    columns::write::<4>(ends.into_iter().map(|end| end << 16 | end), &mut bytes);

    let mut rest = bytes.as_slice();
    assert_eq!(columns::read::<2>(&mut rest, ends.len()), Some(ends.to_vec()));
    assert_eq!(columns::read::<4>(&mut rest, ends.len()), Some(ends.map(|end| end << 16 | end).to_vec()));
    assert_eq!(columns::read::<1>(&mut rest, 1), None);
}

#[test]
fn two_pieces_of_one_fineness_keep_a_shared_edge_shared() -> Result<(), SculptRefused> {
    // Catches a lattice laid from each piece's own corner: a throat would part from its chest by up to a step.
    let mut given = sculpt();
    given.pieces[1].vertices.drain(..usize::from(5 * SIDE));
    given.pieces[1].levels =
        vec![Level { error_meters: 0.0, vertices: u32::from((SIDE - 5) * SIDE), indices: vec![0, 1, 2] }];
    given.pieces[1].runs.clear();
    given.pieces[1].moves.clear();
    let read = Sculpt::from_file(&given.to_file()?)?;

    let shared = read.pieces[0].vertices[usize::from(5 * SIDE)..].iter().zip(&read.pieces[1].vertices);
    for (one, other) in shared {
        assert_eq!(one.position, other.position);
    }

    Ok(())
}

/// Why `sculpt` with its second piece changed is not kept, and why a file of it that was written all the same is not
/// read.
fn refused(change: fn(&mut Piece)) -> [Option<SculptRefused>; 2] {
    let mut sculpt = sculpt();
    change(&mut sculpt.pieces[1]);
    let unchecked = Packed::of(&sculpt).and_then(|packed| packed.sealed());
    [sculpt.to_file().err(), unchecked.and_then(|file| Sculpt::from_file(&file)).err()]
}

/// Has the level at `level` claim a vertex past the piece's last, and use it. Indices are held to what a level claims,
/// so they are safe only while it claims none that is not there.
fn claim_one_more(piece: &mut Piece, level: usize) {
    let end = number(piece.vertices.len());
    piece.levels[level].vertices = end + 1;
    piece.levels[level].indices[4] = end;
}

#[test]
fn a_sculpt_that_names_what_is_not_there_is_neither_kept_nor_read() {
    // Catches a check that misses one of the numbers a GPU would follow out of its buffer, and one made as a sculpt is
    // kept and forgotten as it is read, when the file may be anyone's.
    let astray = [Some(SculptRefused::Weights { piece: 1, vertex: number(LAST) }); 2];
    assert_eq!(refused(|piece| piece.vertices[LAST].bones[3] = 2), astray);
    assert_eq!(refused(|piece| piece.vertices[LAST].weights = [0, 0, 0, u16::MAX]), astray);
    assert_eq!(refused(|piece| piece.vertices[LAST].weights = [0, 40000, 40000, 0]), astray);

    let level = |level: u32| [Some(SculptRefused::Level { piece: 1, level }); 2];
    assert_eq!(refused(|piece| piece.levels[0].vertices -= 1), level(0));
    assert_eq!(refused(|piece| claim_one_more(piece, 0)), level(0));
    assert_eq!(refused(|piece| claim_one_more(piece, 1)), level(1));
    assert_eq!(refused(|piece| piece.levels[1].indices[4] = piece.levels[1].vertices), level(1));
    assert_eq!(refused(|piece| piece.levels[1].indices.truncate(4)), level(1));
    assert_eq!(refused(|piece| piece.levels[1].error_meters = 0.0), level(1));
    assert_eq!(refused(|piece| piece.levels[1].error_meters = f32::NAN), level(1));
    assert_eq!(refused(|piece| piece.levels[1].error_meters = f32::INFINITY), level(1));
    assert_eq!(refused(|piece| piece.levels[0].error_meters = -1.0), level(0));

    let runs = [Some(SculptRefused::Runs { piece: 1 }); 2];
    assert_eq!(refused(|piece| piece.runs[0].first_vertex = u32::MAX), runs);
    assert_eq!(refused(|piece| piece.runs[1].expression = ExpressionId(2)), runs);
    assert_eq!(refused(|piece| piece.runs.swap(0, 1)), runs);
    assert_eq!(refused(|piece| piece.moves.truncate(3)), runs);
    let moved_twice = |piece: &mut Piece| {
        piece.runs.push(Run { first_vertex: piece.runs[1].first_vertex + 1, ..piece.runs[1] });
        piece.moves.extend_from_within(usize::from(SIDE)..);
    };
    assert_eq!(refused(moved_twice), runs);

    let reach = [Some(SculptRefused::Reach { piece: 1 }); 2];
    assert_eq!(refused(|piece| piece.vertices[0].position.x += 1.1), reach);
    assert_eq!(refused(|piece| piece.vertices[0].position.x = f32::NAN), reach);
    assert_eq!(refused(|piece| piece.fineness = 21), reach);
    let far_away = |piece: &mut Piece| {
        piece.vertices.iter_mut().for_each(|vertex| vertex.position.x += 300.0);
        piece.moves.iter_mut().for_each(|moved| moved.position.x += 300.0);
    };
    assert_eq!(refused(far_away), reach);
}

#[test]
fn a_sculpt_whose_weights_are_no_whole_is_not_kept() {
    // Catches a heaviest weight that is quietly given what is missing. A file holds only the others, so none says this.
    let mut sculpt = sculpt();
    sculpt.pieces[1].vertices[7].weights[0] -= 1;
    assert_eq!(sculpt.to_file(), Err(SculptRefused::Weights { piece: 1, vertex: 7 }));
}

#[test]
fn a_file_that_says_other_than_it_holds_is_refused() -> Result<(), SculptRefused> {
    // Catches a count or a corner that is believed, and bytes in or after a file that nothing reads, with which one
    // sculpt would have many hashes in the store.
    let refused = |change: fn(&mut Contents, &mut Vec<u8>)| {
        let mut packed = Packed::of(&sculpt())?;
        change(&mut packed.contents, &mut packed.blocks);
        Ok(packed.sealed().and_then(|file| Sculpt::from_file(&file)).err())
    };

    let reach = Some(SculptRefused::Reach { piece: 1 });
    assert_eq!(refused(|contents, _| contents.pieces[1].lattice.corner[2] = 1 << 24)?, reach);
    assert_eq!(refused(|contents, _| contents.pieces[1].lattice.fineness = 21)?, reach);
    let unreadable = Some(SculptRefused::Unreadable);
    assert_eq!(refused(|contents, _| contents.pieces[1].levels[1].indices -= 3)?, unreadable);
    assert_eq!(refused(|contents, _| contents.pieces[1].levels[1].indices += 3)?, unreadable);
    assert_eq!(refused(|contents, _| contents.blocks.truncate(3))?, unreadable);
    let a_block_no_piece_has = |contents: &mut Contents, blocks: &mut Vec<u8>| {
        contents.blocks.push(64);
        blocks.extend([0; 64]);
    };
    assert_eq!(refused(a_block_no_piece_has)?, unreadable);
    assert_eq!(refused(|_, blocks| blocks.extend([0; 64]))?, unreadable);
    let stray_in_the_last_block = |contents: &mut Contents, blocks: &mut Vec<u8>| {
        contents.blocks.iter_mut().rev().take(1).for_each(|deflated| *deflated += 1);
        blocks.push(0);
    };
    assert_eq!(refused(stray_in_the_last_block)?, unreadable);
    let more_than_any_may = refused(|contents, _| contents.pieces[1].levels[1].indices = u32::MAX)?;
    assert!(matches!(more_than_any_may, Some(SculptRefused::TooLarge { .. })), "{more_than_any_may:?}");

    Ok(())
}

#[test]
fn contents_as_long_as_any_may_be_are_read_and_longer_ones_are_not_kept() -> Result<(), SculptRefused> {
    // Catches a limit that a sculpt is kept past and its file is then refused by. Empty names take 4 bytes each past
    // the fixed envelope and empty `Contents` overhead.
    let empty = Contents { bones: Vec::new(), expressions: Vec::new(), pieces: Vec::new(), blocks: Vec::new() };
    let base = to_envelope_bytes(&empty).expect("empty contents envelope").len();
    let named = |names: usize| Sculpt { bones: vec![text!(""); names], expressions: Vec::new(), pieces: Vec::new() };
    let most = ((1 << 20) - base) / 4;

    let fullest = named(most);
    assert_eq!(Sculpt::from_file(&fullest.to_file()?)?, fullest);
    assert_eq!(named(most + 1).to_file(), Err(SculptRefused::TooLarge { bytes: (base + (most + 1) * 4) as u64 }));

    Ok(())
}

#[test]
fn a_count_that_no_bytes_stand_behind_is_refused() -> Result<(), SculptRefused> {
    // Catches room made for as many pieces as a file claims, half a terabyte here, before one of them is read.
    let mut framed = Vec::with_capacity(32);
    framed.extend_from_slice(&Contents::KEY.plain_bytes());
    framed.extend_from_slice(&KindId::of::<Contents>().plain_bytes());
    let mut payload = [0_u8; 16];
    payload[8..12].fill(0xff);
    framed.extend_from_slice(&payload);
    let envelope = wrap_in_envelope::<Contents>(&framed).expect("wrap bogus payload");
    assert_eq!(Sculpt::from_file(&headed(&envelope, &[])?), Err(SculptRefused::Unreadable));

    Ok(())
}

#[test]
fn an_older_contents_envelope_migrates_into_the_same_sculpt() -> Result<(), SculptRefused> {
    // Catches a `.sculpt` header written under a prior `Contents` / `KeptPiece` layout failing to migrate through its
    // embedded envelope schema, or diverging between one-shot `from_file` and slabbed `SculptRead`.
    #[derive(Debug, Plain, Migrate)]
    struct OlderKeptPiece {
        retired_tag: Str,
        material: u16,
        name: Str,
        layer: KeptLayer,
        lattice: Lattice,
        levels: Vec<KeptLevel>,
        vertices: u32,
        runs: Vec<KeptRun>,
        moves: u32,
    }

    #[derive(Debug, Plain, Migrate)]
    #[kind(name = "ichor.mesh.sculpt_contents")]
    struct OlderContents {
        retired_revision: u32,
        blocks: Vec<u32>,
        pieces: Vec<OlderKeptPiece>,
        expressions: Vec<Str>,
        bones: Vec<Str>,
    }

    let expected = Sculpt::from_file(&sculpt().to_file()?)?;
    let packed = Packed::of(&sculpt())?;
    let older = OlderContents {
        retired_revision: 7,
        blocks: packed.contents.blocks,
        pieces: packed
            .contents
            .pieces
            .into_iter()
            .map(|piece| OlderKeptPiece {
                retired_tag: text!("legacy"),
                material: piece.material,
                name: piece.name,
                layer: piece.layer,
                lattice: piece.lattice,
                levels: piece.levels,
                vertices: piece.vertices,
                runs: piece.runs,
                moves: piece.moves,
            })
            .collect(),
        expressions: packed.contents.expressions,
        bones: packed.contents.bones,
    };
    let envelope = to_envelope_bytes(&older).expect("encode older contents envelope");
    let file = headed(&envelope, &packed.blocks)?;

    assert_eq!(Sculpt::from_file(&file)?, expected);
    let mut read = SculptRead::new(&file)?;
    while read.advance(&file, 1)? == Progress::More {}
    assert_eq!(read.finish()?, expected);

    Ok(())
}

#[test]
fn an_incompatible_contents_envelope_is_refused_as_layout() -> Result<(), SculptRefused> {
    // Catches an unmigratable prior `Contents` layout being misreported as corrupt bytes instead of `Layout`.
    #[derive(Debug, Plain)]
    #[kind(name = "ichor.mesh.sculpt_contents")]
    struct IncompatibleContents {
        bones: Vec<u32>,
        pieces: Vec<u32>,
        blocks: Vec<u32>,
    }

    let envelope = to_envelope_bytes(&IncompatibleContents { bones: vec![1], pieces: Vec::new(), blocks: Vec::new() })
        .expect("encode incompatible contents");
    let file = headed(&envelope, &[])?;
    assert_eq!(Sculpt::from_file(&file), Err(SculptRefused::Layout));

    Ok(())
}

#[test]
fn a_damaged_file_is_refused_and_never_read_in_part() -> Result<(), SculptRefused> {
    // Catches a length that is trusted before it is checked, a file of another layout read as this one, and a block
    // whose sum is not looked at.
    let file = sculpt().to_file()?;
    for kept in (0..file.len()).step_by(97) {
        assert_eq!(Sculpt::from_file(&file[..kept]), Err(SculptRefused::Unreadable), "cut to {kept} bytes");
    }
    let changed = |place: usize, byte: u8| {
        let mut changed = file.clone();
        changed[place] ^= byte;
        Sculpt::from_file(&changed)
    };

    assert_eq!(changed(0, 1), Err(SculptRefused::Layout));
    assert_eq!(changed(8, 2), Err(SculptRefused::Layout));
    assert_eq!(changed(12, 1), Err(SculptRefused::Unreadable));
    assert_eq!(changed(16, 1), Err(SculptRefused::Unreadable));
    assert!(matches!(changed(19, 0x80), Err(SculptRefused::TooLarge { .. })));
    assert_eq!(changed(file.len() - 1, 1), Err(SculptRefused::Unreadable));

    Ok(())
}

#[test]
fn a_file_is_read_in_slabs_to_the_same_sculpt() -> Result<(), SculptRefused> {
    // Catches a slab that reads on past what it was given, which in a browser is a dropped frame, a block read twice or
    // passed over between two slabs, and a sculpt handed out with a part of it missing.
    let file = sculpt().to_file()?;
    let blocks = Packed::of(&sculpt())?.contents.blocks.len();
    let mut read = SculptRead::new(&file)?;
    for _ in 1..blocks {
        assert_eq!(read.advance(&file, 1)?, Progress::More);
    }
    assert_eq!(read.advance(&file, 1)?, Progress::Done);
    assert_eq!(read.finish()?, Sculpt::from_file(&file)?);

    let mut part = SculptRead::new(&file)?;
    assert_eq!(part.advance(&file, 1)?, Progress::More);
    assert_eq!(part.advance(&file[..file.len() / 2], u32::MAX), Err(SculptRefused::Unreadable));
    assert_eq!(part.finish(), Err(SculptRefused::Unfinished));

    Ok(())
}

#[test]
fn a_sculpt_finds_its_bones_by_name_wherever_the_form_keeps_them() {
    // Catches a head moved by the bone that has its number in another body.
    let sculpt = sculpt();
    let body = form(&[text!("hips"), text!("head"), text!("neck")], 3);
    let fitted = Fitted { bones: vec![BoneId(2), BoneId(1)], expressions: vec![ExpressionId(1), ExpressionId(0)] };

    assert_eq!(sculpt.fitted(&body), Ok(fitted));
    let headless = form(&[text!("hips"), text!("neck")], 3);
    assert_eq!(sculpt.fitted(&headless), Err(SculptRefused::Bone { bone: 1 }));
    let plain = form(&[text!("head"), text!("neck")], 1);
    assert_eq!(sculpt.fitted(&plain), Err(SculptRefused::Material { piece: 1 }));
}

#[test]
fn a_file_kept_by_an_earlier_release_still_reads() -> Result<(), SculptRefused> {
    // Tripwire: kept files are never written again, so whatever changes the head, the contents, a column, or the cut of
    // the blocks fails here. It counts `COLUMNS` up in `file.rs`, brings a reader of the old layout with it, and keeps
    // this file as it is beside one of the new.
    assert_eq!(Sculpt::from_file(KEPT)?, Sculpt::from_file(&sculpt().to_file()?)?);

    Ok(())
}

#[test]
fn a_sculpt_is_laid_out_as_the_shader_reads_it_however_it_is_cut_into_slabs() -> Result<(), SculptRefused> {
    // Catches a block taken twice or passed over at the end of a slab, moves left as places, an index level that begins
    // where another does, and bones or expressions left with the sculpt's own numbers.
    let file = sculpt().to_file()?;
    let read = Sculpt::from_file(&file)?;
    let form = form(&[text!("root"), text!("head"), text!("neck")], 3);
    let baked = |bytes: u32| {
        let mut bake = SculptBake::new(&file, &form)?;
        while bake.advance(&file, bytes)? == Progress::More {}
        bake.finish()
    };
    let parts = baked(1)?;

    assert_eq!(parts, baked(u32::MAX)?);
    assert_eq!(parts.len(), 3);
    for (piece, part) in read.pieces.iter().zip(&parts) {
        let mut vertices = Vec::new();
        for vertex in &piece.vertices {
            let SculptVertex { position, normal, mass_normal, flow, weights, paint, line, wash, .. } = *vertex;
            let bones = vertex.bones.map(|bone| [2, 1][usize::from(bone)]);
            let material = piece.material.0;
            let (crest, cover) = (0, u8::MAX);
            RestVertex {
                position,
                normal,
                mass_normal,
                flow,
                bones,
                weights,
                material,
                crest,
                cover,
                paint,
                line,
                wash,
            }
            .write(&mut vertices);
        }
        assert!(vertices == part.vertices, "the vertices differ");
        let indices: Vec<u32> = part.indices.as_chunks().0.iter().map(|index| u32::from_le_bytes(*index)).collect();
        assert_eq!(piece.levels.len(), part.levels.len());
        for (level, baked) in piece.levels.iter().zip(&part.levels) {
            assert_eq!(level.error_meters.to_bits(), baked.error_meters.to_bits());
            assert_eq!(level.indices, indices[baked.first_index as usize..][..baked.indices as usize]);
        }
        // The coarser level is the beginning of the finer one's indices too, so what is found there does not tell.
        assert_eq!(part.levels[1].first_index, part.levels[0].indices, "each level begins where the last one ends");

        assert_eq!(part.spans.iter().map(|span| span.expression.0).collect::<Vec<_>>(), [1, 0]);
        for (span, down) in part.spans.iter().zip([0.011, 0.004]) {
            let deltas = &part.deltas.as_chunks::<{ Delta::BYTES }>().0[span.first_delta as usize..];
            for delta in &deltas[..span.vertices as usize] {
                let height = f32::from_le_bytes([delta[4], delta[5], delta[6], delta[7]]);
                assert!((height + down).abs() < 2e-5, "moved by {height}, not {}", -down);
            }
        }
        assert!(piece.vertices.iter().all(|vertex| part.bounds.contains_point(vertex.position)));
        assert!(piece.moves.iter().all(|moved| part.bounds.contains_point(moved.position)));
        assert_eq!(part.bone, BoneId(1), "the head pulls most, and is the form's second bone");
        assert_eq!(part.label, crate::PartLabel::SculptPiece(piece.name.clone()));
    }
    Ok(())
}

#[test]
fn moves_that_are_cut_into_two_blocks_are_laid_out_once() -> Result<(), SculptRefused> {
    // Catches a slab that begins again at the first move, once an expression moves more vertices than a block holds.
    let plain = patch(text!("face"), Layer::Solid, 0);
    let moved = |vertex: &SculptVertex| Moved { position: vertex.position + Vec3::Y * 0.01, normal: vertex.normal };
    let runs = vec![Run { expression: ExpressionId(0), first_vertex: 0, vertices: number(plain.vertices.len()) }];
    let face = Piece { runs, moves: plain.vertices.iter().map(moved).collect(), ..plain };
    let count = face.moves.len();
    let file = Sculpt { pieces: vec![face], ..sculpt() }.to_file()?;

    let mut bake = SculptBake::new(&file, &form(&[text!("head"), text!("neck")], 1))?;
    while bake.advance(&file, 1)? == Progress::More {}
    let parts = bake.finish()?;
    let deltas = parts[0].deltas.as_chunks::<{ Delta::BYTES }>().0;
    assert_eq!(deltas.len(), count);
    let height = |delta: &[u8; Delta::BYTES]| f32::from_le_bytes([delta[4], delta[5], delta[6], delta[7]]);
    let strayed = deltas.iter().find(|delta| (height(delta) - 0.01).abs() > 2e-5);
    assert_eq!(strayed.map(height), None, "a vertex is moved as another is");

    Ok(())
}
