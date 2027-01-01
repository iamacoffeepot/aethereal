//! Typed paths: the actor named by its type, the segments above it filled in from each type's parent (ADR-0022).

mod relative;
mod roots;
#[cfg(test)]
mod tests;
mod walk;

pub use relative::{Child, Parent, child, parent};
pub use roots::{HasRoot, Here, MadeAfter, NeedsIn, Ordered, Placed, There};
pub use walk::{Fits, Follow, HoldsRoot, Skip, Walked};

use crate::{ChildOf, Conforms, Listed, Permanent, Relying, Top};
use aethereal_data::{ActorKey, ActorPath, Keyed, KindKey, KindName, PathSegment, Then};
use alloc::boxed::Box;
use alloc::vec::Vec;
use core::marker::PhantomData;

/// A type whose place names one path: each type above it, up to a root, has one type as its parent. Its keys are its
/// keyed segments' keys, from the root.
///
/// It holds for every type that declares where it stands, unless a type on the way stands
/// [`Anywhere`](crate::Anywhere) or is [`Recursive`](crate::Recursive): neither names one place.
///
/// A send at a path builds only for a kind the path's type handles, from an actor that depends on its root:
///
/// ```
/// # use aethereal_actor::{Fault, Top, Turn, actor, path};
/// # use aethereal_data::Plain;
/// #
/// # #[derive(Plain)]
/// # #[kind(name = "aether.example.poke")]
/// # struct Poke;
/// #
/// # #[derive(Plain)]
/// # #[kind(name = "aether.example.knock")]
/// # struct Knock;
/// #
/// # #[derive(Plain)]
/// # #[kind(name = "aether.example.shut")]
/// # struct Shut;
/// #
/// # macro_rules! actor {
/// #     ($name:ident, $named:literal, $parent:ty, $depends:ty) => {
/// #         #[derive(Plain)]
/// #         #[kind(name = $named)]
/// #         struct $name;
/// #
/// #         #[actor(parent = $parent, depends($depends))]
/// #         impl $name {
/// #             fn begin(config: $name) -> Result<Self, Fault> {
/// #                 Ok(config)
/// #             }
/// #
/// #             #[tell]
/// #             fn poke(&mut self, _: Poke) -> Result<(), Fault> {
/// #                 Ok(())
/// #             }
/// #
/// #             #[tell]
/// #             fn knock(&mut self, _: Knock) -> Result<(), Fault> {
/// #                 Ok(())
/// #             }
/// #         }
/// #     };
/// # }
/// actor!(Host, "aether.example.host", Top, ());
/// actor!(Caller, "aether.example.caller", Top, (Host,));
///
/// fn poke(turn: &mut Turn<'_, Caller>) -> Result<(), Fault> {
///     turn.to(path::<Host>(())).send(&Poke)?;
///
///     Ok(())
/// }
/// ```
///
/// One of a kind it does not handle does not build:
///
/// ```compile_fail
/// # use aethereal_actor::{Fault, Top, Turn, actor, path};
/// # use aethereal_data::Plain;
/// #
/// # #[derive(Plain)]
/// # #[kind(name = "aether.example.poke")]
/// # struct Poke;
/// #
/// # #[derive(Plain)]
/// # #[kind(name = "aether.example.knock")]
/// # struct Knock;
/// #
/// # #[derive(Plain)]
/// # #[kind(name = "aether.example.shut")]
/// # struct Shut;
/// #
/// # macro_rules! actor {
/// #     ($name:ident, $named:literal, $parent:ty, $depends:ty) => {
/// #         #[derive(Plain)]
/// #         #[kind(name = $named)]
/// #         struct $name;
/// #
/// #         #[actor(parent = $parent, depends($depends))]
/// #         impl $name {
/// #             fn begin(config: $name) -> Result<Self, Fault> {
/// #                 Ok(config)
/// #             }
/// #
/// #             #[tell]
/// #             fn poke(&mut self, _: Poke) -> Result<(), Fault> {
/// #                 Ok(())
/// #             }
/// #
/// #             #[tell]
/// #             fn knock(&mut self, _: Knock) -> Result<(), Fault> {
/// #                 Ok(())
/// #             }
/// #         }
/// #     };
/// # }
/// actor!(Host, "aether.example.host", Top, ());
/// actor!(Caller, "aether.example.caller", Top, (Host,));
///
/// fn shut(turn: &mut Turn<'_, Caller>) -> Result<(), Fault> {
///     turn.to(path::<Host>(())).send(&Shut)?;
///
///     Ok(())
/// }
/// ```
///
/// Nor does a path to a type that stands in no one place:
///
/// ```compile_fail
/// # use aethereal_actor::{Anywhere, Fault, actor, path};
/// # use aethereal_data::Plain;
/// #
/// # #[derive(Plain)]
/// # #[kind(name = "aether.example.poke")]
/// # struct Poke;
/// #
/// # #[derive(Plain)]
/// # #[kind(name = "aether.example.knock")]
/// # struct Knock;
/// #
/// # #[derive(Plain)]
/// # #[kind(name = "aether.example.shut")]
/// # struct Shut;
/// #
/// # macro_rules! actor {
/// #     ($name:ident, $named:literal, $parent:ty, $depends:ty) => {
/// #         #[derive(Plain)]
/// #         #[kind(name = $named)]
/// #         struct $name;
/// #
/// #         #[actor(parent = $parent, depends($depends))]
/// #         impl $name {
/// #             fn begin(config: $name) -> Result<Self, Fault> {
/// #                 Ok(config)
/// #             }
/// #
/// #             #[tell]
/// #             fn poke(&mut self, _: Poke) -> Result<(), Fault> {
/// #                 Ok(())
/// #             }
/// #
/// #             #[tell]
/// #             fn knock(&mut self, _: Knock) -> Result<(), Fault> {
/// #                 Ok(())
/// #             }
/// #         }
/// #     };
/// # }
/// actor!(Timer, "aether.example.timer", Anywhere, ());
///
/// let timer = path::<Timer>(());
/// ```
#[diagnostic::on_unimplemented(
    message = "`{Self}` stands in no one place, so it has no typed path",
    label = "no one path to `{Self}`",
    note = "a path follows each type's one `Parent` up to a root; a type that is `Anywhere` or `Recursive`, or beneath \
            one, is reached from a reference held"
)]
pub trait PathTo {
    /// The keys of the path's keyed segments, from the root: `()` for none, a key alone for one, a tuple for several.
    type Keys;
    /// How many segments the path has.
    const DEPTH: usize;
    /// The path's segments as a declaration holds them, from its last: what a send at it targets.
    const BENEATH: Beneath;
    /// The compile-time static segment of this place, when not at the top.
    const BENEATH_SEGMENT: Option<&'static TypeSegment>;

    /// Puts the path's segments, from the root, after those in `segments`.
    fn segments(keys: Self::Keys, segments: &mut Vec<PathSegment>);
}

impl PathTo for Top {
    type Keys = ();
    const DEPTH: usize = 0;
    const BENEATH: Beneath = Beneath::Top;
    const BENEATH_SEGMENT: Option<&'static TypeSegment> = None;

    fn segments((): (), _: &mut Vec<PathSegment>) {}
}

/// A place a typed path may traverse through as an ancestor of a deeper type: [`Top`], or any permanent
/// (`Life = Permanent`) actor type that itself has a typed path (ADR-0022, ADR-0076).
///
/// A `replaceable` actor type implements [`PathTo`] itself so callers can address it via `path::<T>(key)` and
/// `#[actor(depends(T))]`, but does not implement `PathParent`; children of a replaceable actor are reached in O(1)
/// via `turn.child(actor_ref, &key)`.
///
/// A replaceable actor cannot stand at `Top`:
///
/// ```compile_fail
/// use aethereal_actor::{Fault, Top, actor};
/// use aethereal_data::Plain;
///
/// #[derive(Plain)]
/// #[kind(name = "aether.doc.replaceable_root")]
/// struct RootDaemon;
///
/// #[actor(parent = Top, replaceable)]
/// impl RootDaemon {
///     fn begin(config: Self) -> Result<Self, Fault> {
///         Ok(config)
///     }
/// }
/// ```
///
/// Nor can a replaceable actor omit `parent` (which defaults to `Top`):
///
/// ```compile_fail
/// use aethereal_actor::{Fault, actor};
/// use aethereal_data::Plain;
///
/// #[derive(Plain)]
/// #[kind(name = "aether.doc.replaceable_default_root")]
/// struct DefaultRootDaemon;
///
/// #[actor(replaceable)]
/// impl DefaultRootDaemon {
///     fn begin(config: Self) -> Result<Self, Fault> {
///         Ok(config)
///     }
/// }
/// ```
///
/// A typed path addresses a replaceable actor directly, but cannot traverse through it to its children:
///
/// ```
/// use aethereal_actor::{Fault, Top, actor, path};
/// use aethereal_data::Plain;
///
/// #[derive(Plain)]
/// #[kind(name = "aether.doc.replaceable.sup")]
/// struct Supervisor;
///
/// #[actor(parent = Top)]
/// impl Supervisor {
///     fn begin(config: Self) -> Result<Self, Fault> {
///         Ok(config)
///     }
/// }
///
/// #[derive(Plain)]
/// #[kind(name = "aether.doc.replaceable.baker")]
/// struct Baker;
///
/// #[actor(parent = Supervisor, replaceable)]
/// impl Baker {
///     fn begin(config: Self) -> Result<Self, Fault> {
///         Ok(config)
///     }
/// }
///
/// let _ = path::<Baker>(());
/// ```
///
/// ```compile_fail
/// use aethereal_actor::{Fault, Top, actor, path};
/// use aethereal_data::Plain;
///
/// #[derive(Plain)]
/// #[kind(name = "aether.doc.replaceable.sup2")]
/// struct Supervisor;
///
/// #[actor(parent = Top)]
/// impl Supervisor {
///     fn begin(config: Self) -> Result<Self, Fault> {
///         Ok(config)
///     }
/// }
///
/// #[derive(Plain)]
/// #[kind(name = "aether.doc.replaceable.baker2")]
/// struct Baker;
///
/// #[actor(parent = Supervisor, replaceable)]
/// impl Baker {
///     fn begin(config: Self) -> Result<Self, Fault> {
///         Ok(config)
///     }
/// }
///
/// #[derive(Plain)]
/// #[kind(name = "aether.doc.replaceable.cache2")]
/// struct Cache;
///
/// #[actor(parent = Baker)]
/// impl Cache {
///     fn begin(config: Self) -> Result<Self, Fault> {
///         Ok(config)
///     }
/// }
///
/// let _ = path::<Cache>(());
/// ```
#[diagnostic::on_unimplemented(
    message = "`{Self}` cannot be traversed by a typed path",
    label = "a typed path cannot traverse through `{Self}`",
    note = "a typed path follows permanent `Parent` segments up to a root; reach children of a replaceable actor \
            via `turn.child(actor_ref, &key)`"
)]
pub trait PathParent: PathTo {}

impl PathParent for Top {}

impl<T: ChildOf<Life = Permanent>> PathParent for T where T: PathTo {}

impl<T: ChildOf> PathTo for T
where
    T::Parent: PathParent,
    <T::Parent as PathTo>::Keys: Then<T::Key>,
{
    type Keys = <<T::Parent as PathTo>::Keys as Then<T::Key>>::Keys;
    const DEPTH: usize = <T::Parent as PathTo>::DEPTH + 1;
    const BENEATH: Beneath = Beneath::Type(&Segment::<T>::OF);
    const BENEATH_SEGMENT: Option<&'static TypeSegment> = Some(&Segment::<T>::OF);

    fn segments(keys: Self::Keys, segments: &mut Vec<PathSegment>) {
        let (above, key) = <<T::Parent as PathTo>::Keys as Then<T::Key>>::split(keys);
        <T::Parent as PathTo>::segments(above, segments);
        segments.push(PathSegment::new(T::NAME, &key));
    }
}

/// The root of the typed path to a type: the type at its top, found up its `ChildOf` chain (ADR-0022, ADR-0059).
pub trait Rooted: PathTo {
    /// The type at the top of its path: itself, for a root.
    type Root;
}

impl<T: ChildOf> Rooted for T
where
    T::Parent: PathParent + RootAbove<T>,
    <T::Parent as PathTo>::Keys: Then<T::Key>,
{
    type Root = <T::Parent as RootAbove<T>>::Root;
}

/// The root of a type `T` that stands beneath this: `T` itself beneath the top, and this type's root beneath a type.
pub trait RootAbove<T> {
    /// The root.
    type Root;
}

impl<T> RootAbove<T> for Top {
    type Root = T;
}

impl<T, P: Rooted> RootAbove<T> for P {
    type Root = P::Root;
}

/// What a path's last segment stands beneath, as a declaration holds it: the top, or the segment of a type.
#[derive(Debug, Clone)]
pub enum Beneath {
    Top,
    Type(&'static TypeSegment),
    Owned(Box<TypeSegment>),
}

impl Beneath {
    /// Copies a compile-time static `Beneath` in a `const` context.
    ///
    /// # Panics
    ///
    /// Panics if called on a runtime-owned guest segment.
    #[must_use]
    pub const fn copy_static(&self) -> Self {
        match self {
            Self::Top => Self::Top,
            Self::Type(above) => Self::Type(above),
            Self::Owned(_) => panic!("copy_static only runs on compile-time static segments"),
        }
    }

    /// The segment directly above, when not at the top.
    #[must_use]
    pub fn as_segment(&self) -> Option<&TypeSegment> {
        match self {
            Self::Top => None,
            Self::Type(above) => Some(above),
            Self::Owned(above) => Some(above),
        }
    }
}

impl PartialEq for Beneath {
    fn eq(&self, other: &Self) -> bool {
        match (self.as_segment(), other.as_segment()) {
            (None, None) => true,
            (Some(left), Some(right)) => left == right,
            (None, Some(_)) | (Some(_), None) => false,
        }
    }
}

impl Eq for Beneath {}

/// Protocol reliances frozen onto a [`TypeSegment`]: static for native actors, owned boxed slice for guest sections.
#[derive(Debug, Clone)]
pub enum RelyingSlice {
    Static(&'static [Relying]),
    Owned(Box<[Relying]>),
}

impl RelyingSlice {
    /// The reliances as a slice.
    #[must_use]
    pub fn as_slice(&self) -> &[Relying] {
        match self {
            Self::Static(slice) => slice,
            Self::Owned(slice) => slice,
        }
    }

    /// The static reliances of a compile-time segment: for `const` section serialization.
    ///
    /// # Panics
    ///
    /// Panics if called on a runtime-owned guest segment rather than a compile-time static segment.
    #[must_use]
    pub const fn built(&self) -> &'static [Relying] {
        match self {
            Self::Static(slice) => slice,
            Self::Owned(_) => panic!("a section is written from compile-time static declarations"),
        }
    }
}

impl PartialEq for RelyingSlice {
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}

impl Eq for RelyingSlice {}

/// One segment of a typed path as a declaration holds it: its type's name and key, whether it is keyed, what it
/// stands beneath, and the frozen protocol reliances expected of the actor at this segment (ADR-0006, ADR-0022).
/// The keys are the send's, not the declaration's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeSegment {
    pub name: KindName,
    /// The type's key: name-based for named non-generic actors, id-based for generic actors (ADR-0006).
    pub key: KindKey,
    pub keyed: Keyed,
    /// Whether this segment addresses a replaceable actor via a parent-owned logical binding (ADR-0076).
    pub replaceable: bool,
    pub beneath: Beneath,
    /// Protocol reliances frozen for the actor at this segment: populated on a dependency's leaf segment, empty on
    /// ancestor segments above it.
    pub relying: RelyingSlice,
}

impl TypeSegment {
    /// The frozen protocol reliances expected of the actor at this segment.
    #[must_use]
    pub fn relying(&self) -> &[Relying] {
        self.relying.as_slice()
    }

    /// The segment at the top of the typed path this one ends: its root's.
    #[must_use]
    pub fn root(&self) -> &Self {
        let mut segment = self;
        while let Some(above) = segment.beneath.as_segment() {
            segment = above;
        }

        segment
    }

    /// The segment at the top of a compile-time static typed path: used by `const` declaration checks.
    ///
    /// # Panics
    ///
    /// Panics if called on a runtime-owned guest path segment rather than a compile-time static segment.
    #[must_use]
    pub const fn const_root(&self) -> &Self {
        let mut segment = self;
        loop {
            match &segment.beneath {
                Beneath::Top => break,
                Beneath::Type(above) => segment = above,
                Beneath::Owned(_) => panic!("const_root only runs on static type segments"),
            }
        }

        segment
    }

    /// The path to the place this segment names, when every segment on it is a singleton's, so its names alone
    /// spell it: what a spawn checks is live (ADR-0022). None when one is keyed, which no declaration can name the
    /// key of, or the path would be deeper than any path.
    #[must_use]
    pub fn singletons(&self) -> Option<ActorPath> {
        let mut names = Vec::new();
        let mut segment = self;
        loop {
            let is_too_deep = names.len() >= ActorPath::MAX_DEPTH;
            if segment.keyed == Keyed::Instanced || is_too_deep {
                return None;
            }
            names.push(PathSegment::new(segment.name.clone(), &()));
            match segment.beneath.as_segment() {
                None => break,
                Some(above) => segment = above,
            }
        }
        let mut names = names.iter().rev();
        let root = ActorPath::from_root(names.next()?);

        names.try_fold(root, |path, name| path.child(name).ok())
    }
}

/// The segment of `T`, held as a constant, so a declaration can refer to it for as long as the program runs.
struct Segment<T>(PhantomData<T>);

impl<T: ChildOf> Segment<T>
where
    T::Parent: PathParent,
{
    const OF: TypeSegment = TypeSegment {
        name: T::NAME,
        key: T::KEY,
        keyed: <T::Key as ActorKey>::KEYED,
        replaceable: T::REPLACEABLE,
        beneath: <T::Parent as PathTo>::BENEATH,
        relying: RelyingSlice::Static(&[]),
    };
}

/// The actor of type `L` at its typed path, under its keys: a place, not an actor that is live (ADR-0022).
///
/// A send at it finds whatever actor of `L`'s type is live there as it is sent, and drops the mail when none is.
#[derive(Debug, PartialEq, Eq)]
pub struct Path<L> {
    path: ActorPath,
    of: PhantomData<fn() -> L>,
}

impl<L> Clone for Path<L> {
    fn clone(&self) -> Self {
        Self { path: self.path.clone(), of: PhantomData }
    }
}

impl<L> Path<L> {
    /// The path, as its names spell it.
    #[must_use]
    pub const fn names(&self) -> &ActorPath {
        &self.path
    }
}

/// A typed path to the actor of type `L`, narrowed to the protocol `P` (ADR-0016, ADR-0022).
///
/// Serves both as the value produced by [`path_as`] for sends, asks, watches, and `turn.found` (yielding a
/// [`ProtocolRef<P>`](crate::ProtocolRef)), and as the type placed in `Actor::Depends` by `#[actor(depends(L as P))]`.
///
/// A caller declaring `depends(Host as OnlyPoke)` sends and finds through the narrowed path:
///
/// ```
/// # use aethereal_actor::{Fault, ProtocolRef, Turn, actor, path_as, protocol};
/// # use aethereal_data::Plain;
/// #
/// # #[derive(Plain)]
/// # #[kind(name = "aether.doc.narrow.poke")]
/// # struct Poke;
/// #
/// # #[derive(Plain)]
/// # #[kind(name = "aether.doc.narrow.extra")]
/// # struct Extra;
/// #
/// # #[protocol(Poke)]
/// # struct OnlyPoke;
/// #
/// # #[derive(Plain)]
/// # #[kind(name = "aether.doc.narrow.host")]
/// # struct Host;
/// #
/// # #[actor]
/// # impl Host {
/// #     fn begin(host: Self) -> Result<Self, Fault> { Ok(host) }
/// #     #[tell] fn poke(&mut self, _: Poke) -> Result<(), Fault> { Ok(()) }
/// #     #[tell] fn extra(&mut self, _: Extra) -> Result<(), Fault> { Ok(()) }
/// # }
/// #
/// # #[derive(Plain)]
/// # #[kind(name = "aether.doc.narrow.caller")]
/// # struct Caller;
/// #
/// #[actor(depends(Host as OnlyPoke))]
/// impl Caller {
///     fn begin(caller: Self) -> Result<Self, Fault> { Ok(caller) }
///
///     #[tell]
///     fn poke(&mut self, _: Poke, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
///         let narrowed = path_as::<Host, OnlyPoke>(());
///         let _found: Option<ProtocolRef<OnlyPoke>> = turn.found(&narrowed);
///         turn.to(narrowed).send(&Poke)?;
///
///         Ok(())
///     }
/// }
/// ```
///
/// A narrowed dependency does not admit un-narrowed `path::<Host>(())`:
///
/// ```compile_fail
/// # use aethereal_actor::{Fault, Turn, actor, path, protocol};
/// # use aethereal_data::Plain;
/// #
/// # #[derive(Plain)]
/// # #[kind(name = "aether.doc.narrow.poke")]
/// # struct Poke;
/// #
/// # #[derive(Plain)]
/// # #[kind(name = "aether.doc.narrow.extra")]
/// # struct Extra;
/// #
/// # #[protocol(Poke)]
/// # struct OnlyPoke;
/// #
/// # #[derive(Plain)]
/// # #[kind(name = "aether.doc.narrow.host")]
/// # struct Host;
/// #
/// # #[actor]
/// # impl Host {
/// #     fn begin(host: Self) -> Result<Self, Fault> { Ok(host) }
/// #     #[tell] fn poke(&mut self, _: Poke) -> Result<(), Fault> { Ok(()) }
/// #     #[tell] fn extra(&mut self, _: Extra) -> Result<(), Fault> { Ok(()) }
/// # }
/// #
/// # #[derive(Plain)]
/// # #[kind(name = "aether.doc.narrow.caller")]
/// # struct Caller;
/// #
/// #[actor(depends(Host as OnlyPoke))]
/// impl Caller {
///     fn begin(caller: Self) -> Result<Self, Fault> { Ok(caller) }
///
///     #[tell]
///     fn poke(&mut self, _: Poke, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
///         turn.to(path::<Host>(())).send(&Extra)?;
///
///         Ok(())
///     }
/// }
/// ```
///
/// Sending a kind outside the narrowed protocol does not build:
///
/// ```compile_fail
/// # use aethereal_actor::{Fault, Turn, actor, path_as, protocol};
/// # use aethereal_data::Plain;
/// #
/// # #[derive(Plain)]
/// # #[kind(name = "aether.doc.narrow.poke")]
/// # struct Poke;
/// #
/// # #[derive(Plain)]
/// # #[kind(name = "aether.doc.narrow.extra")]
/// # struct Extra;
/// #
/// # #[protocol(Poke)]
/// # struct OnlyPoke;
/// #
/// # #[derive(Plain)]
/// # #[kind(name = "aether.doc.narrow.host")]
/// # struct Host;
/// #
/// # #[actor]
/// # impl Host {
/// #     fn begin(host: Self) -> Result<Self, Fault> { Ok(host) }
/// #     #[tell] fn poke(&mut self, _: Poke) -> Result<(), Fault> { Ok(()) }
/// #     #[tell] fn extra(&mut self, _: Extra) -> Result<(), Fault> { Ok(()) }
/// # }
/// #
/// # #[derive(Plain)]
/// # #[kind(name = "aether.doc.narrow.caller")]
/// # struct Caller;
/// #
/// #[actor(depends(Host as OnlyPoke))]
/// impl Caller {
///     fn begin(caller: Self) -> Result<Self, Fault> { Ok(caller) }
///
///     #[tell]
///     fn poke(&mut self, _: Poke, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
///         turn.to(path_as::<Host, OnlyPoke>(())).send(&Extra)?;
///
///         Ok(())
///     }
/// }
/// ```
///
/// Narrowing to a protocol that the target does not conform to does not build:
///
/// ```compile_fail
/// # use aethereal_actor::{Fault, actor, protocol};
/// # use aethereal_data::Plain;
/// #
/// # #[derive(Plain)]
/// # #[kind(name = "aether.doc.narrow.unhandled")]
/// # struct Unhandled;
/// #
/// # #[protocol(Unhandled)]
/// # struct MissingProto;
/// #
/// # #[derive(Plain)]
/// # #[kind(name = "aether.doc.narrow.host")]
/// # struct Host;
/// #
/// # #[actor]
/// # impl Host {
/// #     fn begin(host: Self) -> Result<Self, Fault> { Ok(host) }
/// # }
/// #
/// # #[derive(Plain)]
/// # #[kind(name = "aether.doc.narrow.caller")]
/// # struct Caller;
/// #
/// #[actor(depends(Host as MissingProto))]
/// impl Caller {
///     fn begin(caller: Self) -> Result<Self, Fault> { Ok(caller) }
/// }
/// ```
#[derive(Debug, PartialEq, Eq)]
pub struct ProtocolPath<L, P> {
    path: ActorPath,
    of: PhantomData<fn() -> (L, P)>,
}

impl<L, P> Clone for ProtocolPath<L, P> {
    fn clone(&self) -> Self {
        Self { path: self.path.clone(), of: PhantomData }
    }
}

impl<L, P> ProtocolPath<L, P> {
    /// The path, as its names spell it.
    #[must_use]
    pub const fn names(&self) -> &ActorPath {
        &self.path
    }
}

/// The typed path to the actor of type `L` under `keys`, its keyed segments' keys from the root: `()` for a path of
/// singletons, a key alone for one keyed segment, a tuple for several.
///
/// ```text
/// path::<Lens>(())                    // Host, Camera, Lens
/// path::<Banner>(3)                   // the Banner beneath Army 3
/// path::<Squad>((3, Name("scout")))   // World, Army 3, Hud, Squad "scout"
/// ```
///
/// Nothing is looked up when it is made, and the actor's code never handles an id: the engine finds the actor at
/// each send.
#[must_use]
pub fn path<L: ChildOf + PathTo>(keys: L::Keys) -> Path<L> {
    const { assert!(L::DEPTH <= ActorPath::MAX_DEPTH, "a typed path is at most as deep as any path") };
    let mut segments = Vec::with_capacity(L::DEPTH);
    L::segments(keys, &mut segments);
    let mut segments = segments.iter();
    let Some(root) = segments.next() else {
        unreachable!("a type that declares where it stands is a segment of its path");
    };
    let path = segments.fold(ActorPath::from_root(root), |path, segment| {
        let Ok(child) = path.child(segment) else {
            unreachable!("its depth is checked as it builds");
        };

        child
    });

    Path { path, of: PhantomData }
}

/// The typed path to the actor of type `L` under `keys`, narrowed to the protocol `P` that `L` [`Conforms`] to
/// (ADR-0016, ADR-0022).
///
/// A caller declaring `depends(L as P)` addresses `L` through this narrowed path, freezing only `P`'s reliances so
/// unrelated handlers evolving on `L` never break compatibility.
#[must_use]
pub fn path_as<L, P>(keys: L::Keys) -> ProtocolPath<L, P>
where
    L: ChildOf + PathTo + Conforms<P>,
    P: Listed,
{
    ProtocolPath { path: path::<L>(keys).path, of: PhantomData }
}
