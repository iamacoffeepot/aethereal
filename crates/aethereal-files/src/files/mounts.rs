//! The mounts registered with the file capability, and what each request of one is done through (ADR-0032).

use crate::backing::Backing;
use crate::{
    EntriesListed, FileMount, FileRemoved, FileWritten, FilesListed, Mount, MountCapabilities, MountInfo,
    MountRegistered, MountUnregistered, RegisterMount, StagedOpened,
};
use aethereal_actor::{ErasedActorRef, ProtocolRef};
use aethereal_data::{Bound, KindKey};
use std::collections::BTreeMap;

/// A kind of mount registered: what it is, and the actor that serves it.
#[derive(Bound)]
struct RegisteredMount {
    info: MountInfo,
    handler: ProtocolRef<FileMount>,
}

/// The kinds of mount registered, each by its key.
#[derive(Default, Bound)]
pub struct Mounts {
    registered: BTreeMap<KindKey, RegisteredMount>,
}

impl Mounts {
    /// Registers what `register` says, unless its kind is registered already.
    pub fn register(&mut self, register: RegisterMount) -> MountRegistered {
        let RegisterMount { kind, name, schema, capabilities, handler } = register;
        if self.registered.contains_key(&kind) {
            return MountRegistered::AlreadyRegistered;
        }
        let info = MountInfo { kind, name, schema, capabilities };
        self.registered.insert(kind, RegisteredMount { info, handler });

        MountRegistered::Registered
    }

    /// Forgets the kind `kind`, when `handler` serves it.
    pub fn unregister(&mut self, kind: KindKey, handler: ProtocolRef<FileMount>) -> MountUnregistered {
        let Some(registered) = self.registered.get(&kind) else {
            return MountUnregistered::NotRegistered;
        };
        if registered.handler != handler {
            return MountUnregistered::NotOwner;
        }
        self.registered.remove(&kind);

        MountUnregistered::Unregistered
    }

    /// Forgets every kind `actor`, which has ended, served, and answers with them.
    pub fn ended(&mut self, actor: ErasedActorRef) -> Vec<KindKey> {
        let gone: Vec<KindKey> = self
            .registered
            .iter()
            .filter(|(_, registered)| registered.handler.erase() == actor)
            .map(|(kind, _)| *kind)
            .collect();
        for kind in &gone {
            self.registered.remove(kind);
        }

        gone
    }

    /// Each kind registered, in the order of their names.
    pub fn infos(&self) -> Vec<MountInfo> {
        let mut infos: Vec<MountInfo> = self.registered.values().map(|registered| registered.info.clone()).collect();
        infos.sort_by(|first, second| first.name.cmp(&second.name));

        infos
    }

    /// What reads the files of `mount`, which every mount served allows.
    pub fn reads(&self, mount: &Mount) -> Result<Backing, Refused> {
        self.allowing(mount, |_| true)
    }

    /// What changes the files of `mount`.
    pub fn changes(&self, mount: &Mount) -> Result<Backing, Refused> {
        self.allowing(mount, |capabilities| capabilities.writable)
    }

    /// What lists the paths of `mount`.
    pub fn lists(&self, mount: &Mount) -> Result<Backing, Refused> {
        self.allowing(mount, |capabilities| capabilities.listable)
    }

    /// What lists the entries of `mount`.
    pub fn lists_entries(&self, mount: &Mount) -> Result<Backing, Refused> {
        self.allowing(mount, |capabilities| capabilities.list_entries)
    }

    /// What serves `mount`, when what it allows is `enough`.
    fn allowing(&self, mount: &Mount, enough: impl FnOnce(MountCapabilities) -> bool) -> Result<Backing, Refused> {
        let (backing, capabilities) = self.serving(mount).ok_or(Refused::Unserved)?;
        if !enough(capabilities) {
            return Err(Refused::NotAllowed);
        }

        Ok(backing)
    }

    /// What serves `mount`, and what it allows: the actor registered for its kind first, then the `Storage` served for
    /// a namespace, and none for any other.
    fn serving(&self, mount: &Mount) -> Option<(Backing, MountCapabilities)> {
        if let Some(registered) = self.registered.get(&mount.kind()) {
            return Some((Backing::Mounted(registered.handler), registered.info.capabilities));
        }

        mount.as_namespace().map(|namespace| (Backing::Stored(namespace), MountCapabilities::of(namespace)))
    }
}

/// Why a request of a mount is answered with nothing asked of what would serve it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// The mount does not allow it.
    NotAllowed,
    /// Nothing serves the mount.
    Unserved,
}

impl From<Refused> for FileWritten {
    fn from(refused: Refused) -> Self {
        match refused {
            Refused::NotAllowed => Self::ReadOnly,
            Refused::Unserved => Self::Unavailable,
        }
    }
}

impl From<Refused> for FileRemoved {
    fn from(refused: Refused) -> Self {
        match refused {
            Refused::NotAllowed => Self::ReadOnly,
            Refused::Unserved => Self::Unavailable,
        }
    }
}

impl From<Refused> for StagedOpened {
    fn from(refused: Refused) -> Self {
        match refused {
            Refused::NotAllowed => Self::ReadOnly,
            Refused::Unserved => Self::Unavailable,
        }
    }
}

impl From<Refused> for FilesListed {
    fn from(refused: Refused) -> Self {
        match refused {
            Refused::NotAllowed => Self::NotListed,
            Refused::Unserved => Self::Unavailable,
        }
    }
}

impl From<Refused> for EntriesListed {
    fn from(refused: Refused) -> Self {
        match refused {
            Refused::NotAllowed => Self::NotListed,
            Refused::Unserved => Self::Unavailable,
        }
    }
}
