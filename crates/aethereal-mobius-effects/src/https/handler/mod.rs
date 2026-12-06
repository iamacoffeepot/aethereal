//! The host's handler of outbound HTTPS: it serves a sampled program's [`HttpsRequest`] effect over the HTTP
//! capability's client, sending the secret it names over TLS alone (ADR-0064, §7; ADR-0067, §5).
//!
//! [`HttpsEffects`] registers with the [`Driver`] for the request's kind as it begins. Each effect the driver relays
//! to it is checked whole before anything is dialed, then fetched over a connection of its own, which `Http` dials
//! over TLS and nothing else, and shut once its response is read. The handler never touches the host's store of
//! secrets: the client borrows the secret for the one request, in the scope of the server dialed, and scrubs it from
//! the response's body, so neither the handler nor the program ever holds its bytes.

mod convert;
#[cfg(test)]
mod tests;

use crate::https::{HttpsOutcome, HttpsRequest};
use aethereal_actor::{
    ActorRef, Answered, Beginning, Fault, Guard, Held, NativeActor, Refused, Turn, Utf8, actor, path,
};
use aethereal_data::{Bound, KindId, Plain};
use aethereal_http::{Client, Connect, Connected, Fetch, Fetched, Http, Outgoing, SecretAuth};
use aethereal_mobius_program::{
    Driver, EffectDecodeError, EffectHandled, HandleEffect, ProgramRun, RegisterCapability, decode_effect_request,
    encode_effect_reply,
};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use aethereal_tcp::Shut;
use convert::Prepared;
use std::collections::BTreeMap;

/// What [`HttpsEffects`] is made from: nothing, as what bounds a fetch is the client's settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "mobius.effects.https.effects_config")]
pub struct HttpsEffectsConfig;

/// What the handler keeps for a connect it asked of `Http`: which effect it serves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "mobius.effects.https.dialing")]
pub struct HttpsDialing {
    number: u64,
}

/// What the handler keeps for a fetch it asked of a client: which effect it serves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "mobius.effects.https.fetching")]
pub struct HttpsFetching {
    number: u64,
}

/// Where an effect the handler serves stands.
#[derive(Bound)]
#[allow(
    clippy::large_enum_variant,
    reason = "each effect served is one entry of a map, which holds its request inline until it is dialed"
)]
enum Serving {
    /// `Http` dials its server over TLS: once it answers, `request` is fetched on the connection, sent with the
    /// secret `auth` names.
    Dialing { held: Held<EffectHandled>, request: Outgoing, auth: Option<SecretAuth> },
    /// `client` fetches its request: once it answers, the client is shut.
    Fetching { held: Held<EffectHandled>, client: ActorRef<Client> },
}

/// The handler of a sampled program's [`HttpsRequest`] effect (ADR-0064, §7): a singleton root at its typed path,
/// `path::<HttpsEffects>(())`, which registers with the [`Driver`] for the request's kind as it begins.
///
/// Each effect is served on a connection of its own, so effects of many runs are served at once, each answered with
/// what its own request came to. An effect whose request would not write is answered so before anything is dialed;
/// one whose connection or fetch fails, or whose client ends before it answers, is answered with why.
#[derive(Bound)]
#[kind(name = "mobius.effects.https.effects")]
pub struct HttpsEffects {
    /// Each effect being served, by its number.
    serving: BTreeMap<u64, Serving>,
    next: u64,
}

/// It stands up on every host: a host without TLS has its connects answered `Unavailable` by `Http`, and each effect
/// so.
impl<H: Host> Bootstrap<H> for HttpsEffects {
    const SECTION: &'static str = "https_effects";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), HttpsEffectsConfig)?;

        Ok(())
    }
}

#[actor(depends(Http, Driver))]
impl HttpsEffects {
    /// Registers with the driver for the request's kind, taking the place of any handler registered for it before.
    fn begin(_: HttpsEffectsConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let handler = turn.me().protocol();
        turn.to(path::<Driver>(())).send(&RegisterCapability { kind_id: KindId::of::<HttpsRequest>(), handler })?;

        Ok(Self { serving: BTreeMap::new(), next: 0 })
    }

    /// An effect the driver relays: a request it checks whole and then dials for, or refuses. Only the program's own
    /// driver is admitted: a guest that names the driver's type, or any other actor, would otherwise have the host's
    /// secrets sent where it asks.
    #[request]
    fn handle_effect(
        &mut self,
        effect: HandleEffect,
        turn: &mut Turn<'_, Self, NativeActor<ProgramRun>>,
    ) -> Result<aethereal_actor::Reply<EffectHandled>, Fault> {
        let request = match decode_effect_request::<HttpsRequest>(turn.read(&effect.call)) {
            Ok(request) => request,
            Err(EffectDecodeError::WrongKind { .. }) => {
                return Ok(Self::denied("the effect is not an HTTPS request", turn));
            }
            Err(EffectDecodeError::Unreadable(_)) => return Ok(Self::failed("the effect's call does not read", turn)),
        };

        let checked = match convert::request(&request) {
            Ok(checked) => checked,
            Err(error) => return Self::replied(&HttpsOutcome::Err(error), turn),
        };
        let Ok(body) = turn.put(request.body) else {
            return Ok(Self::let_go(turn));
        };
        let Prepared { peer, request, auth } = match checked.prepare(body) {
            Ok(prepared) => prepared,
            Err(error) => return Self::replied(&HttpsOutcome::Err(error), turn),
        };
        let number = self.next;
        self.next += 1;
        turn.to(path::<Http>(())).ask(&Connect { peer }, &HttpsDialing { number })?;
        let (held, later) = turn.hold();
        self.serving.insert(number, Serving::Dialing { held, request, auth });

        Ok(aethereal_actor::Reply::Later(later))
    }

    /// `Http` answered a connect: the request is fetched on the connection, or its effect answered with why there is
    /// none.
    #[answer]
    fn connected(
        &mut self,
        (answered, HttpsDialing { number }): (Answered<Connected>, HttpsDialing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(Serving::Dialing { held, request, auth }) = self.serving.remove(&number) else {
            return Ok(());
        };
        let Answered::Yes(Connected::Open { client }) = answered else {
            let outcome = HttpsOutcome::Err(convert::unreached(&answered));
            return Self::answer(held, &outcome, turn);
        };
        let fetch = Fetch { request, auth };
        turn.to(client).ask(&fetch, &HttpsFetching { number })?;
        self.serving.insert(number, Serving::Fetching { held, client });

        Ok(())
    }

    /// A client answered a fetch: it is shut, as its connection served this request alone, and the effect is answered
    /// with what the fetch came to. A client that ended before it answered is answered for by the engine, so no effect
    /// waits on one for good.
    #[answer]
    fn fetched(
        &mut self,
        (answered, HttpsFetching { number }): (Answered<Fetched>, HttpsFetching),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(Serving::Fetching { held, client }) = self.serving.remove(&number) else {
            return Ok(());
        };
        turn.to(client).send(&Shut)?;
        let outcome = match answered {
            Answered::Yes(Fetched::Whole(reply)) => {
                let body = turn.read(&reply.body).to_vec();
                HttpsOutcome::Ok(convert::reply(reply, body))
            }
            Answered::Yes(Fetched::Failed(failure)) => HttpsOutcome::Err(convert::failure(failure)),
            Answered::No(why) => HttpsOutcome::Err(convert::unanswered(why)),
        };

        Self::answer(held, &outcome, turn)
    }
}

impl HttpsEffects {
    /// Answers the effect `held` with `outcome`.
    fn answer(held: Held<EffectHandled>, outcome: &HttpsOutcome, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(handled) = Self::handled(outcome, turn)? else {
            // The engine had no room for the reply: the effect is let go, which the driver reads as unanswered.
            drop(held);
            return Ok(());
        };
        turn.answer(held, &handled)?;

        Ok(())
    }

    /// Answers the effect asked in this turn with `outcome`.
    fn replied<G: Guard<Self>>(
        outcome: &HttpsOutcome,
        turn: &mut Turn<'_, Self, G>,
    ) -> Result<aethereal_actor::Reply<EffectHandled>, Fault> {
        let Some(handled) = Self::handled(outcome, turn)? else {
            return Ok(Self::let_go(turn));
        };

        Ok(aethereal_actor::Reply::Now(handled))
    }

    /// The driver's answer that hands the run `outcome`: none when the engine has no room for it.
    fn handled<G: Guard<Self>>(
        outcome: &HttpsOutcome,
        turn: &mut Turn<'_, Self, G>,
    ) -> Result<Option<EffectHandled>, Fault> {
        let Ok(reply) = turn.put(encode_effect_reply::<HttpsRequest>(outcome)?) else {
            return Ok(None);
        };

        Ok(Some(EffectHandled::Replied { reply }))
    }

    /// Refuses the effect asked in this turn, as `detail` says: the run fails as a disallowed effect.
    fn denied<G: Guard<Self>>(detail: &str, turn: &mut Turn<'_, Self, G>) -> aethereal_actor::Reply<EffectHandled> {
        let Ok(detail) = Self::put_detail(detail, turn) else {
            return Self::let_go(turn);
        };

        aethereal_actor::Reply::Now(EffectHandled::Denied { detail })
    }

    /// Fails the effect asked in this turn, as `detail` says: the run fails.
    fn failed<G: Guard<Self>>(detail: &str, turn: &mut Turn<'_, Self, G>) -> aethereal_actor::Reply<EffectHandled> {
        let Ok(detail) = Self::put_detail(detail, turn) else {
            return Self::let_go(turn);
        };

        aethereal_actor::Reply::Now(EffectHandled::Failed { detail })
    }

    /// `detail` put as a [`Utf8`] blob, written once into a buffer of the actor's pool.
    fn put_detail<G: Guard<Self>>(detail: &str, turn: &mut Turn<'_, Self, G>) -> Result<Utf8, Refused> {
        let (doing, pool) = turn.split();
        let mut buffer = pool.utf8(detail.len());
        buffer.push_str(detail);

        doing.put_utf8(buffer)
    }

    /// Lets the effect asked in this turn go unanswered, as the engine has no room for what would answer it: the
    /// driver fails its run, as it does a run whose handler did not answer.
    fn let_go<G: Guard<Self>>(turn: &mut Turn<'_, Self, G>) -> aethereal_actor::Reply<EffectHandled> {
        let (held, later) = turn.hold();
        drop(held);

        aethereal_actor::Reply::Later(later)
    }
}
