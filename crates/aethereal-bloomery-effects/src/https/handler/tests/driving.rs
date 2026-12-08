//! The programs that drive the handler as a host does, asking for an HTTPS request, run by the crate's executor of
//! tests (ADR-0064).

use crate::driving::programs;
use crate::https::{HttpsEnv, HttpsOutcome, HttpsRequest};
use aethereal_bloomery_program::{Effect, EffectCall, Env, FaultError, Program, ProgramName, Sampled, StartRequest};
use aethereal_data::{Kind, KindId, text};

/// Fetches the request it is handed, and makes what it came to.
#[derive(Default)]
pub struct Fetch;

impl Program for Fetch {
    const NAME: ProgramName = ProgramName::new("fetch");

    type Mode = Sampled<(HttpsRequest,)>;
    type Input = HttpsRequest;
    type Result = HttpsOutcome;

    async fn run(&self, request: &HttpsRequest, env: &mut Env<Self::Mode>) -> Result<HttpsOutcome, FaultError> {
        Ok(env.https_fetch(request).await?)
    }
}

/// A mislabeled effect whose request carries [`HttpsOutcome`]'s key, so the driver relays [`Mislabel`]'s call to the
/// HTTPS handler and lets the handler itself refuse the mismatched key.
pub struct Mislabeled;

impl Effect for Mislabeled {
    type Request = HttpsOutcome;
    type Reply = HttpsOutcome;
}

/// Declared to the driver as any program is: its run is the executor's, which asks for the request it is handed
/// under another kind's key, beside the HTTPS request's id, so the driver relays it to the handler.
#[derive(Default)]
pub struct Mislabel;

impl Program for Mislabel {
    const NAME: ProgramName = ProgramName::new("mislabel");

    type Mode = Sampled<(Mislabeled,)>;
    type Input = HttpsRequest;
    type Result = HttpsOutcome;

    async fn run(&self, _: &HttpsRequest, _: &mut Env<Self::Mode>) -> Result<HttpsOutcome, FaultError> {
        Err(FaultError::new(text!("the executor runs it")))
    }
}

programs!(PROGRAMS, [Fetch, Mislabel], mislabeled);

/// The call [`Mislabel`] asks, under another kind's key: the request it is handed, beside the HTTPS request's id.
fn mislabeled(request: &StartRequest) -> Option<EffectCall> {
    let is_mislabel = request.name == Mislabel::NAME;
    is_mislabel.then(|| EffectCall {
        kind_key: HttpsOutcome::KEY,
        kind_id: KindId::of::<HttpsRequest>(),
        payload: request.input_bytes.clone(),
    })
}
