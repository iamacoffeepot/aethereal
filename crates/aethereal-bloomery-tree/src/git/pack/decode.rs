//! Reading a pack: its header and checksum, each entry inflated, and every delta resolved against its base
//! (ADR-0068).

use super::delta::{apply_delta, read_base_distance};
use super::entry::{EntryType, read_header};
use super::inflate::Inflater;
use super::limits::Budget;
use super::{PackFormatError, PackLimits, PackObject};
use crate::git::sha1::DIGEST_BYTES;
use crate::git::{GitOid, ObjectKind, Sha1};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;

/// The bytes every pack starts with.
pub(super) const MAGIC: &[u8; 4] = b"PACK";
/// The one version of pack this edge reads and writes.
pub(super) const VERSION: u32 = 2;
/// The bytes of a pack's header: its magic, version, and object count.
pub(super) const HEADER_BYTES: usize = 12;

/// The objects of a pack, every delta resolved, by the names Git gives them (ADR-0068).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DecodedPack {
    objects: BTreeMap<GitOid, PackObject>,
}

impl DecodedPack {
    /// The object named `oid`: none when the pack does not hold it.
    #[must_use]
    pub fn get(&self, oid: GitOid) -> Option<&PackObject> {
        self.objects.get(&oid)
    }

    /// How many objects the pack holds, each counted once however often it was stored.
    #[must_use]
    pub fn len(&self) -> usize {
        self.objects.len()
    }

    /// Whether the pack holds no object.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.objects.is_empty()
    }

    /// Every object with its name, in the order of their names.
    pub fn iter(&self) -> impl Iterator<Item = (GitOid, &PackObject)> {
        self.objects.iter().map(|(oid, object)| (*oid, object))
    }
}

/// The objects of the pack `pack`, read within `limits`.
///
/// The magic, version, object count, and trailing SHA-1 checksum are checked before any entry is read. Each entry is
/// inflated to exactly the size its header declares, the entries end exactly at the checksum, and every `OFS_DELTA`
/// and `REF_DELTA` is resolved without recursion, in any order its bases come in, within `limits`'s depth.
///
/// ```
/// use aethereal_bloomery_tree::git::ObjectKind;
/// use aethereal_bloomery_tree::git::pack::{PackLimits, PackObject, decode_pack, encode_pack};
///
/// let blob = PackObject { kind: ObjectKind::Blob, body: b"hello world\n".to_vec() };
/// let Ok(pack) = encode_pack(&[blob.clone()]) else {
///     panic!("one object is a pack");
/// };
/// let Ok(decoded) = decode_pack(&pack, &PackLimits::default()) else {
///     panic!("the pack is read");
/// };
/// assert_eq!(decoded.get(blob.oid()), Some(&blob));
/// ```
pub fn decode_pack(pack: &[u8], limits: &PackLimits) -> Result<DecodedPack, PackFormatError> {
    let count = read_frame(pack, limits)?;
    let entries = &pack[..pack.len() - DIGEST_BYTES];
    let mut budget = Budget::new(limits);
    let (slots, offsets) = read_entries(entries, count, limits, &mut budget)?;
    let slots = resolve(slots, &offsets, limits, &mut budget)?;
    let objects = slots
        .into_iter()
        .filter_map(|slot| match slot {
            Slot::Resolved { oid, object, .. } => Some((oid, object)),
            Slot::Pending { .. } => None,
        })
        .collect();
    Ok(DecodedPack { objects })
}

/// The object count of `pack`, its header and checksum checked.
fn read_frame(pack: &[u8], limits: &PackLimits) -> Result<usize, PackFormatError> {
    let Some((header, rest)) = pack.split_first_chunk::<HEADER_BYTES>() else {
        return Err(PackFormatError::TooShort { length_bytes: pack.len() });
    };
    let Some((body, checksum)) = rest.split_last_chunk::<DIGEST_BYTES>() else {
        return Err(PackFormatError::TooShort { length_bytes: pack.len() });
    };
    let (magic, numbers) = header.split_at(MAGIC.len());

    if magic != MAGIC {
        return Err(PackFormatError::BadMagic);
    }

    let version = u32::from_be_bytes([numbers[0], numbers[1], numbers[2], numbers[3]]);

    if version != VERSION {
        return Err(PackFormatError::UnsupportedVersion { version });
    }

    let count = u32::from_be_bytes([numbers[4], numbers[5], numbers[6], numbers[7]]);

    if count > limits.max_objects {
        return Err(PackFormatError::TooManyObjects { count: widen(count), max_objects: widen(limits.max_objects) });
    }

    if Sha1::digest(&pack[..HEADER_BYTES + body.len()]) != *checksum {
        return Err(PackFormatError::ChecksumMismatch);
    }

    Ok(widen(count))
}

/// `value` as a `usize`, which holds every `u32` on the targets this builds for.
fn widen(value: u32) -> usize {
    usize::try_from(value).unwrap_or(usize::MAX)
}

/// An entry as it is read, then as it is resolved.
enum Slot {
    /// A whole object, or a delta applied to its base.
    Resolved {
        /// The object's name.
        oid: GitOid,
        /// The object.
        object: PackObject,
        /// The deltas between it and a whole object: none for a whole object.
        depth: u32,
    },
    /// A delta whose base is not yet resolved.
    Pending {
        /// Where the base is.
        base: Base,
        /// The delta's instructions, inflated.
        delta: Vec<u8>,
    },
}

/// What an entry's data is, once its header is read.
enum Payload {
    /// The body of an object of this kind.
    Whole(ObjectKind),
    /// A delta against this base.
    Delta(Base),
}

/// Where a delta's base is.
#[derive(Clone, Copy)]
enum Base {
    /// The entry at this index, an `OFS_DELTA`'s base.
    Entry(usize),
    /// The object of this name, a `REF_DELTA`'s base, wherever the pack holds it.
    Oid(GitOid),
}

/// The `count` entries `entries` holds after the pack's header, each inflated, and where each starts.
fn read_entries(
    entries: &[u8],
    count: usize,
    limits: &PackLimits,
    budget: &mut Budget,
) -> Result<(Vec<Slot>, Vec<usize>), PackFormatError> {
    // An entry takes at least a byte, so no more entries fit than bytes, however large a count is declared.
    let capacity = count.min(entries.len());
    let mut slots = Vec::with_capacity(capacity);
    let mut offsets: Vec<usize> = Vec::with_capacity(capacity);
    let mut inflater = Inflater::new();
    let mut at = HEADER_BYTES;
    for _ in 0..count {
        let offset = at;
        let (entry_type, size_bytes, header_bytes) = read_header(&entries[at..], offset)?;
        at += header_bytes;
        let payload = match entry_type {
            EntryType::Whole(kind) => Payload::Whole(kind),
            EntryType::OfsDelta => {
                let (distance, read) =
                    read_base_distance(&entries[at..]).ok_or(PackFormatError::BadDeltaOffset { offset })?;
                at += read;
                let base_offset = offset.checked_sub(distance).filter(|_| distance > 0);
                let index = base_offset.and_then(|base_offset| offsets.binary_search(&base_offset).ok());
                Payload::Delta(Base::Entry(index.ok_or(PackFormatError::BadDeltaOffset { offset })?))
            }
            EntryType::RefDelta => {
                let (oid, _) =
                    entries[at..].split_first_chunk::<DIGEST_BYTES>().ok_or(PackFormatError::Truncated { offset })?;
                at += DIGEST_BYTES;
                Payload::Delta(Base::Oid(GitOid::from_bytes(*oid)))
            }
        };

        if size_bytes > limits.max_object_bytes {
            return Err(PackFormatError::ObjectTooLarge {
                offset,
                size_bytes,
                max_object_bytes: limits.max_object_bytes,
            });
        }

        budget.take(size_bytes, offset)?;
        let (data, consumed_bytes) = inflater.inflate(&entries[at..], size_bytes, offset)?;
        at += consumed_bytes;
        let slot = match payload {
            Payload::Whole(kind) => {
                let object = PackObject { kind, body: data };
                Slot::Resolved { oid: object.oid(), object, depth: 0 }
            }
            Payload::Delta(base) => Slot::Pending { base, delta: data },
        };
        slots.push(slot);
        offsets.push(offset);
    }

    if at != entries.len() {
        return Err(PackFormatError::TrailingBytes { offset: at });
    }

    Ok((slots, offsets))
}

/// `slots` with every delta resolved against its base.
///
/// Each pass resolves every delta whose base is resolved, in the order of the pack, so a chain of `OFS_DELTA`s, whose
/// bases come first, resolves in one pass, and a delta `d` deep resolves by pass `d` at the latest. A pass that
/// resolves nothing leaves only deltas whose bases are missing or each other.
fn resolve(
    mut slots: Vec<Slot>,
    offsets: &[usize],
    limits: &PackLimits,
    budget: &mut Budget,
) -> Result<Vec<Slot>, PackFormatError> {
    let mut by_oid: BTreeMap<GitOid, usize> = BTreeMap::new();
    let mut pending = Vec::new();
    for (index, slot) in slots.iter().enumerate() {
        match slot {
            Slot::Resolved { oid, .. } => {
                by_oid.entry(*oid).or_insert(index);
            }
            Slot::Pending { .. } => pending.push(index),
        }
    }

    while let Some(&first) = pending.first() {
        let mut waiting = Vec::new();
        for &index in &pending {
            match applied(&slots, index, &by_oid, offsets[index], limits, budget)? {
                Some(slot) => {
                    if let Slot::Resolved { oid, .. } = &slot {
                        by_oid.entry(*oid).or_insert(index);
                    }
                    slots[index] = slot;
                }
                None => waiting.push(index),
            }
        }

        if waiting.len() == pending.len() {
            return Err(PackFormatError::UnresolvedDelta { offset: offsets[first] });
        }

        pending = waiting;
    }

    Ok(slots)
}

/// The delta at `index`, at `offset`, applied to its base: none while its base is not resolved.
fn applied(
    slots: &[Slot],
    index: usize,
    by_oid: &BTreeMap<GitOid, usize>,
    offset: usize,
    limits: &PackLimits,
    budget: &mut Budget,
) -> Result<Option<Slot>, PackFormatError> {
    let Slot::Pending { base, delta } = &slots[index] else {
        return Ok(None);
    };
    let base_index = match base {
        Base::Entry(base_index) => Some(*base_index),
        Base::Oid(oid) => by_oid.get(oid).copied(),
    };
    let Some(Slot::Resolved { object: base, depth, .. }) = base_index.map(|base_index| &slots[base_index]) else {
        return Ok(None);
    };

    if *depth >= limits.max_delta_depth {
        return Err(PackFormatError::DeltaTooDeep { offset, max_delta_depth: limits.max_delta_depth });
    }

    let body = apply_delta(&base.body, delta, limits.max_object_bytes)
        .map_err(|error| PackFormatError::Delta { offset, error })?;
    budget.take(body.len(), offset)?;
    let object = PackObject { kind: base.kind, body };
    Ok(Some(Slot::Resolved { oid: object.oid(), object, depth: depth + 1 }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::pack::entry::write_header;
    use crate::git::pack::fixture::{OFS_PACK, REF_PACK};
    use crate::git::pack::{DeltaError, encode_pack};
    use alloc::string::String;
    use alloc::vec;
    use core::fmt::Write;
    use core::slice::from_ref;
    use miniz_oxide::deflate::compress_to_vec_zlib;

    /// The type code of an `OFS_DELTA`.
    const OFS_DELTA: u8 = 6;
    /// The type code of a `REF_DELTA`.
    const REF_DELTA: u8 = 7;

    /// The object name `text` spells.
    fn oid(text: &str) -> GitOid {
        let Ok(oid) = GitOid::parse_hex(text) else {
            panic!("{text} is an object name");
        };
        oid
    }

    /// The `README.md` of the fixture's first commit, which its packs hold as a delta.
    fn first_readme() -> String {
        let mut text = String::new();
        for line in 1..=12 {
            // Writing to a `String` does not fail.
            let _ = writeln!(text, "Line {line} of the engine notes: trees, commits, and packs.");
        }
        text
    }

    /// The pack Git would write of `entries`, each already headed and compressed, with its checksum.
    fn framed(count: u32, entries: &[Vec<u8>]) -> Vec<u8> {
        let mut pack = [&MAGIC[..], &VERSION.to_be_bytes(), &count.to_be_bytes()].concat();
        for entry in entries {
            pack.extend_from_slice(entry);
        }
        let checksum = Sha1::digest(&pack);
        pack.extend_from_slice(&checksum);
        pack
    }

    /// An entry of type `type_code` declaring `size_bytes`, holding `extra` after its header and then `data`
    /// compressed.
    fn entry(type_code: u8, size_bytes: usize, extra: &[u8], data: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::new();
        write_header(&mut bytes, ObjectKind::Blob, size_bytes);
        bytes[0] = bytes[0] & 0x8F | type_code << 4;
        bytes.extend_from_slice(extra);
        bytes.extend_from_slice(&compress_to_vec_zlib(data, 6));
        bytes
    }

    /// A whole blob of `body`.
    fn blob(body: &[u8]) -> Vec<u8> {
        entry(3, body.len(), &[], body)
    }

    /// A delta from a base of `base_bytes` to a target of `target_bytes`, with `instructions`; all sizes below 128.
    fn delta(base_bytes: u8, target_bytes: u8, instructions: &[u8]) -> Vec<u8> {
        [&[base_bytes, target_bytes][..], instructions].concat()
    }

    /// The bytes of `entry`, as the distance back from the entry after it; every entry here is below 128 bytes.
    fn length(entry: &[u8]) -> u8 {
        let Ok(length) = u8::try_from(entry.len()) else {
            panic!("an entry of {} bytes is too long for a one-byte distance", entry.len());
        };
        length
    }

    /// The entry of an `OFS_DELTA` `distance` bytes back, below 128, applying `delta`.
    fn ofs_delta(distance: u8, delta: &[u8]) -> Vec<u8> {
        entry(OFS_DELTA, delta.len(), &[distance], delta)
    }

    /// The entry of a `REF_DELTA` against `base`, applying `delta`.
    fn ref_delta(base: GitOid, delta: &[u8]) -> Vec<u8> {
        entry(REF_DELTA, delta.len(), base.as_bytes(), delta)
    }

    fn decoded(pack: &[u8]) -> DecodedPack {
        match decode_pack(pack, &PackLimits::default()) {
            Ok(decoded) => decoded,
            Err(error) => panic!("the pack is read: {error}"),
        }
    }

    fn body(pack: &DecodedPack, oid: GitOid) -> &[u8] {
        let Some(object) = pack.get(oid) else {
            panic!("the pack holds {oid}");
        };
        &object.body
    }

    #[test]
    fn packs_git_wrote_with_either_delta_read_to_every_object() {
        // Tripwire: the eleven objects of the fixture's two commits, named as Git names them. Catches an
        // `OFS_DELTA`'s distance read as plain base-128, a `REF_DELTA` whose 20 bytes are left in the stream, an
        // entry whose zlib stream is not consumed to its end (every later entry then misread), and a delta resolved
        // against the wrong base.
        for pack in [&OFS_PACK[..], &REF_PACK[..]] {
            let decoded = decoded(pack);
            assert_eq!(decoded.len(), 11);
            assert!(decoded.iter().all(|(oid, object)| object.oid() == oid));
            let older = oid("5e167bb7ed7bc9d4cb5f82fd94ad0fecf4eb5cd5");
            assert_eq!(body(&decoded, older), first_readme().as_bytes());
            let newer = String::from_utf8_lossy(body(&decoded, oid("8d627230b05d4d01d8ab131766a9b83f8e882eb2")));
            assert!(newer.contains("Line five of") && newer.ends_with("Line 13: one more.\n"));
            let Some(commit) = decoded.get(oid("19be2e873665155650daef409035f429b945cdfa")) else {
                panic!("the pack holds the second commit");
            };
            assert_eq!(commit.kind, ObjectKind::Commit);
        }
    }

    #[test]
    fn a_chain_of_offset_deltas_resolves_within_the_depth_allowed() {
        // Catches a chain resolved against the whole object at its root rather than the delta before it, and a depth
        // counted from one, which refuses a chain exactly as deep as allowed.
        let root = blob(b"abc");
        let first = ofs_delta(length(&root), &delta(3, 4, &[0x90, 3, 1, b'd']));
        let second = ofs_delta(length(&first), &delta(4, 5, &[0x90, 4, 1, b'e']));
        let first_length = first.len();
        let pack = framed(3, &[root, first, second]);
        let decoded = decoded(&pack);
        assert_eq!(body(&decoded, GitOid::hash_object(ObjectKind::Blob, b"abcde")), b"abcde");
        assert_eq!(body(&decoded, GitOid::hash_object(ObjectKind::Blob, b"abcd")), b"abcd");

        let shallow = PackLimits { max_delta_depth: 1, ..PackLimits::default() };
        let second_offset = HEADER_BYTES + blob(b"abc").len() + first_length;
        assert_eq!(
            decode_pack(&pack, &shallow),
            Err(PackFormatError::DeltaTooDeep { offset: second_offset, max_delta_depth: 1 })
        );
    }

    #[test]
    fn ref_deltas_resolve_whatever_order_their_bases_come_in() {
        // Catches a resolver that takes bases only from entries before a delta, as a streaming reader does, so a thin
        // or reordered pack whose `REF_DELTA`s come before their bases is refused.
        let abc = GitOid::hash_object(ObjectKind::Blob, b"abc");
        let abcd = GitOid::hash_object(ObjectKind::Blob, b"abcd");
        let entries = [
            ref_delta(abcd, &delta(4, 5, &[0x90, 4, 1, b'e'])),
            ref_delta(abc, &delta(3, 4, &[0x90, 3, 1, b'd'])),
            blob(b"abc"),
        ];
        let decoded = decoded(&framed(3, &entries));
        assert_eq!(body(&decoded, GitOid::hash_object(ObjectKind::Blob, b"abcde")), b"abcde");
        assert_eq!(decoded.len(), 3);
    }

    #[test]
    fn a_delta_without_a_base_in_the_pack_is_refused() {
        // Catches a resolver that loops forever, or drops the delta silently, when a base is missing or two deltas
        // name each other.
        let missing = ref_delta(GitOid::ZERO, &delta(3, 1, &[1, b'x']));
        assert_eq!(
            decode_pack(&framed(1, &[missing]), &PackLimits::default()),
            Err(PackFormatError::UnresolvedDelta { offset: HEADER_BYTES })
        );
    }

    #[test]
    fn offset_deltas_naming_no_entry_before_them_are_refused() {
        // Catches a distance of zero (the delta its own base), one reaching before the pack, and one landing inside
        // an entry, each read as some entry's bytes.
        let root = blob(b"abc");
        let root_length = length(&root);
        let offset = HEADER_BYTES + root.len();
        for distance in [0, root_length - 1, 100] {
            let pack = framed(2, &[root.clone(), ofs_delta(distance, &delta(3, 1, &[1, b'x']))]);
            assert_eq!(decode_pack(&pack, &PackLimits::default()), Err(PackFormatError::BadDeltaOffset { offset }));
        }
    }

    #[test]
    fn a_bad_checksum_magic_or_version_is_refused_before_any_entry_is_read() {
        // Catches a checksum compared over the wrong range, or not at all, so a corrupted pack's objects are trusted.
        let mut corrupt = OFS_PACK;
        corrupt[200] ^= 1;
        assert_eq!(decode_pack(&corrupt, &PackLimits::default()), Err(PackFormatError::ChecksumMismatch));
        let mut checksum = OFS_PACK;
        checksum[OFS_PACK.len() - 1] ^= 1;
        assert_eq!(decode_pack(&checksum, &PackLimits::default()), Err(PackFormatError::ChecksumMismatch));

        let mut version = framed(0, &[]);
        version[7] = 3;
        assert_eq!(
            decode_pack(&version, &PackLimits::default()),
            Err(PackFormatError::UnsupportedVersion { version: 3 })
        );
        assert_eq!(
            decode_pack(b"KCAP\0\0\0\x02\0\0\0\0aaaaaaaaaaaaaaaaaaaa", &PackLimits::default()),
            Err(PackFormatError::BadMagic)
        );
        assert_eq!(decode_pack(b"PACK", &PackLimits::default()), Err(PackFormatError::TooShort { length_bytes: 4 }));
    }

    #[test]
    fn truncated_streams_missing_entries_and_trailing_bytes_are_refused() {
        // Catches an inflater that returns what it has when its input runs out, a count larger than the entries read
        // as fewer objects, and bytes left before the checksum ignored.
        let whole = blob(b"hello world, hello world, hello world");
        let cut = whole[..whole.len() - 3].to_vec();
        assert_eq!(
            decode_pack(&framed(1, &[cut]), &PackLimits::default()),
            Err(PackFormatError::Truncated { offset: HEADER_BYTES })
        );
        let after = HEADER_BYTES + whole.len();
        assert_eq!(
            decode_pack(&framed(2, from_ref(&whole)), &PackLimits::default()),
            Err(PackFormatError::Truncated { offset: after })
        );
        assert_eq!(
            decode_pack(&framed(1, &[whole, vec![0]]), &PackLimits::default()),
            Err(PackFormatError::TrailingBytes { offset: after })
        );
    }

    #[test]
    fn bombs_are_stopped_by_the_limits() {
        // Catches a declared size allocated before it is checked, a stream inflated past its declaration until memory
        // runs out, a total never counted, a delta whose target is allocated at whatever size it declares, and a
        // count trusted for an allocation.
        let limits = PackLimits { max_object_bytes: 1024, max_total_bytes: 2048, ..PackLimits::default() };
        let declared_huge = entry(3, 1 << 40, &[], b"tiny");
        assert_eq!(
            decode_pack(&framed(1, &[declared_huge]), &limits),
            Err(PackFormatError::ObjectTooLarge { offset: HEADER_BYTES, size_bytes: 1 << 40, max_object_bytes: 1024 })
        );

        let zeros = vec![0; 1 << 20];
        let lying = entry(3, 10, &[], &zeros);
        assert_eq!(
            decode_pack(&framed(1, &[lying]), &limits),
            Err(PackFormatError::InflatedSize { offset: HEADER_BYTES, declared_bytes: 10 })
        );

        let kilobyte = blob(&[7; 1000]);
        let third = HEADER_BYTES + 2 * kilobyte.len();
        assert_eq!(
            decode_pack(&framed(3, &[kilobyte.clone(), kilobyte.clone(), kilobyte]), &limits),
            Err(PackFormatError::TotalTooLarge { offset: third, max_total_bytes: 2048 })
        );

        let root = blob(b"abc");
        let bomb = ofs_delta(length(&root), &[3, 0x80, 0x80, 0x80, 0x01]);
        let offset = HEADER_BYTES + root.len();
        assert_eq!(
            decode_pack(&framed(2, &[root, bomb]), &limits),
            Err(PackFormatError::Delta {
                offset,
                error: DeltaError::TargetTooLarge { target_bytes: 1 << 21, max_bytes: 1024 }
            })
        );

        let few = PackLimits { max_objects: 2, ..PackLimits::default() };
        assert_eq!(
            decode_pack(&framed(3, &[]), &few),
            Err(PackFormatError::TooManyObjects { count: 3, max_objects: 2 })
        );
        let Ok(empty) = encode_pack(&[]) else {
            panic!("no objects are a pack");
        };
        assert_eq!(
            decode_pack(&framed(u32::MAX, &[]), &PackLimits { max_objects: u32::MAX, ..few }),
            Err(PackFormatError::Truncated { offset: HEADER_BYTES })
        );
        assert!(decode_pack(&empty, &few).is_ok_and(|pack| pack.is_empty()));
    }
}
