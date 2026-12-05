//! The jobs only [`Secrets`](crate::Secrets) makes: each a call of the host's store, run on `Io` as the store may wait
//! on a disk or decrypt (ADR-0018, ADR-0067). Each holds the request it answers, in what the root keeps for it.

use crate::{
    SecretDeleted, SecretDescribed, SecretError, SecretInput, SecretName, SecretPolicy, SecretRetention, SecretStore,
    SecretWritten, SecretsListed,
};
use aethereal_actor::{Fault, Given, Held, Job, Runner, Running};
use aethereal_data::{Bound, Plain};

/// Lists what the store knows of every secret.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.secrets.list_job")]
pub struct ListJob;

/// Describes the secret `name`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.secrets.describe_job")]
pub struct DescribeJob {
    pub name: SecretName,
}

/// Keeps the bytes `input` gives as the secret `name`.
#[derive(Debug, Bound)]
#[kind(name = "aether.secrets.put_job")]
pub struct PutJob {
    pub name: SecretName,
    pub input: Given<SecretInput>,
    pub policy: SecretPolicy,
    pub retention: SecretRetention,
}

/// Governs the secret `name` by `policy`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.secrets.update_policy_job")]
pub struct UpdatePolicyJob {
    pub name: SecretName,
    pub policy: SecretPolicy,
}

/// Forgets the secret `name`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.secrets.delete_job")]
pub struct DeleteJob {
    pub name: SecretName,
}

/// What the root keeps for a list it runs: the request it answers.
#[derive(Debug, Bound)]
#[kind(name = "aether.secrets.listing")]
pub struct Listing {
    pub held: Held<SecretsListed>,
}

/// What the root keeps for a description it runs: the request it answers.
#[derive(Debug, Bound)]
#[kind(name = "aether.secrets.describing")]
pub struct Describing {
    pub held: Held<SecretDescribed>,
}

/// What the root keeps for a put or a policy update it runs: the request it answers.
#[derive(Debug, Bound)]
#[kind(name = "aether.secrets.writing")]
pub struct Writing {
    pub held: Held<SecretWritten>,
}

/// What the root keeps for a delete it runs: the request it answers.
#[derive(Debug, Bound)]
#[kind(name = "aether.secrets.deleting")]
pub struct Deleting {
    pub held: Held<SecretDeleted>,
}

impl Job for ListJob {
    const RUNNER: Runner = Runner::Io;
    type Done = SecretsListed;

    async fn run(self, job: &mut Running) -> Result<SecretsListed, Fault> {
        let listed = job.service::<dyn SecretStore>().map_or(Err(SecretError::Unavailable), SecretStore::list);

        Ok(SecretsListed(listed))
    }
}

impl Job for DescribeJob {
    const RUNNER: Runner = Runner::Io;
    type Done = SecretDescribed;

    async fn run(self, job: &mut Running) -> Result<SecretDescribed, Fault> {
        let described =
            job.service::<dyn SecretStore>().map_or(Err(SecretError::Unavailable), |store| store.describe(&self.name));

        Ok(SecretDescribed(described))
    }
}

impl Job for PutJob {
    const RUNNER: Runner = Runner::Io;
    type Done = SecretWritten;

    async fn run(self, job: &mut Running) -> Result<SecretWritten, Fault> {
        // Taken first, so an input with no store to keep it is dropped, and wiped, here rather than left to the job.
        let input = job.take(self.input)?;
        let Some(store) = job.service::<dyn SecretStore>() else {
            return Ok(SecretWritten(Err(SecretError::Unavailable)));
        };

        Ok(SecretWritten(store.put(self.name, input, self.policy, self.retention)))
    }
}

impl Job for UpdatePolicyJob {
    const RUNNER: Runner = Runner::Io;
    type Done = SecretWritten;

    async fn run(self, job: &mut Running) -> Result<SecretWritten, Fault> {
        let Some(store) = job.service::<dyn SecretStore>() else {
            return Ok(SecretWritten(Err(SecretError::Unavailable)));
        };

        Ok(SecretWritten(store.update_policy(&self.name, self.policy)))
    }
}

impl Job for DeleteJob {
    const RUNNER: Runner = Runner::Io;
    type Done = SecretDeleted;

    async fn run(self, job: &mut Running) -> Result<SecretDeleted, Fault> {
        let deleted =
            job.service::<dyn SecretStore>().map_or(Err(SecretError::Unavailable), |store| store.delete(&self.name));

        Ok(SecretDeleted(deleted))
    }
}
