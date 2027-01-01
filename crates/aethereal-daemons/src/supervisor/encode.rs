//! Dynamic validation and JSON-to-Plain encoding of daemon keys and configs against `PublishedHead` (ADR-0075).

use crate::{DaemonId, DaemonSpec, Daemons, StartRefused, Supervised};
use aethereal_actor::{Declared, Guard, Listed, PublishedHead, Spawner, Turn};
use aethereal_data::{
    Budget, Digest, Json, JsonView, KeyName, Keyed, Kind, KindId, KindName, SchemaNode, TypedKey, from_json, read_json,
    text,
};
use alloc::vec::Vec;

/// Budget in bytes for decoding a daemon key JSON value.
const KEY_BUDGET_BYTES: usize = 4 * 1024;

/// Budget in bytes for decoding a daemon configuration JSON payload.
const CONFIG_BUDGET_BYTES: usize = 1024 * 1024;

/// A validated daemon launch specification ready for `turn.spawn_named_raw`.
pub(crate) struct PreparedLaunch {
    pub id: DaemonId,
    pub key: Option<KeyName>,
    pub config_bytes: Vec<u8>,
    pub singleton_deps: Vec<KindName>,
    pub blob_hash: Digest,
}

/// Whether `head`'s published declaration is an eligible replaceable [`Supervised`] singleton daemon beneath
/// [`Daemons`].
pub(crate) fn is_eligible_singleton_daemon(head: &PublishedHead) -> bool {
    let declared = head.declared();
    declared.spawner() == Spawner::Type(KindId::of::<Daemons>())
        && declared.is_replaceable()
        && declared.keyed() == Keyed::Singleton
        && Supervised::PROVING.kept_by(declared)
}

/// Validates `spec` against `Library`'s current published head and encodes its dynamic key and config bytes.
pub(crate) fn prepare_launch<G: Guard<Daemons>>(
    spec: &DaemonSpec,
    turn: &Turn<'_, Daemons, G>,
) -> Result<PreparedLaunch, StartRefused> {
    let Some(head) = turn.head(&spec.kind) else {
        return Err(StartRefused::NotPublished(spec.kind.clone()));
    };
    let declared = head.declared();
    if declared.spawner() != Spawner::Type(KindId::of::<Daemons>()) {
        return Err(StartRefused::WrongParent(spec.kind.clone()));
    }
    if !declared.is_replaceable() {
        return Err(StartRefused::NotReplaceable(spec.kind.clone()));
    }
    if !Supervised::PROVING.kept_by(declared) {
        return Err(StartRefused::NotSupervised(spec.kind.clone()));
    }

    let key = decode_key(declared.keyed(), spec.key.as_ref())?;
    let config_bytes = encode_config(declared, spec.config.as_ref())?;
    let singleton_deps = singleton_daemon_deps(declared);
    let id = DaemonId { kind: spec.kind.clone(), key: key.clone() };

    Ok(PreparedLaunch { id, key, config_bytes, singleton_deps, blob_hash: head.hash() })
}

/// Extracts every singleton `parent = Daemons` dependency declared in `declared.depends()`.
pub(crate) fn singleton_daemon_deps(declared: &Declared) -> Vec<KindName> {
    let mut deps = Vec::new();
    for segment in declared.depends() {
        let mut cursor = segment;
        while let Some(parent) = cursor.beneath.as_segment() {
            let is_top = parent.beneath.as_segment().is_none();
            if is_top && parent.name == Daemons::NAME {
                if cursor.keyed == Keyed::Singleton && !deps.contains(&cursor.name) {
                    deps.push(cursor.name.clone());
                }
                break;
            }
            cursor = parent;
        }
    }

    deps
}

/// Decodes an optional JSON key according to whether the actor kind is singleton or instanced.
fn decode_key(keyed: Keyed, key: Option<&Json>) -> Result<Option<KeyName>, StartRefused> {
    match keyed {
        Keyed::Singleton => {
            let Some(json) = key else {
                return Ok(None);
            };
            let mut budget = Budget::new(KEY_BUDGET_BYTES);
            let tree = read_json(json.as_str(), &mut budget)
                .map_err(|error| StartRefused::InvalidKey(text!("invalid key JSON: {error:?}")))?;
            if JsonView::root(&tree).is_null() {
                return Ok(None);
            }
            Err(StartRefused::InvalidKey(text!("singleton daemon must not be given a key")))
        }
        Keyed::Instanced => {
            let Some(json) = key else {
                return Err(StartRefused::InvalidKey(text!("instanced daemon requires a key")));
            };
            let mut budget = Budget::new(KEY_BUDGET_BYTES);
            let tree = read_json(json.as_str(), &mut budget)
                .map_err(|error| StartRefused::InvalidKey(text!("invalid key JSON: {error:?}")))?;
            let view = JsonView::root(&tree);
            if let Some(name) = view.text() {
                return KeyName::parse(name)
                    .map(Some)
                    .ok_or_else(|| StartRefused::InvalidKey(text!("key `{name}` is not a valid KeyName")));
            }
            if let Some(number) = view.u64() {
                return Ok(Some(number.to_name()));
            }
            Err(StartRefused::InvalidKey(text!("daemon key must be a JSON string or unsigned integer")))
        }
    }
}

/// Encodes `config` JSON (or schema-appropriate default when `None`) against `declared.config_schema()`.
fn encode_config(declared: &Declared, config: Option<&Json>) -> Result<Vec<u8>, StartRefused> {
    let schema = declared.config_schema().nodes();
    let is_unit = matches!(
        schema.root(),
        SchemaNode::Tuple { elements } if elements.is_empty()
    ) || matches!(
        schema.root(),
        SchemaNode::Struct { fields, .. } if fields.is_empty()
    );
    if is_unit {
        let Some(json) = config else {
            return Ok(Vec::new());
        };
        let mut budget = Budget::new(CONFIG_BUDGET_BYTES);
        let tree = read_json(json.as_str(), &mut budget)
            .map_err(|error| StartRefused::InvalidConfig(text!("invalid config JSON: {error:?}")))?;
        if JsonView::root(&tree).is_null() {
            return Ok(Vec::new());
        }
        return from_json(&schema, json.as_str(), &mut budget)
            .map_err(|error| StartRefused::InvalidConfig(text!("config does not match unit schema: {error:?}")));
    }

    let default_text = match schema.root() {
        SchemaNode::Option(_) => "null",
        _ => "{}",
    };
    let raw = config.map_or(default_text, Json::as_str);
    let mut budget = Budget::new(CONFIG_BUDGET_BYTES);

    from_json(&schema, raw, &mut budget)
        .map_err(|error| StartRefused::InvalidConfig(text!("config does not match schema: {error:?}")))
}
