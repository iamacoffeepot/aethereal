//! Guests' code for a test of what publishes it, with no runtime of guests (ADR-0015, ADR-0054): each module is a
//! string of bytes that makes native actor types, which the library takes in, commits, and publishes as it would a
//! module built for WebAssembly, and a root made from it is a guest of the blob as one made by a runtime is.
//!
//! [`NativeModules::lamps`] holds the modules the tests of the library, and of what asks it to publish, share: two
//! builds of one kind, a lamp, whose second drops what the first is told; a shade, another kind; one that makes
//! nothing; and a watcher, a native root that relies on a lamp for what it is told, so a publish of the second build
//! over a live lamp it watches is refused for it.

use aethereal_actor::{
    Birth, BlobId, BlobType, Bytes, CompiledCode, Declared, Fault, Guests, Links, ProtocolRef, Refused, Runs, Turn,
    Unfit, actor, section,
};
use aethereal_data::{ActorPath, Budget, Kind, KindName, Plain, text};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

/// The bytes of the lamp's first build.
pub const FIRST_LAMP: &[u8] = b"native module: the lamp, first build";

/// The bytes of the lamp's second build, which drops [`Flick`].
pub const SECOND_LAMP: &[u8] = b"native module: the lamp, second build";

/// The bytes of the module that makes the shade.
pub const SHADE: &[u8] = b"native module: the shade";

/// The bytes of a module that makes no actor type.
pub const BARE: &[u8] = b"native module: nothing";

/// The bytes of no module: the guests' host refuses them.
pub const UNFIT: &[u8] = b"no module at all";

/// A module of native types: its bytes, each type it makes as its section declares it, a guest's, and each type as the
/// program keeps it, which begins an actor of it.
pub struct NativeModule {
    bytes: &'static [u8],
    links: Links,
    declared: Vec<&'static Declared>,
}

impl NativeModule {
    /// The module whose bytes are `bytes`, making the types its section, `section`, declares, each begun as `links`
    /// keeps it: a module's section, as [`section::bytes`] writes it, is read back as a guest's host reads it, so an
    /// actor of each type may move onto other code, and a proof of one relies on it (ADR-0054).
    ///
    /// # Errors
    ///
    /// Why the section does not read back.
    pub fn new(bytes: &'static [u8], section: &[u8], links: Links) -> Result<Self, Unfit> {
        let made = section::read(section, &mut Budget::new(1 << 16))?;
        let declared = made.iter().map(section::Made::leak).collect();

        Ok(Self { bytes, links, declared })
    }
}

/// The section of a module that makes the types `$types`, as the constant `$section`.
macro_rules! section {
    ($section:ident, [$($types:ty),*]) => {
        const $section: &[u8] = {
            const TYPES: &[&Declared] = &[$(Declared::of::<$types>()),*];
            const ROOM: usize = section::room(TYPES);
            const LEN: usize = section::len::<ROOM>(TYPES);
            const BYTES: [u8; LEN] = section::bytes::<LEN, ROOM>(TYPES);

            &BYTES
        };
    };
}

section!(FIRST_LAMP_SECTION, [FirstLamp]);
section!(SECOND_LAMP_SECTION, [SecondLamp]);
section!(SHADE_SECTION, [Shade]);
section!(BARE_SECTION, []);

/// The guests of an engine whose code is native modules: each taken in under a blob by its bytes, refused when no
/// module has them.
pub struct NativeModules {
    modules: Vec<NativeModule>,
    /// The module each blob taken in is, by its place in `modules`. Locked: compiles run on job threads while a step
    /// commits and begins, and the seam is `Sync`.
    taken: Mutex<BTreeMap<BlobId, usize>>,
    /// Each blob's type handed out, kept so one is made once: the seam lends them for the engine's life. Locked as
    /// `taken` is.
    types: Mutex<Vec<&'static BlobType>>,
}

impl NativeModules {
    /// The guests whose code is `modules`.
    #[must_use]
    pub fn new(modules: Vec<NativeModule>) -> Self {
        Self { modules, taken: Mutex::default(), types: Mutex::default() }
    }

    /// The lamps' modules: [`FIRST_LAMP`], [`SECOND_LAMP`], [`SHADE`], and [`BARE`].
    ///
    /// # Errors
    ///
    /// Why a section of theirs does not read back.
    pub fn lamps() -> Result<Arc<Self>, Unfit> {
        let modules = vec![
            NativeModule::new(FIRST_LAMP, FIRST_LAMP_SECTION, Links::default().with::<FirstLamp>())?,
            NativeModule::new(SECOND_LAMP, SECOND_LAMP_SECTION, Links::default().with::<SecondLamp>())?,
            NativeModule::new(SHADE, SHADE_SECTION, Links::default().with::<Shade>())?,
            NativeModule::new(BARE, BARE_SECTION, Links::default())?,
        ];

        Ok(Arc::new(Self::new(modules)))
    }

    /// The place of the module whose bytes are `bytes`.
    fn place(&self, bytes: &[u8]) -> Result<usize, Unfit> {
        let place = self.modules.iter().position(|module| module.bytes == bytes);

        place.ok_or_else(|| Unfit::Uncompiled(text!("no native module has these bytes")))
    }

    /// The module the blob `code` was taken in as.
    fn module(&self, code: BlobId) -> Option<&NativeModule> {
        let place = *self.taken.lock().unwrap_or_else(PoisonError::into_inner).get(&code)?;

        self.modules.get(place)
    }

    /// The type of the blob `code` that `declared` declares, made once.
    fn blob_type(&self, code: BlobId, declared: &'static Declared) -> &'static BlobType {
        let mut types = self.types.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(made) = types.iter().copied().find(|made| made.is(code, declared)) {
            return made;
        }
        let made: &'static BlobType = Box::leak(Box::new(BlobType { blob: code, declared }));
        types.push(made);

        made
    }

    /// The type the blob `code` makes that `found` picks out.
    fn find(&self, code: BlobId, found: impl Fn(&Declared) -> bool) -> Option<&'static BlobType> {
        let declared = self.module(code)?.declared.iter().copied().find(|declared| found(declared))?;

        Some(self.blob_type(code, declared))
    }
}

impl Guests for NativeModules {
    fn compile(&self, bytes: &[u8]) -> Result<CompiledCode, Unfit> {
        self.place(bytes).map(CompiledCode::new)
    }

    fn commit(&self, code: BlobId, bytes: &[u8], _: CompiledCode) -> Result<(), Unfit> {
        self.load(code, bytes)
    }

    fn load(&self, code: BlobId, bytes: &[u8]) -> Result<(), Unfit> {
        let place = self.place(bytes)?;
        self.taken.lock().unwrap_or_else(PoisonError::into_inner).insert(code, place);

        Ok(())
    }

    fn unload(&self, code: BlobId) {
        self.taken.lock().unwrap_or_else(PoisonError::into_inner).remove(&code);
    }

    fn made(&self, code: BlobId, declared: &'static Declared) -> Option<&'static BlobType> {
        self.find(code, |made| made.name() == declared.name())
    }

    fn named(&self, code: BlobId, kind: &KindName) -> Option<&'static BlobType> {
        self.find(code, |made| made.name() == kind)
    }

    fn kinds(&self, code: BlobId) -> Vec<KindName> {
        let Some(module) = self.module(code) else {
            return Vec::new();
        };
        let mut kinds: Vec<KindName> = module.declared.iter().map(|declared| declared.name().clone()).collect();
        kinds.sort();
        kinds.dedup();

        kinds
    }

    fn types(&self, code: BlobId) -> Option<Arc<[&'static Declared]>> {
        self.module(code).map(|module| Arc::from(module.declared.as_slice()))
    }

    fn begin(
        &self,
        code: &Bytes,
        made: &'static BlobType,
        config: &[u8],
        birth: Birth<'_>,
    ) -> Result<Box<dyn Runs>, Refused> {
        let link = self.module(code.id()).and_then(|module| module.links.get(made.declared.name()));
        let Some(link) = link else {
            return Err(Refused::NotMade);
        };

        (link.begin)(config, birth)
    }
}

/// What a lamp of the first build is told, and the second drops.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.library.harness.flick")]
pub struct Flick;

/// The lamp, as its first build makes it: told [`Flick`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.library.harness.lamp")]
pub struct FirstLamp;

#[actor]
impl FirstLamp {
    fn begin(lamp: Self) -> Result<Self, Fault> {
        Ok(lamp)
    }

    #[tell]
    #[allow(clippy::unnecessary_wraps, reason = "a handler answers with a result")]
    #[allow(clippy::unused_self, reason = "a handler takes the actor")]
    fn flick(&mut self, _: Flick) -> Result<(), Fault> {
        Ok(())
    }
}

/// The lamp, as its second build makes it: told nothing, sharing [`FirstLamp`]'s kind name so publishing it moves
/// the lamp's head.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub struct SecondLamp;

impl Kind for SecondLamp {
    const NAME: KindName = FirstLamp::NAME;
}

#[actor]
impl SecondLamp {
    fn begin(lamp: Self) -> Result<Self, Fault> {
        Ok(lamp)
    }
}

/// The shade: another kind than the lamp's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.library.harness.shade")]
pub struct Shade;

#[actor]
impl Shade {
    fn begin(shade: Self) -> Result<Self, Fault> {
        Ok(shade)
    }
}

/// A native root that relies on the lamp at `at` for [`Flick`] once told [`Watch`], until it ends.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.library.harness.watcher")]
pub struct Watcher {
    pub at: ActorPath,
}

/// A word to a [`Watcher`] to prove its lamp told [`Flick`], and to flick it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.library.harness.watch")]
pub struct Watch;

#[actor]
impl Watcher {
    fn begin(watcher: Self) -> Result<Self, Fault> {
        Ok(watcher)
    }

    #[tell]
    fn watch(&mut self, _: Watch, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(found) = turn.resolve(&self.at) else {
            return Ok(());
        };
        let lamp: Option<ProtocolRef<(Flick,)>> = turn.cast(found);
        if let Some(lamp) = lamp {
            turn.to(lamp).send(&Flick)?;
        }

        Ok(())
    }
}
