//! A guest that bakes a form and a ground on wasm32 and answers with the digest of every byte it made, which a native
//! bake of the same two is held to (ICDR-0001).

use aethereal_actor::{Bytes, Fault, Portability, Turn, Upgrade, Upgrades, actor};
use aethereal_data::{Bound, Budget, Digest, Plain, from_bytes};
use aethereal_ichor_mesh::{
    BakeRefused, BakeWorker, BakerDaemon, Detail, FormBake, GroundBake, MeshPart, Progress, Sculpt, SculptRefused,
};
use aethereal_ichor_sdf::{Form, Terrain};

/// The most bytes the test's documents take as they are read.
const DOCUMENT_BYTES: usize = 1 << 22;

/// Asks for the digest of a form's meshes and a ground's, each as plain data.
#[derive(Debug, Bound)]
#[kind(name = "aether.test.ichor.digest_bakes")]
pub struct DigestBakes {
    pub form: Bytes,
    pub terrain: Bytes,
    pub detail: Detail,
}

/// What [`DigestBakes`] is answered with.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "aether.test.ichor.bakes_digested")]
pub enum BakesDigested {
    Digested(Digest),
    Refused(BakeRefused),
}

/// Asks for the digest of a sculpt read from its file and kept again.
#[derive(Debug, Bound)]
#[kind(name = "aether.test.ichor.digest_sculpt")]
pub struct DigestSculpt {
    pub file: Bytes,
}

/// What [`DigestSculpt`] is answered with.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "aether.test.ichor.sculpt_digested")]
pub enum SculptDigested {
    Digested(Digest),
    Refused(SculptRefused),
}

/// What a [`Digester`] begins from: nothing.
#[derive(Debug, Plain)]
#[kind(name = "aether.test.ichor.digester_config")]
pub struct DigesterConfig;

/// Bakes what it is asked to within one turn.
#[derive(Debug, Plain, Portability)]
#[kind(name = "aether.test.ichor.digester")]
pub struct Digester;

impl Upgrades for Digester {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}

#[actor]
impl Digester {
    fn begin(_: DigesterConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[request]
    fn digest(&mut self, asked: DigestBakes, turn: &mut Turn<'_, Self>) -> Result<BakesDigested, Fault> {
        let form: Form = from_bytes(turn.read(&asked.form), &mut Budget::new(DOCUMENT_BYTES))?;
        let terrain: Terrain = from_bytes(turn.read(&asked.terrain), &mut Budget::new(DOCUMENT_BYTES))?;

        Ok(digest(form, terrain, asked.detail).map_or_else(BakesDigested::Refused, BakesDigested::Digested))
    }

    #[request]
    fn digest_sculpt(&mut self, asked: DigestSculpt, turn: &mut Turn<'_, Self>) -> Result<SculptDigested, Fault> {
        let digested = read_again(turn.read(&asked.file));
        Ok(digested.map_or_else(SculptDigested::Refused, SculptDigested::Digested))
    }
}

/// The digest of every position of the sculpt that `file` keeps, and of the file it is kept in again.
///
/// # Errors
///
/// Why the file is refused.
pub fn read_again(file: &[u8]) -> Result<Digest, SculptRefused> {
    let sculpt = Sculpt::from_file(file)?;
    let vertices = sculpt.pieces.iter().flat_map(|piece| &piece.vertices);
    let positions = vertices.flat_map(|vertex| vertex.position.to_array()).flat_map(f32::to_le_bytes);
    let bytes: Vec<u8> = positions.chain(sculpt.to_file()?).collect();
    Ok(Digest::of(&bytes))
}

/// The digest of every byte that `form` cut as `detail` says and then `terrain` are baked to.
///
/// # Errors
///
/// Why either is refused.
pub fn digest(form: Form, terrain: Terrain, detail: Detail) -> Result<Digest, BakeRefused> {
    let mut bake = FormBake::new(form, detail)?;
    while bake.advance(1 << 16)? == Progress::More {}
    let mut ground = GroundBake::new(terrain)?;
    while ground.advance(1 << 16) == Progress::More {}

    let bytes: Vec<u8> = bake.finish().iter().chain(&ground.finish()).flat_map(bytes_of).collect();
    Ok(Digest::of(&bytes))
}

fn bytes_of(part: &MeshPart) -> Vec<u8> {
    let spans = part.spans.iter().flat_map(|span| {
        let numbers = [u32::from(span.expression.0), span.first_vertex, span.vertices, span.first_delta];
        numbers.into_iter().flat_map(u32::to_le_bytes)
    });
    let bounds = [part.bounds().min, part.bounds().max];
    let corners = bounds.into_iter().flat_map(|corner| corner.to_array()).flat_map(f32::to_le_bytes);
    [part.vertex_bytes(), part.index_bytes(), part.delta_bytes()]
        .into_iter()
        .flatten()
        .chain(spans)
        .chain(corners)
        .collect()
}

aethereal_actor::guest!(Digester, BakerDaemon, BakeWorker);
