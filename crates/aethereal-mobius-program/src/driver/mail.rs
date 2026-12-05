//! What an actor asks the driver, and what it is answered (ADR-0064, §6).
//!
//! Every kind here crosses actor mail: bytes travel as a blob, [`Bytes`], short text as a [`Str`], and text of any
//! length as a [`Utf8`] (ADR-0042, ADR-0062).

use crate::{FaultReason, ProgramRef};
use aethereal_actor::{Bytes, ProtocolRef, Utf8, protocol};
use aethereal_data::{Bound, KindId, Plain, Str};
use aethereal_mobius_journal::{Blob, Cause, ErasedRef, Ref, Seq};

/// Run `program` on `input`: asked of [`Driver`](crate::Driver), which appends the [`Requested`](crate::Requested)
/// entry, caused by `cause`, and answers a [`Called`] once the entry that ends it commits.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.mobius.program.call")]
pub struct Call {
    /// The program to run.
    pub program: ProgramRef,
    /// The artifact it runs on.
    pub input: ErasedRef,
    /// What caused the request.
    pub cause: Cause,
}

/// How a [`Call`] ended: as the terminal entry of its request, committed at `seq`.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "aether.mobius.program.called")]
pub enum Called {
    /// The program ran, and made `result`.
    Transition {
        /// The position of the [`Transition`](crate::Transition).
        seq: Seq,
        /// The artifact it made.
        result: ErasedRef,
    },
    /// An earlier run's result, at the transition `of`, answered it.
    Memoized {
        /// The position of the [`Memoized`](crate::Memoized).
        seq: Seq,
        /// The result reused.
        result: ErasedRef,
        /// The position of the transition that made it.
        of: Seq,
    },
    /// The run failed.
    Fault {
        /// The position of the [`Fault`](crate::Fault).
        seq: Seq,
        /// Why.
        reason: FaultReason,
        /// What failed, as text in a blob, which crosses mail at any length: the detail its fault entry keeps.
        detail: Utf8,
    },
    /// The request was not appended: the journal refused it, or the driver is stopping.
    Unavailable,
}

/// What the bundle `bundle` declares: asked of [`Driver`](crate::Driver), and answered a [`BundleDescribed`], read from
/// its `aethereal.mobius.programs` section without running it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.mobius.program.describe_bundle")]
pub struct DescribeBundle {
    /// The bundle's `.wasm` bytes.
    pub bundle: Ref<Blob>,
}

/// What became of a [`DescribeBundle`].
#[derive(Bound)]
#[kind(name = "aether.mobius.program.bundle_described")]
pub enum BundleDescribed {
    /// The bundle's [`BundleManifest`](crate::BundleManifest), packed as plain data.
    Found {
        /// The manifest's plain bytes.
        manifest: Bytes,
    },
    /// The journal keeps no blob of that digest.
    Missing,
    /// The blob is not a program module, or its manifest does not read.
    Invalid {
        /// Why.
        detail: Str,
    },
    /// The journal could not read it.
    Failed,
}

/// What a capability's handler speaks: each [`HandleEffect`] the driver relays to it, asked of it and answered with
/// [`EffectHandled`] (ADR-0064, §7).
#[protocol(HandleEffect(answers = EffectHandled))]
pub struct EffectHandler;

/// Serve every effect a sampled run asks for of the request kind `kind_id` with `handler`: told to
/// [`Driver`](crate::Driver), which watches the handler and forgets it once it ends. A later registration of the kind
/// takes the place of an earlier one; the driver's own clock's kinds are its own, and are not taken.
#[derive(Debug, Clone, Copy, Bound)]
#[kind(name = "aether.mobius.program.register_capability")]
pub struct RegisterCapability {
    /// The id of the request kind it serves.
    pub kind_id: KindId,
    /// The actor that serves it.
    pub handler: ProtocolRef<EffectHandler>,
}

/// An effect a sampled run asks for, relayed to the handler registered for its kind: the run is held suspended until
/// the handler answers.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "aether.mobius.program.handle_effect")]
pub struct HandleEffect {
    /// The [`EffectCall`](crate::EffectCall), packed as plain data: its request's kind and plain bytes.
    pub call: Bytes,
}

/// How a handler answered a [`HandleEffect`].
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "aether.mobius.program.effect_handled")]
pub enum EffectHandled {
    /// It served the effect: the run is resumed with this reply.
    Replied {
        /// The [`EffectResult`](crate::EffectResult), packed as plain data: its reply's kind and plain bytes.
        reply: Bytes,
    },
    /// It refuses the effect to the run, which fails as a [`DisallowedEffect`](FaultReason::DisallowedEffect).
    Denied {
        /// Why, for the run's fault.
        detail: Utf8,
    },
    /// It could not serve the effect, which fails the run.
    Failed {
        /// What failed, for the run's fault.
        detail: Utf8,
    },
}
