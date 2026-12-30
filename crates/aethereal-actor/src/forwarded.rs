//! A request an actor answers with what another actor, or a job, answers it: what the actor keeps while it waits
//! (ADR-0017).

use crate::guard::Guard;
use crate::{Actors, Answered, Doing, Held};
use aethereal_data::{Bound, Encode, EncodeError, Kind, KindName};

/// A request this actor holds while it asks something else for the answer: the context of that ask, which holds the
/// request, the answer to give when none comes, and `context`, whatever else the actor keeps beside it (ADR-0017).
///
/// [`Turn::forward`](crate::Doing::forward) and [`Turn::forward_to_job`](crate::Turn::forward_to_job) hold the request
/// and ask with one in a single call. The answer comes to the actor's `#[answer]` of `(Answered<A>, Forwarded<A, C>)`,
/// which hands it on with [`answer`](Self::answer), and one handler does so for as many kinds as its `#[answer(…)]`
/// lists (ADR-0059):
///
/// ```
/// use aethereal_actor::{ActorRef, Actors, Answered, Fault, Forwarded, Later, Turn, actor};
/// use aethereal_data::{Bound, Encode, Kind, Plain};
///
/// #[derive(Plain)]
/// #[kind(name = "aether.example.which_tile")]
/// struct WhichTile;
///
/// #[derive(Plain)]
/// #[kind(name = "aether.example.tile_is")]
/// enum TileIs {
///     Grass,
///     Unknown,
/// }
///
/// #[derive(Plain)]
/// #[kind(name = "aether.example.how_high")]
/// struct HowHigh;
///
/// #[derive(Plain)]
/// #[kind(name = "aether.example.height_is")]
/// enum HeightIs {
///     Meters(u32),
///     Unknown,
/// }
/// #
/// # #[derive(Plain)]
/// # #[kind(name = "aether.example.map")]
/// # struct Map;
/// #
/// # #[actor]
/// # impl Map {
/// #     fn begin(map: Map) -> Result<Self, Fault> {
/// #         Ok(map)
/// #     }
/// #
/// #     #[request]
/// #     fn which(&mut self, _: WhichTile) -> Result<TileIs, Fault> {
/// #         Ok(TileIs::Grass)
/// #     }
/// #
/// #     #[request]
/// #     fn how_high(&mut self, _: HowHigh) -> Result<HeightIs, Fault> {
/// #         Ok(HeightIs::Meters(3))
/// #     }
/// # }
///
/// #[derive(Bound)]
/// #[kind(name = "aether.example.guide")]
/// struct Guide {
///     map: ActorRef<Map>,
/// }
///
/// #[actor]
/// impl Guide {
///     fn begin(guide: Guide) -> Result<Self, Fault> {
///         Ok(guide)
///     }
///
///     #[request]
///     fn which(&mut self, which: WhichTile, turn: &mut Turn<'_, Self>) -> Result<Later<TileIs>, Fault> {
///         Ok(turn.forward(self.map, &which, TileIs::Unknown)?)
///     }
///
///     #[request]
///     fn how_high(&mut self, how_high: HowHigh, turn: &mut Turn<'_, Self>) -> Result<Later<HeightIs>, Fault> {
///         Ok(turn.forward(self.map, &how_high, HeightIs::Unknown)?)
///     }
///
///     #[answer(TileIs, HeightIs)]
///     fn answered<A: Kind + Encode<Actors>>(
///         &mut self,
///         (answered, forwarded): (Answered<A>, Forwarded<A>),
///         turn: &mut Turn<'_, Self>,
///     ) -> Result<(), Fault> {
///         forwarded.answer(turn, answered)?;
///
///         Ok(())
///     }
/// }
/// ```
///
/// An actor that asks in a later turn than the one that held the request, as one that queues what it is asked does, or
/// that keeps a context of its own, asks with one it makes: `turn.to(worker).ask(&read, &Forwarded::new(held,
/// FileRead::Failed, worker))`.
///
/// It is a context, never mail: it holds a [`Held`], which crosses [`Within`](crate::Within) alone.
#[derive(Bound)]
pub struct Forwarded<A, C = ()> {
    held: Held<A>,
    unanswered: A,
    context: C,
}

/// Named as the answer it waits for is.
impl<A: Kind, C> Kind for Forwarded<A, C>
where
    Self: aethereal_data::Schema,
{
    const NAME: KindName = A::NAME;
}

impl<A, C> Forwarded<A, C> {
    /// The request `held`, to be answered with what is asked for it, or with `unanswered` when no answer comes, and
    /// `context`, which [`answer`](Self::answer) hands back.
    pub const fn new(held: Held<A>, unanswered: A, context: C) -> Self {
        Self { held, unanswered, context }
    }
}

impl<A: Kind + Encode<Actors>, C> Forwarded<A, C> {
    /// Answers the request it holds with what was `answered`, or with what it was made to say when nothing was, and
    /// hands back the context kept beside it.
    ///
    /// # Errors
    ///
    /// As [`Turn::answer`](crate::Doing::answer).
    pub fn answer<Me, F: Guard<Me>, M>(
        self,
        turn: &mut Doing<'_, Me, F, M>,
        answered: Answered<A>,
    ) -> Result<C, EncodeError> {
        let Self { held, unanswered, context } = self;
        turn.answer(held, &answered.unwrap_or(unanswered))?;

        Ok(context)
    }
}
