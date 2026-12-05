//! The root that lists the host's secrets to any actor and changes them for its listed native admins alone (ADR-0067,
//! §3).

mod jobs;
mod mail;
#[cfg(test)]
mod tests;

pub use mail::{
    DeleteSecret, DescribeSecret, ListSecrets, PutSecret, SecretDeleted, SecretDescribed, SecretWritten, SecretsListed,
    UpdateSecretPolicy,
};

use crate::SecretError;
use aethereal_actor::{Actor, Answered, Checks, ErasedActorRef, Fault, Guard, Later, Sender, Turn, actor};
use aethereal_data::{KindId, Plain};
use jobs::{DeleteJob, Deleting, DescribeJob, Describing, ListJob, Listing, PutJob, UpdatePolicyJob, Writing};

/// What [`Secrets`] is made from: the native actor types whose actors may change secrets.
///
/// A host program lists its compiled-in admin actors in code, `SecretsConfig::default().with_admin::<Settings>()`,
/// and never as ids kept in its settings: a type's id is a hash of its name and its state's layout (ADR-0006), so one
/// kept would name nothing once the type changed. The default lists none, so no actor changes a secret over mail.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.secrets.config")]
pub struct SecretsConfig {
    /// The native actor types [`SecretAdmin`] admits to [`PutSecret`], [`UpdateSecretPolicy`], and [`DeleteSecret`].
    pub admins: Vec<KindId>,
}

impl SecretsConfig {
    /// These admins, and the native actor type `A`.
    #[must_use]
    pub fn with_admin<A: Actor>(mut self) -> Self {
        self.admins.push(KindId::of::<A>());

        self
    }
}

/// The secrets root, at its typed path, `path::<Secrets>(())` (ADR-0067, §3): any actor asks it [`ListSecrets`] and
/// [`DescribeSecret`], and is answered what is known of secrets without their bytes; an actor of a native type its
/// config lists asks it [`PutSecret`], [`UpdateSecretPolicy`], and [`DeleteSecret`]. No mail asks it for a secret's
/// bytes: a capability that sends one on borrows it from the host's [`SecretStore`](crate::SecretStore) in a job of its
/// own.
///
/// Each request is a job on `Io` that calls the host's store, answered as the job is; a host that serves no store
/// answers every one [`SecretError::Unavailable`](crate::SecretError::Unavailable). It keeps the types of its admins
/// alone, and no secret.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.secrets")]
pub struct Secrets {
    admins: Vec<KindId>,
}

impl Secrets {
    /// Whether `sender` is an actor of a native type it lists as an admin: never a guest, even one whose type claims a
    /// listed id, nor the outside, nor the engine.
    fn admits(&self, sender: &Sender<'_>) -> bool {
        self.admins.iter().any(|&admin| sender.is_native_actor(admin))
    }
}

/// Who may change secrets: an actor of a native type [`SecretsConfig::admins`] lists (ADR-0058, ADR-0067). Mail from
/// anyone else is refused, logged, and dropped unhandled, a request answered
/// [`Unanswered::Unreadable`](aethereal_actor::Unanswered::Unreadable); a refused [`PutSecret`]'s input is dropped
/// with it, and its bytes wiped.
pub struct SecretAdmin;

impl Guard<Secrets> for SecretAdmin {
    type Sent = ErasedActorRef;
}

impl<K> Checks<Secrets, K> for SecretAdmin {
    fn admits(secrets: &Secrets, _: &K, sender: &Sender<'_>) -> Option<ErasedActorRef> {
        secrets.admits(sender).then(|| sender.reference())
    }
}

#[actor]
impl Secrets {
    fn begin(config: SecretsConfig) -> Result<Self, Fault> {
        Ok(Self { admins: config.admins })
    }

    #[request]
    fn list(&mut self, ListSecrets: ListSecrets, turn: &mut Turn<'_, Self>) -> Result<Later<SecretsListed>, Fault> {
        let (held, later) = turn.hold();
        turn.run(&ListJob, &Listing { held })?;

        Ok(later)
    }

    #[request]
    fn describe(
        &mut self,
        DescribeSecret { name }: DescribeSecret,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Later<SecretDescribed>, Fault> {
        let (held, later) = turn.hold();
        turn.run(&DescribeJob { name }, &Describing { held })?;

        Ok(later)
    }

    #[request]
    fn put(
        &mut self,
        PutSecret { name, input, policy, retention }: PutSecret,
        turn: &mut Turn<'_, Self, SecretAdmin>,
    ) -> Result<Later<SecretWritten>, Fault> {
        // The input passes through the root's hands to the job's, and is never opened here.
        let input = turn.take(input)?;
        let input = turn.give(input)?;
        let (held, later) = turn.hold();
        turn.run(&PutJob { name, input, policy, retention }, &Writing { held })?;

        Ok(later)
    }

    #[request]
    fn update_policy(
        &mut self,
        UpdateSecretPolicy { name, policy }: UpdateSecretPolicy,
        turn: &mut Turn<'_, Self, SecretAdmin>,
    ) -> Result<Later<SecretWritten>, Fault> {
        let (held, later) = turn.hold();
        turn.run(&UpdatePolicyJob { name, policy }, &Writing { held })?;

        Ok(later)
    }

    #[request]
    fn delete(
        &mut self,
        DeleteSecret { name }: DeleteSecret,
        turn: &mut Turn<'_, Self, SecretAdmin>,
    ) -> Result<Later<SecretDeleted>, Fault> {
        let (held, later) = turn.hold();
        turn.run(&DeleteJob { name }, &Deleting { held })?;

        Ok(later)
    }

    /// A job that faulted, or whose host lost it, failed in the store's storage as far as its asker can tell.
    #[answer]
    fn listed(
        &mut self,
        (answered, Listing { held }): (Answered<SecretsListed>, Listing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let listed = match answered {
            Answered::Yes(listed) => listed,
            Answered::No(_) => SecretsListed(Err(SecretError::Io)),
        };
        turn.answer(held, &listed)?;

        Ok(())
    }

    #[answer]
    fn described(
        &mut self,
        (answered, Describing { held }): (Answered<SecretDescribed>, Describing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let described = match answered {
            Answered::Yes(described) => described,
            Answered::No(_) => SecretDescribed(Err(SecretError::Io)),
        };
        turn.answer(held, &described)?;

        Ok(())
    }

    #[answer]
    fn written(
        &mut self,
        (answered, Writing { held }): (Answered<SecretWritten>, Writing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let written = match answered {
            Answered::Yes(written) => written,
            Answered::No(_) => SecretWritten(Err(SecretError::Io)),
        };
        turn.answer(held, &written)?;

        Ok(())
    }

    #[answer]
    fn deleted(
        &mut self,
        (answered, Deleting { held }): (Answered<SecretDeleted>, Deleting),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let deleted = match answered {
            Answered::Yes(deleted) => deleted,
            Answered::No(_) => SecretDeleted(Err(SecretError::Io)),
        };
        turn.answer(held, &deleted)?;

        Ok(())
    }
}
