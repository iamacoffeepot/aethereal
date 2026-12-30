//! A program's roots, a list, and what bootstrapping them in order asks: their sections composed, each one's needs
//! found among what those before it provide, and each one begun (ADR-0029).

use super::provided::Provisions;
use super::{Boot, Bootstrapping, Drawn, Gathers, Host, ProgramError, Provision, Reader};
use crate::Engine;
use aethereal_data::Kind as _;
use aethereal_data::config::{Configuration, Parts, RootSettings};
use core::pin::Pin;

/// The engine, the host's hosting, the configuration's sections not yet taken, and the program's root list, as a
/// program's roots bootstrap: handed from each root's bootstrap to the next, and to the host once the last has.
pub struct Stage<'host, H: Host> {
    pub engine: Engine,
    pub hosting: H::Hosting<'host>,
    pub configuration: Configuration,
    pub root_list: Vec<Drawn>,
}

impl<'host, H: Host> Stage<'host, H> {
    /// The stage of `engine`, `hosting`, `configuration`, and the root list `root_list`.
    #[must_use]
    pub const fn new(
        engine: Engine,
        hosting: H::Hosting<'host>,
        configuration: Configuration,
        root_list: Vec<Drawn>,
    ) -> Self {
        Self { engine, hosting, configuration, root_list }
    }

    /// The engine and the hosting, the roots bootstrapped.
    #[must_use]
    pub fn into_made(self) -> (Engine, H::Hosting<'host>) {
        (self.engine, self.hosting)
    }
}

/// One section composed so far, and what reads it.
struct Read {
    name: &'static str,
    reader: Reader,
}

/// The sections composed so far, and what reads each, as a program is put together.
#[derive(Default)]
pub struct Composing {
    parts: Parts,
    read: Vec<Read>,
}

impl Composing {
    /// No sections yet.
    #[must_use]
    pub const fn new() -> Self {
        Self { parts: Parts::new(), read: Vec::new() }
    }

    /// The sections with `S`'s added under `name`, its defaults `defaults`, read by `reader`, when it brings one.
    ///
    /// # Errors
    ///
    /// [`ProgramError::Repeated`] when a section of that name is composed already, naming what reads each.
    pub fn add<S: RootSettings>(
        mut self,
        name: &'static str,
        reader: Reader,
        defaults: &S,
    ) -> Result<Self, ProgramError> {
        if !S::SECTIONED {
            return Ok(self);
        }

        self.read.push(Read { name, reader });
        match S::compose(self.parts, name, defaults) {
            Ok(parts) => Ok(Self { parts, read: self.read }),
            Err(repeated) => {
                let readers = self.read.into_iter().filter(|read| read.name == repeated.name).map(|read| read.reader);
                Err(ProgramError::Repeated { name: repeated.name, readers: readers.collect() })
            }
        }
    }

    /// Appends pre-encoded root section `parts` read by `reader` under `name`.
    ///
    /// # Errors
    ///
    /// [`ProgramError::Repeated`] when a section of that name is composed already, naming what reads each.
    pub fn merge(mut self, name: &'static str, reader: Reader, parts: &Parts) -> Result<Self, ProgramError> {
        self.read.push(Read { name, reader });
        match self.parts.extend_from(parts) {
            Ok(()) => Ok(self),
            Err(repeated) => {
                let readers = self.read.into_iter().filter(|read| read.name == repeated.name).map(|read| read.reader);
                Err(ProgramError::Repeated { name: repeated.name, readers: readers.collect() })
            }
        }
    }

    /// The sections composed.
    #[must_use]
    pub fn into_parts(self) -> Parts {
        self.parts
    }
}

/// One root's boxed bootstrap future, erasing its concrete state machine so [`Bootstraps::bootstrap`] awaits each root
/// sequentially on a flat stack rather than nesting one future per root.
type Stepping<'host, H> = Pin<Box<dyn Future<Output = Result<(Stage<'host, H>, Provisions), ProgramError>> + 'host>>;

/// Function pointer executing one root's bootstrap step.
type StepFn<H> = for<'host> fn(Stage<'host, H>, Provisions) -> Stepping<'host, H>;

/// One root's bootstrap step, collected in list order so [`Bootstraps::bootstrap`] runs every root in a flat loop
/// with constant stack depth regardless of how many roots a program lists.
pub struct BootstrapStep<H: Host>(StepFn<H>);

/// Runs every collected bootstrap step in order on `stage` with constant stack depth and a single flat [`Provisions`]
/// bag.
///
/// # Errors
///
/// The first failure: a section not left to take, or a root's bootstrap, naming the root.
pub async fn run_steps<H: Host>(
    steps: Vec<BootstrapStep<H>>,
    mut stage: Stage<'_, H>,
) -> Result<(Stage<'_, H>, Provisions), ProgramError> {
    let mut provisions = Provisions::default();
    for step in steps {
        (stage, provisions) = (step.0)(stage, provisions).await?;
    }

    Ok((stage, provisions))
}

/// A program's roots, `()` for none and `(A, S)` for the root `A` listed after those of `S`, bootstrapped in order:
/// each one's needs found among what those before it provided, at the places `I` (ADR-0029).
#[diagnostic::on_unimplemented(
    message = "the roots `{Self}` do not bootstrap in this order on `{H}`",
    label = "a root here needs what no root listed before it provides",
    note = "list the root that provides each type a root needs before it"
)]
pub trait Bootstraps<H: Host, I: 'static>: 'static {
    /// What the roots provided, the last root's first (used for compile-time checking of `Needs`).
    type Provided: 'static;

    /// Appends each root's bootstrap step onto `steps`, in the order they were listed.
    fn collect_steps(steps: &mut Vec<BootstrapStep<H>>);

    /// Bootstraps each root on `stage`, in the order they were listed, each awaited before the next begins.
    ///
    /// # Errors
    ///
    /// The first failure: a section not left to take, or a root's bootstrap, naming the root.
    fn bootstrap(stage: Stage<'_, H>) -> impl Future<Output = Result<Stage<'_, H>, ProgramError>> {
        async move {
            let mut steps = Vec::new();
            Self::collect_steps(&mut steps);
            let (stage, _) = run_steps(steps, stage).await?;
            Ok(stage)
        }
    }
}

impl<H: Host> Bootstraps<H, ()> for () {
    type Provided = ();

    fn collect_steps(_steps: &mut Vec<BootstrapStep<H>>) {}
}

impl<H: Host, A, S, IA, IS> Bootstraps<H, (IA, IS)> for (A, S)
where
    A: Boot<H>,
    S: Bootstraps<H, IS>,
    S::Provided: Gathers<A::Needs, IA>,
    A::Provides: Provision<S::Provided>,
    IA: 'static,
    IS: 'static,
    <A::Provides as Provision<S::Provided>>::Onto: 'static,
{
    type Provided = <A::Provides as Provision<S::Provided>>::Onto;

    fn collect_steps(steps: &mut Vec<BootstrapStep<H>>) {
        S::collect_steps(steps);
        steps.push(BootstrapStep(step::<H, A, S, IA, IS>));
    }
}

/// Runs one root's bootstrap step on `stage` using the flat `provisions` bag from preceding roots.
fn step<H, A, S, IA, IS>(mut stage: Stage<'_, H>, mut provisions: Provisions) -> Stepping<'_, H>
where
    H: Host,
    A: Boot<H>,
    S: Bootstraps<H, IS>,
    S::Provided: Gathers<A::Needs, IA>,
    A::Provides: Provision<S::Provided>,
    IA: 'static,
    IS: 'static,
    <A::Provides as Provision<S::Provided>>::Onto: 'static,
{
    Box::pin(async move {
        let settings = A::Settings::take(&mut stage.configuration, A::SECTION)?;
        let needs = <S::Provided as Gathers<A::Needs, IA>>::gather_from(&provisions);

        let mut cx = Bootstrapping::of(stage);
        let provides = A::bootstrap(settings, needs, &mut cx)
            .await
            .map_err(|why| ProgramError::Root { root: A::Root::NAME, why })?;
        <A::Provides as Provision<S::Provided>>::store_into(provides, &mut provisions);

        Ok((cx.into_stage(), provisions))
    })
}
