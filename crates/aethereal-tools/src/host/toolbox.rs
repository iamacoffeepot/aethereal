//! The root that stands up the tools a program lists, and offers them to its holder (ADR-0037, ADR-0038).

use crate::{Holder, Offer, Offered, Tool, ToolList, ToolSheet, Withdraw};
use aethereal_actor::{
    Answered, Beginning, Down, Ending, Fault, Level, Pick, Spawn, Through, Turn, Whole, actor, path,
};
use aethereal_data::{
    Boundary, Decode, DecodeError, Encode, EncodeError, Field, Kind, KindName, Plain, Reader, Schema, Shape, Str,
    Writer,
};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Nested, Unbuilt};
use core::marker::PhantomData;
use std::collections::BTreeSet;

/// What a toolbox is made from: the per-tool configurations gathered for its list.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ToolboxConfig<C = ()>(pub C);

impl<C: Schema> Schema for ToolboxConfig<C> {
    const SHAPE: Shape = Shape::Struct { name: "ToolboxConfig", fields: &[Field { name: "configs", shape: C::SHAPE }] };
}

/// Named as one, whatever its list's configurations are.
impl<C: Schema> Kind for ToolboxConfig<C> {
    const NAME: KindName = KindName::new("aether.tools.toolbox_config");
}

impl<C, B: Boundary> Encode<B> for ToolboxConfig<C>
where
    C: Encode<B>,
{
    fn encode(&self, out: &mut Writer<'_, B>) -> Result<(), EncodeError> {
        self.0.encode(out)
    }
}

impl<C, B: Boundary> Decode<B> for ToolboxConfig<C>
where
    C: Decode<B>,
{
    fn decode(input: &mut Reader<'_, B>) -> Result<Self, DecodeError> {
        Ok(Self(C::decode(input)?))
    }
}

/// What a toolbox keeps for an offer: nothing, as any refusal ends it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.tools.offering")]
pub struct Offering;

/// Why a toolbox failed: a list that names a tool twice, a tool that did not begin, or an offer refused.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.tools.unlisted")]
pub enum Unlisted {
    /// Two tools of the list share this name.
    Repeated(Str),
    /// A tool of this kind was refused as it began.
    Unspawned(Str),
    /// The holder refused an offer, or did not answer it, which stops the program.
    Refused,
}

/// A program's tools: spawns each of `L` beneath itself and offers it to `R`, the root that holds them (ADR-0037,
/// ADR-0038): `Mcp` in a hub, [`Tools`](crate::Tools) in an engine (ADR-0053). It is sugar over [`Offer`], which any
/// actor may ask.
///
/// Each tool in `L` may declare [`Tool::Needs`] for capabilities provided by earlier roots (such as a capability-gated
/// control handle); `Toolbox` gathers every nested tool's needs at bootstrap and passes the resulting configurations
/// into each tool's spawn. Listing a capability-requiring tool without listing the root that provides it earlier fails
/// to compile:
///
/// ```compile_fail,E0277
/// use aethereal_actor::{ActorRef, Anywhere, Fault, ProtocolRef, actor};
/// use aethereal_data::Plain;
/// use aethereal_substrate::{Bootstraps, Host};
/// use aethereal_tools::{Call, Called, Tool, ToolSheet, Toolbox, Tooling, Tools};
///
/// #[derive(Clone, Copy)]
/// struct MissingCapability;
///
/// #[derive(Plain)]
/// #[kind(name = "aether.test.doc.gated_config")]
/// struct GatedConfig;
///
/// #[derive(Plain)]
/// #[kind(name = "aether.test.doc.gated_tool")]
/// struct GatedTool;
///
/// #[actor(parent = Anywhere)]
/// impl GatedTool {
///     fn begin(_: GatedConfig) -> Result<Self, Fault> {
///         Ok(Self)
///     }
///
///     #[request]
///     fn call(&mut self, _: Call) -> Result<Called, Fault> {
///         Ok(Called::Refused(aethereal_data::text!("unused")))
///     }
/// }
///
/// impl Tool for GatedTool {
///     type Needs = (MissingCapability,);
///
///     fn config(_: Self::Needs) -> GatedConfig {
///         GatedConfig
///     }
///
///     fn sheets() -> Vec<ToolSheet> {
///         Vec::new()
///     }
///
///     fn worker(me: ActorRef<Self>) -> ProtocolRef<Tooling> {
///         me.protocol()
///     }
/// }
///
/// fn assert_bootstraps<H: Host, B: Bootstraps<H, I>, I: 'static>() {}
///
/// fn missing_provider<H: Host>() {
///     assert_bootstraps::<H, (Toolbox<(GatedTool,), Tools>, (Tools, ())), _>();
/// }
/// ```
///
/// A list that is not its holder's to take fails in the order a list's failures can be found: a program with no `R`
/// listed before this does not build, and a repeated name, a tool that cannot begin, or an offer its holder refuses
/// stops the program as it starts. A list is fixed when the program is built, so each is a program built wrong, and
/// none leaves a tool running that nothing reaches.
///
/// A program has one, as `Toolbox<L, R>` has one name whatever `L` and `R` are.
pub struct Toolbox<L, R> {
    /// What to take back as it ends: each name it offered, with the worker that offered it.
    offered: Vec<Withdraw>,
    list: PhantomData<fn() -> (L, R)>,
}

impl<L, R> Schema for Toolbox<L, R> {
    const SHAPE: Shape =
        Shape::Struct { name: "Toolbox", fields: &[Field { name: "offered", shape: Vec::<Withdraw>::SHAPE }] };
}

/// Named as one, whatever its list and holder.
impl<L, R> Kind for Toolbox<L, R> {
    const NAME: KindName = KindName::new("aether.tools.toolbox");
}

impl<L, R, B: Boundary> Encode<B> for Toolbox<L, R>
where
    Vec<Withdraw>: Encode<B>,
{
    fn encode(&self, out: &mut Writer<'_, B>) -> Result<(), EncodeError> {
        self.offered.encode(out)
    }
}

impl<L, R, B: Boundary> Decode<B> for Toolbox<L, R>
where
    Vec<Withdraw>: Decode<B>,
{
    fn decode(input: &mut Reader<'_, B>) -> Result<Self, DecodeError> {
        Ok(Self { offered: Vec::decode(input)?, list: PhantomData })
    }
}

#[actor(spawns(L), depends(R))]
impl<L: ToolList, R: Holder> Toolbox<L, R> {
    fn begin(config: ToolboxConfig<L::Configs>, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let mut names = BTreeSet::new();
        for sheet in L::sheets() {
            let is_fresh = names.insert(sheet.name.clone());
            if !is_fresh {
                return Err(Fault::new(&Unlisted::Repeated(sheet.name))?);
            }
        }
        let mut offered = Vec::new();
        for offer in L::stand_up::<L, R, Whole>(config.0, turn)? {
            let worker = offer.worker;
            offered.extend(offer.tools.iter().map(|sheet| Withdraw { tool: sheet.name.clone(), worker }));
            turn.to(path::<R>(())).ask(&offer, &Offering)?;
        }

        Ok(Self { offered, list: PhantomData })
    }

    fn end(self, turn: &mut Ending<'_, Self>) -> Result<(), Fault> {
        for withdraw in &self.offered {
            turn.to(path::<R>(())).send(withdraw)?;
        }

        Ok(())
    }

    #[answer]
    fn offered(
        &mut self,
        (answered, Offering): (Answered<Offered>, Offering),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if answered == Answered::Yes(Offered::Yes) {
            return Ok(());
        }
        // A list is fixed when the program is built, so a refused offer is a program built wrong, as a repeated name
        // is: it stops, and leaves none of its tools running unreached.
        turn.log(Level::Error, format_args!("an offer was refused, so the program stops: {answered:?}"));
        turn.quit();

        Ok(())
    }
}

/// It stands up on every host, gathering every listed tool's needs from earlier roots and holding no settings of its
/// own.
impl<H: Host, L: ToolList, R: Holder> Bootstrap<H> for Toolbox<L, R> {
    const SECTION: &'static str = "toolbox";
    type Settings = ();
    type Needs = L::Needs;
    type Provides = ();

    async fn bootstrap((): (), needs: Self::Needs, cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), ToolboxConfig(L::configs(needs)))?;

        Ok(())
    }
}

/// One tool of a list, which its toolbox's list `L` holds at the path `P`: spawned with `config`, and offered.
fn stood_up<T: Tool, L: ToolList, R: Holder, P: Pick<L, Picked = T>>(
    config: T::Config,
    turn: &mut Beginning<'_, Toolbox<L, R>>,
) -> Result<Offer, Fault> {
    let spawned = Spawn::<Toolbox<L, R>, Through<P>>::spawn::<T>(turn, &(), config);
    let Ok(me) = spawned else {
        return Err(Fault::new(&Unlisted::Unspawned(Str::copy_str(T::NAME.as_str())))?);
    };

    Ok(Offer { tools: T::sheets(), worker: T::worker(me) })
}

/// A tool is a list of itself.
impl<T: Tool> ToolList for T {
    type Needs = T::Needs;
    type Configs = T::Config;

    fn configs(needs: Self::Needs) -> Self::Configs {
        T::config(needs)
    }

    fn sheets() -> Vec<ToolSheet> {
        T::sheets()
    }

    fn stand_up<L: ToolList, R: Holder, P: Pick<L, Picked = Self>>(
        config: Self::Configs,
        turn: &mut Beginning<'_, Toolbox<L, R>>,
    ) -> Result<Vec<Offer>, Fault> {
        Ok(vec![stood_up::<T, L, R, P>(config, turn)?])
    }
}

/// An empty list needs nothing and spawns nothing.
impl ToolList for () {
    type Needs = ();
    type Configs = ();

    fn configs((): ()) {}

    fn sheets() -> Vec<ToolSheet> {
        Vec::new()
    }

    fn stand_up<L: ToolList, R: Holder, P: Pick<L, Picked = Self>>(
        (): (),
        _turn: &mut Beginning<'_, Toolbox<L, R>>,
    ) -> Result<Vec<Offer>, Fault> {
        Ok(Vec::new())
    }
}

macro_rules! tools {
    ($( ($($name:ident $var:ident $place:literal)+) )*) => {$(
        impl<$($name: ToolList),+> ToolList for ($($name,)+) {
            type Needs = Nested<($($name::Needs,)+)>;
            type Configs = ($($name::Configs,)+);

            fn configs(Nested(($($var,)+)): Self::Needs) -> Self::Configs {
                ($($name::configs($var),)+)
            }

            fn sheets() -> Vec<ToolSheet> {
                let sheets: Vec<Vec<ToolSheet>> = vec![$($name::sheets()),+];

                sheets.concat()
            }

            fn stand_up<L: ToolList, R: Holder, P: Pick<L, Picked = Self>>(
                ($($var,)+): Self::Configs,
                turn: &mut Beginning<'_, Toolbox<L, R>>,
            ) -> Result<Vec<Offer>, Fault> {
                let offers: Vec<Vec<Offer>> = vec![$($name::stand_up::<L, R, Down<P, $place>>($var, turn)?),+];

                Ok(offers.into_iter().flatten().collect())
            }
        }
    )*};
}

tools! {
    (A a 0)
    (A a 0 B b 1)
    (A a 0 B b 1 C c 2)
    (A a 0 B b 1 C c 2 D d 3)
    (A a 0 B b 1 C c 2 D d 3 E e 4)
    (A a 0 B b 1 C c 2 D d 3 E e 4 F f 5)
    (A a 0 B b 1 C c 2 D d 3 E e 4 F f 5 G g 6)
    (A a 0 B b 1 C c 2 D d 3 E e 4 F f 5 G g 6 H h 7)
}
