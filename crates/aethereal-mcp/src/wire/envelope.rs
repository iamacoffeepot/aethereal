//! The envelope of one JSON-RPC 2.0 request or notification, and the error codes JSON-RPC sets.

use aethereal_data::{Json, JsonTree, JsonValue, JsonView};

/// `-32700`: the body is not JSON.
pub const PARSE_ERROR: i32 = -32700;
/// `-32600`: the JSON is no request or notification.
pub const INVALID_REQUEST: i32 = -32600;
/// `-32601`: no such method.
pub const METHOD_NOT_FOUND: i32 = -32601;
/// `-32602`: the params are wrong.
pub const INVALID_PARAMS: i32 = -32602;

/// A message's `id`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Id {
    /// It has none: it is a notification, which is answered `202 Accepted` and nothing else.
    Absent,
    /// Its JSON, a string or an integer, written into the reply as it is.
    Of(Json),
}

/// The envelope of one JSON-RPC 2.0 request or notification, read where its tree lies.
pub struct Envelope<'tree, 'json> {
    pub id: Id,
    pub method: &'tree str,
    pub params: Option<JsonView<'tree, 'json>>,
}

impl<'tree, 'json> Envelope<'tree, 'json> {
    /// The envelope `tree` holds: none when it is no request or notification, as a batch, a response, an `id` of
    /// `null`, or one that is neither a string nor an integer is not.
    #[must_use]
    pub fn of(tree: &'tree JsonTree<'json>) -> Option<Self> {
        let root = JsonView::root(tree);
        if root.field("jsonrpc")?.text()? != "2.0" {
            return None;
        }
        let method = root.field("method")?.text()?;
        let id = match root.field("id") {
            None => Id::Absent,
            Some(id) if is_id(id.value()) => Id::Of(id.json()),
            Some(_) => return None,
        };

        Some(Self { id, method, params: root.field("params") })
    }

    /// The member `name` of the params: none when it is missing, or the params are no object.
    #[must_use]
    pub fn param(&self, name: &str) -> Option<JsonView<'tree, 'json>> {
        self.params?.field(name)
    }

    /// The string the param `name` holds: none when it holds none.
    #[must_use]
    pub fn text_param(&self, name: &str) -> Option<&'tree str> {
        self.param(name)?.text()
    }
}

/// Whether `id` may be a request's: a string, or an integer.
fn is_id(id: &JsonValue<'_>) -> bool {
    match id {
        JsonValue::String(_) => true,
        JsonValue::Number(digits) => digits.bytes().all(|byte| byte.is_ascii_digit() || byte == b'-'),
        _ => false,
    }
}
