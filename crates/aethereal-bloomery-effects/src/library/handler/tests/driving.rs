//! The programs that drive the handler as a host does, publishing guest modules the journal keeps, run by the crate's
//! executor of tests (ADR-0064).

use crate::driving::programs;
use crate::library::{LibraryEnv, PublishModulesRequest, PublishOutcome};
use aethereal_bloomery_journal::{Blob, ErasedRef};
use aethereal_bloomery_program::{Effect, EffectCall, Env, FaultError, Program, ProgramName, Sampled, StartRequest};
use aethereal_data::{Digest, Kind, KindId, Plain, text};

/// Publishes the modules the request it is handed names, and makes what the publish came to.
#[derive(Default)]
pub struct Publish;

impl Program for Publish {
    const NAME: ProgramName = ProgramName::new("publish");

    type Mode = Sampled<(PublishModulesRequest,)>;
    type Input = PublishModulesRequest;
    type Result = PublishOutcome;

    async fn run(
        &self,
        request: &PublishModulesRequest,
        env: &mut Env<Self::Mode>,
    ) -> Result<PublishOutcome, FaultError> {
        Ok(env.publish_modules(request).await?)
    }
}

/// The digests of the blobs a [`Guess`] names: cited by nothing, so the journal keeps whatever it keeps under each,
/// or nothing.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "test.library.digests")]
pub struct Digests {
    pub digests: Vec<Digest>,
}

/// Publishes the blobs whose digests it is handed, as a program that names a blob by a digest it holds, which the
/// journal may keep as no blob, or not at all, and makes what the publish came to.
#[derive(Default)]
pub struct Guess;

impl Program for Guess {
    const NAME: ProgramName = ProgramName::new("guess");

    type Mode = Sampled<(PublishModulesRequest,)>;
    type Input = Digests;
    type Result = PublishOutcome;

    async fn run(&self, digests: &Digests, env: &mut Env<Self::Mode>) -> Result<PublishOutcome, FaultError> {
        let modules = digests
            .digests
            .iter()
            .filter_map(|&digest| ErasedRef::from_parts(Blob::KEY, KindId::of::<Blob>(), digest).typed::<Blob>())
            .collect();

        Ok(env.publish_modules(&PublishModulesRequest { modules }).await?)
    }
}

/// A mislabeled effect whose request carries [`PublishOutcome`]'s key, so the driver relays [`Mislabel`]'s call to the
/// library's handler and lets the handler itself refuse the mismatched key.
pub struct Mislabeled;

impl Effect for Mislabeled {
    type Request = PublishOutcome;
    type Reply = PublishOutcome;
}

/// Declared to the driver as any program is: its run is the executor's, which asks for a publish under another kind's
/// key, beside the publish's id, so the driver relays it to the handler.
#[derive(Default)]
pub struct Mislabel;

impl Program for Mislabel {
    const NAME: ProgramName = ProgramName::new("mislabel");

    type Mode = Sampled<(Mislabeled,)>;
    type Input = PublishModulesRequest;
    type Result = PublishOutcome;

    async fn run(&self, _: &PublishModulesRequest, _: &mut Env<Self::Mode>) -> Result<PublishOutcome, FaultError> {
        Err(FaultError::new(text!("the executor runs it")))
    }
}

/// Declared to the driver as any program is: its run is the executor's, which asks for a publish of the publish's own
/// kind whose bytes do not read as one.
#[derive(Default)]
pub struct Garble;

impl Program for Garble {
    const NAME: ProgramName = ProgramName::new("garble");

    type Mode = Sampled<(PublishModulesRequest,)>;
    type Input = PublishModulesRequest;
    type Result = PublishOutcome;

    async fn run(&self, _: &PublishModulesRequest, _: &mut Env<Self::Mode>) -> Result<PublishOutcome, FaultError> {
        Err(FaultError::new(text!("the executor runs it")))
    }
}

programs!(PROGRAMS, [Publish, Guess, Mislabel, Garble], forged);

/// The call [`Mislabel`] or [`Garble`] asks: under another kind's key, beside the publish's id; or of the publish's own
/// kind, in bytes that do not read as one.
fn forged(request: &StartRequest) -> Option<EffectCall> {
    let publish_id = KindId::of::<PublishModulesRequest>();
    if request.name == Mislabel::NAME {
        let payload = request.input_bytes.clone();
        return Some(EffectCall { kind_key: PublishOutcome::KEY, kind_id: publish_id, payload });
    }
    let is_garble = request.name == Garble::NAME;

    is_garble.then(|| EffectCall { kind_key: PublishModulesRequest::KEY, kind_id: publish_id, payload: vec![0xff] })
}
