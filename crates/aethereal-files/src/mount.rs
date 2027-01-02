//! What names a set of files the file capability serves, and what a mount says of itself (ADR-0032).

use aethereal_data::{
    Bare, Boundary, Budget, Decode, DecodeError, Element, Encode, EncodeError, FilePath, Json, JsonError, Key, Kind,
    KindKey, KindName, Plain, Reader, Schema, SchemaNodes, Shape, Writer, from_bytes, from_json, to_bytes,
};
use std::error::Error;
use std::fmt;

/// The most bytes reading a mount's target from JSON may take. A target is a name of a few bytes.
pub const MOUNT_PARAMS_BYTES: usize = 64 * 1024;

/// A set of files: the kind that names what serves it, and the target within that, a value of the kind as its plain
/// bytes (ADR-0032). `Bucket { name: "a" }` and `Bucket { name: "b" }` are two mounts of one kind, which one actor
/// serves, and a file at one path in each is two files.
///
/// Two mounts of one kind and target are equal, as a value has one encoding.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Plain)]
pub struct Mount {
    kind: KindKey,
    target: Target,
}

impl Key for Mount {}

/// The target of a [`Mount`], a value of its kind as its plain bytes.
///
/// A byte vector does not cross between actors, where a file's bytes are a blob (ADR-0042). This one does, in the mail
/// that names it, by a codec of its own: a target is a name of a few bytes, which a file's changes are keyed and ordered
/// by, and a blob is neither plain data nor compared by what it holds.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Target(Vec<u8>);

impl Schema for Target {
    const SHAPE: Shape = <Vec<u8>>::SHAPE;
}

impl<B: Boundary> Encode<B> for Target {
    fn encode(&self, out: &mut Writer<'_, B>) -> Result<(), EncodeError> {
        let count = self.0.len();
        u32::try_from(count).map_err(|_| EncodeError::CountOverflow { count })?.encode(out)?;

        out.bytes().extend_from_slice(&self.0);

        Ok(())
    }
}

impl<B: Boundary> Decode<B> for Target {
    fn decode(input: &mut Reader<'_, B>) -> Result<Self, DecodeError> {
        // Read as the byte vector it is at `Bare`, within the same budget, and `input` moved past it.
        let unread = *input.input();
        let mut bare = Reader::<Bare>::new(unread, input.budget(), ());
        let bytes = Vec::decode(&mut bare)?;
        let read = unread.len() - bare.input().len();
        *input.input() = &unread[read..];

        Ok(Self(bytes))
    }
}

impl Plain for Target {}

impl<B: Boundary> Element<B> for Target {}

impl Mount {
    /// The mount `target` names.
    ///
    /// # Errors
    ///
    /// Why `target` could not be written.
    pub fn of<T: Plain + Kind>(target: &T) -> Result<Self, EncodeError> {
        Ok(Self { kind: T::KEY, target: Target(to_bytes(target)?) })
    }

    /// The mount of the kind `T`, which has no fields, so its target is written as no bytes. One of a kind that has
    /// fields does not decode.
    #[must_use]
    pub const fn unit<T: Kind>() -> Self {
        Self { kind: T::KEY, target: Target(Vec::new()) }
    }

    /// The files the program ships with, [`Assets`].
    #[must_use]
    pub const fn assets() -> Self {
        Self::unit::<Assets>()
    }

    /// What the program saves, [`Save`].
    #[must_use]
    pub const fn save() -> Self {
        Self::unit::<Save>()
    }

    /// The guest modules the program runs, [`Code`].
    #[must_use]
    pub const fn code() -> Self {
        Self::unit::<Code>()
    }

    /// What the program caches, [`Cache`].
    #[must_use]
    pub const fn cache() -> Self {
        Self::unit::<Cache>()
    }

    /// The key of its kind, which the actor that serves it is registered under.
    #[must_use]
    pub const fn kind(&self) -> KindKey {
        self.kind
    }

    /// Its target as a `T`, allocating within `budget`.
    ///
    /// # Errors
    ///
    /// [`MountDecodeError::OtherKind`] when it is a mount of another kind, and [`MountDecodeError::Decode`] when its
    /// target does not read as a `T` in full.
    pub fn decode<T: Plain + Kind>(&self, budget: &mut Budget) -> Result<T, MountDecodeError> {
        if self.kind != T::KEY {
            return Err(MountDecodeError::OtherKind { wanted: T::KEY, found: self.kind });
        }

        from_bytes(&self.target.0, budget).map_err(MountDecodeError::Decode)
    }
}

/// Why a [`Mount`]'s target was not read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MountDecodeError {
    /// The mount is of another kind.
    OtherKind {
        /// The kind it was read as.
        wanted: KindKey,
        /// The kind it is.
        found: KindKey,
    },
    /// The target does not read as its kind in full.
    Decode(DecodeError),
}

impl fmt::Display for MountDecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OtherKind { wanted, found } => write!(f, "the mount is of the kind {found:?}, not {wanted:?}"),
            Self::Decode(error) => write!(f, "the mount's target does not read: {error}"),
        }
    }
}

impl Error for MountDecodeError {}

/// The files the program ships with: read, never written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.assets")]
pub struct Assets;

/// What the program saves: read and written (ADR-0039).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.save")]
pub struct Save;

/// The guest modules the program runs: read and listed, never written (ADR-0054).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.code")]
pub struct Code;

impl Code {
    /// Of `paths`, files found in the mount, the ones its listing holds, sorted and each once: its modules, the files
    /// directly in it whose names end in `.wasm`, in lower case. Every host lists through it, so each lists the same files.
    #[must_use]
    pub fn modules(paths: impl IntoIterator<Item = FilePath>) -> Vec<FilePath> {
        let mut modules: Vec<FilePath> = paths.into_iter().filter(Self::is_module).collect();
        modules.sort();
        modules.dedup();

        modules
    }

    /// Whether the file at `path` is one of its modules.
    fn is_module(path: &FilePath) -> bool {
        let is_direct = !path.as_str().contains('/');
        // The ending is matched as builds write it, in lower case, so every host lists the same modules whether or not
        // its file system ignores case.
        let is_wasm = matches!(path.as_str().rsplit_once('.'), Some((_, "wasm")));

        is_direct && is_wasm
    }
}

/// What the program caches: read and written, apart from what it saves (ADR-0032).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.cache")]
pub struct Cache;

/// What may be asked of a mount's files beyond reading and stating them, which every mount allows.
/// [`Files`](crate::Files) refuses the rest in the turn that asks, and hands the mount's actor none of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.mount_capabilities")]
pub struct MountCapabilities {
    /// Its files are written, whole, appended to, or staged, and removed.
    pub writable: bool,
    /// The paths of its files are listed, by a [`ListFiles`](crate::ListFiles).
    pub listable: bool,
    /// Its files are listed beneath a prefix, each with its size and when it was last written, by a
    /// [`ListEntries`](crate::ListEntries), and measured in aggregate by a [`StatUsage`](crate::StatUsage).
    pub list_entries: bool,
}

impl MountCapabilities {
    /// Its files are read and stated, and nothing more: what [`Assets`] allows.
    pub const READ_ONLY: Self = Self { writable: false, listable: false, list_entries: false };

    /// The paths of its files are listed too: what [`Code`] allows, so the program's modules can be found.
    pub const LISTED: Self = Self { writable: false, listable: true, list_entries: false };

    /// Its files are written and removed, and listed as entries: what [`Save`] and [`Cache`] allow.
    pub const WRITTEN: Self = Self { writable: true, listable: false, list_entries: true };

    /// What a host allows of `mount`, one of the four it serves: only reading, for any other.
    #[must_use]
    pub fn of(mount: &Mount) -> Self {
        if *mount == Mount::code() {
            return Self::LISTED;
        }
        if *mount == Mount::save() || *mount == Mount::cache() {
            return Self::WRITTEN;
        }

        Self::READ_ONLY
    }
}

/// A kind of mount: what names it, what its targets are, and what it allows.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.mount_info")]
pub struct MountInfo {
    /// The key of the kind, which a [`Mount`] of it carries.
    pub kind: KindKey,
    /// The kind's name.
    pub name: KindName,
    /// The schema of a target of the kind.
    pub schema: SchemaNodes,
    /// What it allows.
    pub capabilities: MountCapabilities,
}

impl MountInfo {
    /// The mounts of the kind `T`, which allow `capabilities`.
    #[must_use]
    pub fn of<T: Kind>(capabilities: MountCapabilities) -> Self {
        Self { kind: T::KEY, name: T::NAME, schema: SchemaNodes::of(&T::SHAPE), capabilities }
    }

    /// The mount of the kind whose target `params` states, by the kind's schema.
    ///
    /// # Errors
    ///
    /// Why `params` is no value of the schema, or that it takes more than [`MOUNT_PARAMS_BYTES`] to read.
    pub fn mount(&self, params: &Json) -> Result<Mount, JsonError> {
        let target = from_json(&self.schema, params.as_str(), &mut Budget::new(MOUNT_PARAMS_BYTES))?;

        Ok(Mount { kind: self.kind, target: Target(target) })
    }
}

#[cfg(test)]
mod tests {
    use super::{Cache, Code, Mount, MountCapabilities, MountDecodeError, Save, Target};
    use aethereal_data::{Budget, DecodeError, Kind, Plain, Str, from_bytes, text, to_bytes};

    /// A mount of the test's own, with a target to name.
    #[derive(Debug, PartialEq, Eq, Plain)]
    #[kind(name = "aether.files.test.shelf")]
    struct Shelf {
        label: Str,
    }

    #[test]
    fn a_target_reads_back_as_its_own_kind_alone() {
        // Catches a target read as another kind its bytes happen to fit, a unit mount of a kind with fields read as
        // one with none, and a target's own codec that leaves its reader short of the bytes after it, or reads past its
        // budget.
        let shelf = Shelf { label: text!("top") };
        let Ok(mount) = Mount::of(&shelf) else {
            panic!("the test's target encodes");
        };

        assert_eq!(mount.decode::<Shelf>(&mut Budget::new(1 << 10)), Ok(shelf));
        let other = MountDecodeError::OtherKind { wanted: Save::KEY, found: Shelf::KEY };
        assert_eq!(mount.decode::<Save>(&mut Budget::new(1 << 10)), Err(other));
        let Ok(written) = to_bytes(&(mount.clone(), 7_u8)) else {
            panic!("a mount encodes");
        };
        assert_eq!(from_bytes::<(Mount, u8)>(&written, &mut Budget::new(1 << 10)), Ok((mount, 7)));
        let refused = from_bytes::<(Mount, u8)>(&written, &mut Budget::new(1));
        assert!(matches!(refused, Err(DecodeError::BudgetExceeded { .. })), "a target is read within the budget");
        let empty = Mount::unit::<Shelf>().decode::<Shelf>(&mut Budget::new(1 << 10));
        assert_eq!(empty, Err(MountDecodeError::Decode(DecodeError::UnexpectedEnd)));
    }

    #[test]
    fn a_mount_of_a_built_in_kind_with_a_target_allows_only_reading() {
        // Catches what a host allows read from a mount's kind alone: mail may name the kind of the saves with a target
        // no one gave them, whose changes would be ordered apart from the saves' and land on the same files.
        for mount in [Mount::unit::<Save>(), Mount::unit::<Cache>()] {
            assert_eq!(MountCapabilities::of(&mount), MountCapabilities::WRITTEN);
            let targeted = Mount { target: Target(vec![1]), ..mount };
            assert_eq!(MountCapabilities::of(&targeted), MountCapabilities::READ_ONLY);
        }
        assert_eq!(MountCapabilities::of(&Mount::unit::<Code>()), MountCapabilities::LISTED);
    }
}
