//! Host-side placement validation (ADR-0021).

#[cfg(test)]
mod tests;

use crate::effect::Read;
use crate::frame::Frame;
use crate::host::check::dispatch::Use;
use crate::host::check::frame;
use crate::host::check::storage::{self, DRAW_ARGUMENTS};
use crate::instances::InstancesId;
use crate::mesh::{MeshId, VertexLayout};
use crate::pass::PassName;
use crate::placement::{Bind, Drawn, Join, JoinRefused, Place, PlacementRefused, Resource};
use crate::program::{Access, Binding, BindingKind, PerInstance, ProgramId};
use crate::shape::Shape;
use crate::storage::StorageId;
use crate::texture::{Texture3dId, TextureFormat, TextureId};
use crate::uniforms::UniformsId;

impl Drawn {
    /// The storage it reads its counts from: none for a placement drawn for a count or for records.
    pub(crate) const fn arguments(self) -> Option<StorageId> {
        match self {
            Self::Indirect { storage, .. } => Some(storage),
            Self::Count(_) | Self::Records(_) => None,
        }
    }
}

/// What a join is checked against of the program it draws with: what it reads, what it binds, the targets of its
/// frame it reads, and the shape it was made against.
pub struct Reads<'a> {
    pub layout: &'a VertexLayout,
    pub instances: &'a PerInstance,
    pub bindings: &'a [Binding],
    pub targets: &'a [Read],
    pub shape: Shape,
}

/// What a program that joins a pass that draws is made against: the shape the pass draws into, and how it reads the
/// targets it reads, in order (ADR-0025).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fits {
    pub shape: Shape,
    pub reads: Vec<Read>,
}

/// Whether a kept 2D texture holds colour samples (`texture_2d<f32>`) or depth samples (`texture_depth_2d`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeptTexture {
    Colour,
    Depth,
}

/// What a placement or dispatch check needs to know about a kept 3D texture: its format and whether compute shaders
/// may write it through `STORAGE_BINDING`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Texture3dInfo {
    pub format: TextureFormat,
    pub writable: bool,
}

/// What the renderer keeps, as a placement's check looks it up: each lookup misses when nothing of its sort is kept
/// under the id.
pub trait Finds {
    /// What a program that joins the pass `pass` of `frame` as it is now is made against: refused when there is no
    /// such frame, or it has no such pass that draws.
    fn pass(&self, frame: Frame, pass: PassName) -> Result<Fits, JoinRefused>;
    fn program(&self, id: ProgramId) -> Option<Reads<'_>>;
    /// The frame that ends on the texture `texture`, by its id: none for a texture made of pixels, or none kept.
    fn drawn_by(&self, texture: TextureId) -> Option<u64>;
    /// Each pair of a frame that ends on a texture and a frame it reads, by their ids: whose texture, or storage a
    /// dispatch of it writes, the placements and dispatches that join it bind, or its effects bind.
    fn reads(&self) -> Vec<(u64, u64)>;
    /// Each use of the storage `storage` by what is kept: each placement's join, effect, and dispatch that binds it.
    fn uses(&self, storage: StorageId) -> Vec<Use>;
    /// Each use of the 3D texture `texture` by what is kept: each placement's join, effect, and dispatch that binds it.
    fn texture_3d_uses(&self, texture: Texture3dId) -> Vec<Use>;
    fn mesh(&self, id: MeshId) -> Option<&VertexLayout>;
    fn instances(&self, id: InstancesId) -> Option<&VertexLayout>;
    fn uniforms(&self, id: UniformsId) -> Option<u32>;
    fn storage(&self, id: StorageId) -> Option<u64>;
    fn texture(&self, id: TextureId) -> Option<KeptTexture>;
    fn texture_3d(&self, id: Texture3dId) -> Option<Texture3dInfo>;
}

/// Checks a placement before it is made: that its mesh and instances are kept, that it joins some pass, and that each
/// join is one [`check_join`] lets through.
pub fn check(place: &Place, kept: &impl Finds) -> Result<(), PlacementRefused> {
    let mesh = kept.mesh(place.mesh).ok_or(PlacementRefused::Mesh)?;
    let instancing = match place.instances {
        Drawn::Count(_) => Instancing::Count,
        Drawn::Records(instances) => Instancing::Records(kept.instances(instances).ok_or(PlacementRefused::Instances)?),
        Drawn::Indirect { storage, at } => {
            let bytes = kept.storage(storage).ok_or(PlacementRefused::Storage)?;
            if !storage::fits(bytes, at, DRAW_ARGUMENTS) {
                return Err(PlacementRefused::Arguments { at, bytes });
            }
            Instancing::Count
        }
    };
    if place.joins.is_empty() {
        return Err(PlacementRefused::Unjoined);
    }
    for (join, at) in place.joins.iter().zip(0..) {
        let twice =
            place.joins[..at as usize].iter().any(|before| before.frame == join.frame && before.pass == join.pass);
        let checked = if twice {
            Err(JoinRefused::Twice)
        } else {
            check_join(join, mesh, instancing, kept)
        };
        checked.map_err(|why| PlacementRefused::Join { join: at, why })?;
    }
    check_round(place, kept)
}

/// Checks that no join of `place` has frames read each other round: one that joins a frame ending on a texture and
/// binds the texture of a frame that reads it, or binds storage such a frame writes or reads its counts from it, with
/// what is read already and what its earlier joins read.
fn check_round(place: &Place, kept: &impl Finds) -> Result<(), PlacementRefused> {
    let mut reads = kept.reads();
    for (join, at) in place.joins.iter().zip(0..) {
        let round = Err(PlacementRefused::Join { join: at, why: JoinRefused::Round });
        let bound = join.bindings.iter().map(|bind| bind.to);
        // Counts read from storage are a read of it in each pass the placement joins, as storage it binds is.
        let counted = place.instances.arguments().map(Resource::Storage);
        for to in bound.chain(counted) {
            let read: Vec<(u64, u64)> = match (join.frame.offscreen_id(), to) {
                (Some(reader), Resource::Texture(texture)) => {
                    kept.drawn_by(texture).map(|read| (reader, read)).into_iter().collect()
                }
                (_, Resource::Storage(storage)) => {
                    let mine = Use { frame: join.frame, pass: join.pass, access: Access::Read };
                    kept.uses(storage).into_iter().filter_map(|theirs| mine.reads_from(theirs)).collect()
                }
                (_, Resource::Texture3d(texture)) => {
                    let mine = Use { frame: join.frame, pass: join.pass, access: Access::Read };
                    kept.texture_3d_uses(texture).into_iter().filter_map(|theirs| mine.reads_from(theirs)).collect()
                }
                (None, Resource::Texture(_))
                | (_, Resource::Uniforms(_) | Resource::Sampler(_) | Resource::ComparisonSampler(_)) => Vec::new(),
            };
            for (reader, read) in read {
                if frame::reaches(&reads, read, reader) {
                    return round;
                }
                reads.push((reader, read));
            }
        }
    }

    Ok(())
}

/// How a placement's instances are read: a count, given or held by storage, or records laid out so.
#[derive(Clone, Copy)]
enum Instancing<'a> {
    Count,
    Records(&'a VertexLayout),
}

/// Checks one join of a placement of a mesh laid out as `mesh`, its instances read as `instancing` says: that the frame
/// has the pass, that the program is kept and made against the pass's shape and to read what the pass reads, that the
/// mesh and the records are laid out as the program reads them, and that it binds each place the program binds, once,
/// with a resource of the kind there.
fn check_join(
    join: &Join,
    mesh: &VertexLayout,
    instancing: Instancing<'_>,
    kept: &impl Finds,
) -> Result<(), JoinRefused> {
    let pass = kept.pass(join.frame, join.pass)?;
    let program = kept.program(join.program).ok_or(JoinRefused::Program)?;
    if program.shape != pass.shape {
        return Err(JoinRefused::Shape);
    }
    if program.targets != pass.reads {
        return Err(JoinRefused::Reads);
    }
    if mesh != program.layout {
        return Err(JoinRefused::Layout);
    }
    let drawn = match (instancing, program.instances) {
        (Instancing::Count, PerInstance::None) => true,
        (Instancing::Records(layout), PerInstance::Records(read)) => layout == read,
        (Instancing::Count, PerInstance::Records(_)) | (Instancing::Records(_), PerInstance::None) => false,
    };
    if !drawn {
        return Err(JoinRefused::Drawn);
    }

    check_bindings(&join.bindings, program.bindings, kept)
}

/// Checks that `bindings` bind each place `listed` lists, once, and nothing else, each with a resource kept of the kind
/// listed there, and uniforms or storage of at least its bytes.
pub fn check_bindings(bindings: &[Bind], listed: &[Binding], kept: &impl Finds) -> Result<(), JoinRefused> {
    for (at, bind) in bindings.iter().enumerate() {
        let (group, binding) = (bind.group, bind.binding);
        let repeated = bindings[..at].iter().any(|before| before.group == group && before.binding == binding);
        if repeated {
            return Err(JoinRefused::Repeated { group, binding });
        }
        let found = listed.iter().find(|listed| listed.group == group && listed.binding == binding);
        let Some(found) = found else {
            return Err(JoinRefused::Unlisted { group, binding });
        };
        let fits = match (bind.to, found.kind) {
            (Resource::Uniforms(uniforms), BindingKind::Uniform { bytes }) => {
                let size = kept.uniforms(uniforms).ok_or(JoinRefused::Missing { group, binding })?;
                size >= bytes
            }
            (Resource::Storage(storage), BindingKind::Storage { bytes, .. }) => {
                let size = kept.storage(storage).ok_or(JoinRefused::Missing { group, binding })?;
                size >= u64::from(bytes)
            }
            (Resource::Texture(texture), BindingKind::Texture) => {
                let kind = kept.texture(texture).ok_or(JoinRefused::Missing { group, binding })?;
                kind == KeptTexture::Colour
            }
            (Resource::Texture(texture), BindingKind::DepthTexture) => {
                let kind = kept.texture(texture).ok_or(JoinRefused::Missing { group, binding })?;
                kind == KeptTexture::Depth
            }
            (Resource::Texture3d(texture), BindingKind::Texture3d) => {
                let _ = kept.texture_3d(texture).ok_or(JoinRefused::Missing { group, binding })?;
                true
            }
            (Resource::Texture3d(texture), BindingKind::StorageTexture3d { format }) => {
                let info = kept.texture_3d(texture).ok_or(JoinRefused::Missing { group, binding })?;
                info.writable && info.format.storage_3d() == Some(format)
            }
            (Resource::Sampler(_), BindingKind::Sampler)
            | (Resource::ComparisonSampler(_), BindingKind::ComparisonSampler) => true,
            _ => false,
        };
        if !fits {
            return Err(JoinRefused::Mismatch { group, binding });
        }
    }
    let unbound = listed
        .iter()
        .find(|listed| !bindings.iter().any(|bind| bind.group == listed.group && bind.binding == listed.binding));
    if let Some(listed) = unbound {
        return Err(JoinRefused::Unbound { group: listed.group, binding: listed.binding });
    }

    Ok(())
}
