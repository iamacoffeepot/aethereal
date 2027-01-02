//! The mounts registered with the file capability, and the actor each request of one is asked of (ADR-0032).

use crate::{
    EntriesListed, FileMount, FileRemoved, FileWritten, FilesListed, Mount, MountCapabilities, MountInfo,
    MountRegistered, MountResolved, MountUnregistered, RegisterMount, ResolveMount, StagedOpened, UsageStat,
};
use aethereal_actor::{ErasedActorRef, ProtocolRef};
use aethereal_data::{Bound, Json, KindKey, text};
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

    /// The mount `resolve` names, by its kind's name and its target as JSON, with what it allows.
    pub fn resolve(&self, resolve: ResolveMount) -> MountResolved {
        let ResolveMount { kind, params } = resolve;
        let named = self.registered.values().find(|registered| registered.info.name == kind);
        let Some(RegisteredMount { info, .. }) = named else {
            let available = self.infos().into_iter().map(|info| info.name).collect();
            return MountResolved::UnknownMount { kind, available };
        };
        let params = if params.as_str() == "null" {
            Json::empty_object()
        } else {
            params
        };

        match info.mount(&params) {
            Ok(mount) => MountResolved::Resolved { mount, capabilities: info.capabilities },
            Err(error) => MountResolved::InvalidParams(text!("{error}")),
        }
    }

    /// The actor that reads the files of `mount`, which every mount served allows.
    pub fn reads(&self, mount: &Mount) -> Result<ProtocolRef<FileMount>, Refused> {
        self.allowing(mount, |_| true)
    }

    /// The actor that changes the files of `mount`.
    pub fn changes(&self, mount: &Mount) -> Result<ProtocolRef<FileMount>, Refused> {
        self.allowing(mount, |capabilities| capabilities.writable)
    }

    /// The actor that lists the paths of `mount`.
    pub fn lists(&self, mount: &Mount) -> Result<ProtocolRef<FileMount>, Refused> {
        self.allowing(mount, |capabilities| capabilities.listable)
    }

    /// The actor that lists the entries of `mount`.
    pub fn lists_entries(&self, mount: &Mount) -> Result<ProtocolRef<FileMount>, Refused> {
        self.allowing(mount, |capabilities| capabilities.list_entries)
    }

    /// The actor registered for the kind of `mount`, when what the kind allows is `enough`.
    fn allowing(
        &self,
        mount: &Mount,
        enough: impl FnOnce(MountCapabilities) -> bool,
    ) -> Result<ProtocolRef<FileMount>, Refused> {
        let registered = self.registered.get(&mount.kind()).ok_or(Refused::Unserved)?;
        if !enough(registered.info.capabilities) {
            return Err(Refused::NotAllowed);
        }

        Ok(registered.handler)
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

impl From<Refused> for UsageStat {
    fn from(refused: Refused) -> Self {
        match refused {
            Refused::NotAllowed => Self::NotListed,
            Refused::Unserved => Self::Unavailable,
        }
    }
}
