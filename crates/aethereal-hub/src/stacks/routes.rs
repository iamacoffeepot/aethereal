//! The last layer of the sessions' stack (ADR-0035, ADR-0057): `Mcp`'s route and git's.

use crate::cache::{BuildCache, CacheKey};
use aethereal_actor::path;
use aethereal_git::Git;
use aethereal_http::stack::LayerForm;
use aethereal_http::{Method, Route, Router, Routes, Unroutable};
use aethereal_mcp::Mcp;
use aethereal_tools::Caller;

/// The routes of the sessions' port, each asked with the session `Sessions` attached: `POST /mcp` to `Mcp`, the hub's
/// tools; git's smart HTTP to `Git`, the hub's one repository, under `/git`; and the shared `sccache` HTTP blob cache
/// to [`BuildCache`], under `/sccache`. The owner's port has no git route: the owner reaches the repository over ssh.
pub struct ContainerRoutes;

impl LayerForm for ContainerRoutes {
    type Form = Router<Self>;
}

impl Routes for ContainerRoutes {
    type Attached = Caller;
    type Handlers = (Route<Mcp, ()>, Route<Git, ()>, Route<BuildCache, ()>, Route<BuildCache, CacheKey>);

    fn routes(router: Router<Self>) -> Result<Router<Self>, Unroutable> {
        router
            .route(Method::Post, "/mcp", |()| path::<Mcp>(()))?
            .route(Method::Get, "/git/info/refs", |()| path::<Git>(()))?
            .route(Method::Post, "/git/git-upload-pack", |()| path::<Git>(()))?
            .route(Method::Post, "/git/git-receive-pack", |()| path::<Git>(()))?
            .route(Method::Get, "/sccache/.sccache_check", |()| path::<BuildCache>(()))?
            .route(Method::Head, "/sccache/.sccache_check", |()| path::<BuildCache>(()))?
            .route(Method::Put, "/sccache/.sccache_check", |()| path::<BuildCache>(()))?
            .route(Method::Get, "/sccache/{d0}/{d1}/{d2}/{key}", |_: CacheKey| path::<BuildCache>(()))?
            .route(Method::Head, "/sccache/{d0}/{d1}/{d2}/{key}", |_: CacheKey| path::<BuildCache>(()))?
            .route(Method::Put, "/sccache/{d0}/{d1}/{d2}/{key}", |_: CacheKey| path::<BuildCache>(()))?
            .route(Method::Get, "/sccache/preprocessor/{d0}/{d1}/{d2}/{key}", |_: CacheKey| path::<BuildCache>(()))?
            .route(Method::Head, "/sccache/preprocessor/{d0}/{d1}/{d2}/{key}", |_: CacheKey| path::<BuildCache>(()))?
            .route(Method::Put, "/sccache/preprocessor/{d0}/{d1}/{d2}/{key}", |_: CacheKey| path::<BuildCache>(()))
    }
}
