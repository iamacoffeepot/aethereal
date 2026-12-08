//! The root as the first layer of [`AcpStack`](crate::AcpStack) (ADR-0035, ADR-0070): a request from no page or this
//! machine's, bearing a session's bearer, is let in as that session's scope, and any other is answered before its body
//! is read.

use crate::root::{AcpSessions, Bearer};
use aethereal_http::stack::origin::is_origin_allowed;
use aethereal_http::stack::{Credentials, Inbound, Inward, Response};
use aethereal_tools::Caller;

/// The realm a request refused for want of a bearer is challenged in.
const REALM: &str = "bloomery";

impl AcpSessions {
    /// A request from a page of another origin is answered `403`, whatever origins the `mcp` section takes besides, and
    /// one bearing no bearer the root holds `401`; any other passes on as its session's scope.
    pub(crate) fn admit(&self, inbound: &Inbound<()>) -> Inward<Caller> {
        let sent = inbound.head.headers.iter().find(|header| header.name == "origin");
        if !is_origin_allowed(sent.map(|header| header.value.as_str()), &[]) {
            return Inward::Answer(Response::forbidden());
        }
        let Credentials::Bearer { token } = &inbound.head.credentials else {
            return Inward::Answer(Response::challenge("Bearer", REALM));
        };

        // Every held bearer is compared, so how long the check takes does not say which, or how many, a guess passed.
        let mut caller = None;
        for worker in self.workers.values() {
            if let Bearer::Held(held) = &worker.bearer
                && held.is_presented(token)
            {
                caller = Some(Caller::Scoped { scope: worker.scope });
            }
        }

        caller.map_or_else(|| Inward::Answer(Response::challenge("Bearer", REALM)), Inward::Pass)
    }
}
