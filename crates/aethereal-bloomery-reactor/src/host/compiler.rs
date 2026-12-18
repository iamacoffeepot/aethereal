//! Compiling a bundle once, on a compiler of its own apart from the steps: a view's on a [`ViewBundleCompiler`] beneath
//! its runner, into a shareable [`ViewBundleCode`] resource, and a reactor's on a [`ReactorBundleCompiler`] beneath the
//! root, into a shareable [`ReactorBundleCode`] resource (ADR-0065, §6, ADR-0072). All view opening, folding,
//! querying, and reaction steps execute directly on actor worker threads.

use super::cut;
use super::executor::{ReactorBundleCode, ReactorCompiler, ViewBundleCode, ViewCompiler};
use super::root::Unput;
use super::runner::ViewRunner;
use crate::reactors::Reactors;
use crate::{ReactorFaultReason, ViewFaultReason};
use aethereal_actor::{Beginning, BlockingTurn, Bytes, Fault, Given, Handle, actor};
use aethereal_data::{Bound, Digest, Str};

/// Asks a view bundle's compiler to compile `bundle_wasm`, whose digest is `bundle_digest`, once.
#[derive(Bound)]
#[kind(name = "bloomery.reactor.compile_view_bundle")]
pub struct CompileViewBundle {
    pub bundle_digest: Digest,
    pub bundle_wasm: Bytes,
    /// The most bytes of a fault's detail the compiler answers with: a longer one is cut on a character's boundary.
    pub most_fault_detail_bytes: u32,
}

/// What compiling a view bundle came to, as mail carries it.
#[derive(Bound)]
#[kind(name = "bloomery.reactor.view_bundle_compiled")]
pub enum ViewBundleCompiled {
    /// The compiled bundle, ready to open views on their runner's worker thread.
    Ready { code: Given<ViewBundleCode> },
    /// The bundle did not compile: its detail's UTF-8 bytes, cut to its bound.
    Fault { reason: ViewFaultReason, detail: Bytes },
}

/// Asks a reactor bundle's compiler to compile `bundle_wasm`, whose digest is `bundle_digest`, once.
#[derive(Bound)]
#[kind(name = "bloomery.reactor.compile_reactor_bundle")]
pub struct CompileReactorBundle {
    pub bundle_digest: Digest,
    pub bundle_wasm: Bytes,
    pub most_fault_detail_bytes: u32,
}

/// What compiling a reactor bundle came to, as mail carries it.
#[derive(Bound)]
#[kind(name = "bloomery.reactor.reactor_bundle_compiled")]
pub enum ReactorBundleCompiled {
    /// The compiled bundle, shareable across every reaction of this bundle.
    Ready { code: Given<ReactorBundleCode> },
    /// The bundle did not compile: its detail's UTF-8 bytes, cut to its bound.
    Fault { reason: ReactorFaultReason, detail: Bytes },
}

/// What a view bundle's compiler is made from: its share of the host's view executor.
#[derive(Bound)]
#[kind(name = "bloomery.reactor.view_bundle_compiler_config")]
pub struct ViewBundleCompilerConfig {
    pub compiler: Given<ViewCompiler>,
}

/// A compiler of one view bundle: a blocking child of the view's runner, keyed by the number the runner gave it, that
/// compiles apart from the steps, answers, and closes (ADR-0065, ADR-0072).
#[derive(Bound)]
#[kind(name = "bloomery.reactor.view_bundle_compiler")]
pub struct ViewBundleCompiler {
    compiler: Handle<ViewCompiler>,
}

#[actor(blocking, parent = ViewRunner, key = u64)]
impl ViewBundleCompiler {
    fn begin(config: ViewBundleCompilerConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Ok(Self { compiler: turn.take(config.compiler)? })
    }

    /// Compiles the bundle, keeps what it compiled, and gives it back with its answer: a bundle that does not compile
    /// is answered with its detail, cut to its bound.
    #[request]
    fn compile_view_bundle(
        &mut self,
        compile: CompileViewBundle,
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<ViewBundleCompiled, Fault> {
        turn.close();
        let compiled = turn.resource(&self.compiler)?.compile(compile.bundle_digest, turn.read(&compile.bundle_wasm));
        let detail = match compiled {
            Ok(code) => {
                let kept = turn.keep(code)?;
                return Ok(ViewBundleCompiled::Ready { code: turn.give(kept)? });
            }
            Err(detail) => put_detail(detail, compile.most_fault_detail_bytes, turn)?,
        };

        Ok(ViewBundleCompiled::Fault { reason: ViewFaultReason::BundleInvalid, detail })
    }
}

/// What a reactor bundle's compiler is made from: its share of the host's reactor executor.
#[derive(Bound)]
#[kind(name = "bloomery.reactor.reactor_bundle_compiler_config")]
pub struct ReactorBundleCompilerConfig {
    pub compiler: Given<ReactorCompiler>,
}

/// A compiler of one reactor bundle: a blocking child of the reactors' root, keyed by the number the root gave it, that
/// compiles apart from the steps, answers, and closes (ADR-0065, ADR-0072).
#[derive(Bound)]
#[kind(name = "bloomery.reactor.reactor_bundle_compiler")]
pub struct ReactorBundleCompiler {
    compiler: Handle<ReactorCompiler>,
}

#[actor(blocking, parent = Reactors, key = u64)]
impl ReactorBundleCompiler {
    fn begin(config: ReactorBundleCompilerConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Ok(Self { compiler: turn.take(config.compiler)? })
    }

    /// Compiles the bundle, keeps what it compiled, and gives it back with its answer: a bundle that does not compile
    /// is answered with its detail, cut to its bound.
    #[request]
    fn compile_reactor_bundle(
        &mut self,
        compile: CompileReactorBundle,
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<ReactorBundleCompiled, Fault> {
        turn.close();
        let compiled = turn.resource(&self.compiler)?.compile(compile.bundle_digest, turn.read(&compile.bundle_wasm));
        let detail = match compiled {
            Ok(code) => {
                let kept = turn.keep(code)?;
                return Ok(ReactorBundleCompiled::Ready { code: turn.give(kept)? });
            }
            Err(detail) => put_detail(detail, compile.most_fault_detail_bytes, turn)?,
        };

        Ok(ReactorBundleCompiled::Fault { reason: ReactorFaultReason::BundleInvalid, detail })
    }
}

/// `detail` cut to `most_bytes` on a character's boundary and put: the compiler fails as [`Unput`] when it does not
/// fit the engine's budget for blobs.
fn put_detail<A>(detail: Str, most_bytes: u32, turn: &mut BlockingTurn<'_, A>) -> Result<Bytes, Fault> {
    let detail = cut(detail, usize::try_from(most_bytes).unwrap_or(usize::MAX));
    let Ok(detail) = turn.put(detail.as_bytes()) else {
        return Err(Fault::new(&Unput)?);
    };

    Ok(detail)
}
