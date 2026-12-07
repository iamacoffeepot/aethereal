//! A value of a read tree, looked into by name and by kind: the member of an object, the elements of an array, the
//! text, number, or boolean a value holds, each none when the value is not of that kind.

use super::Json;
use super::tree::{Tree, Value};
use crate::Str;
use core::str::FromStr;

/// A value of a read [`Tree`], with the tree it is a part of, so a lookup into it needs no tree beside it.
#[derive(Clone, Copy)]
pub struct JsonView<'tree, 'json> {
    tree: &'tree Tree<'json>,
    value: &'tree Value<'json>,
}

impl<'tree, 'json> JsonView<'tree, 'json> {
    /// The root of `tree`.
    #[must_use]
    pub fn root(tree: &'tree Tree<'json>) -> Self {
        Self { tree, value: tree.root() }
    }

    /// `value`, a part of `tree`.
    #[must_use]
    pub const fn new(tree: &'tree Tree<'json>, value: &'tree Value<'json>) -> Self {
        Self { tree, value }
    }

    /// The value looked at.
    #[must_use]
    pub const fn value(&self) -> &'tree Value<'json> {
        self.value
    }

    /// The member `name`: none when the value is not an object or has no such member.
    #[must_use]
    pub fn field(&self, name: &str) -> Option<Self> {
        let Value::Object(span) = self.value else {
            return None;
        };

        self.tree.member(*span, name).map(|value| Self::new(self.tree, value))
    }

    /// The members, each its name and its value, in name order: none when the value is not an object.
    #[must_use]
    pub fn members(&self) -> Option<impl ExactSizeIterator<Item = (&'tree str, Self)> + use<'tree, 'json>> {
        let Value::Object(span) = self.value else {
            return None;
        };
        let tree = self.tree;

        Some(tree.members(*span).iter().map(move |member| (member.name.as_str(), Self::new(tree, &member.value))))
    }

    /// The elements, in order: none when the value is not an array.
    #[must_use]
    pub fn elements(&self) -> Option<impl ExactSizeIterator<Item = Self> + use<'tree, 'json>> {
        let Value::Array(span) = self.value else {
            return None;
        };
        let tree = self.tree;

        Some(tree.elements(*span).iter().map(move |element| Self::new(tree, element)))
    }

    /// The text the value holds, escapes resolved: none when it is not a string.
    #[must_use]
    pub fn text(&self) -> Option<&'tree str> {
        let Value::String(text) = self.value else {
            return None;
        };

        Some(text)
    }

    /// The text the value holds, kept as a [`Str`]: none when it is not a string.
    #[must_use]
    pub fn str(&self) -> Option<Str> {
        self.text().map(Str::copy_str)
    }

    /// The integer the value holds: none when it is not a number, or not a whole one an `i64` holds.
    #[must_use]
    pub fn i64(&self) -> Option<i64> {
        self.integer()
    }

    /// The integer the value holds: none when it is not a number, or not a whole one a `u64` holds.
    #[must_use]
    pub fn u64(&self) -> Option<u64> {
        self.integer()
    }

    /// The integer the value holds: none when it is not a number, or not a whole one an `i32` holds.
    #[must_use]
    pub fn i32(&self) -> Option<i32> {
        self.integer()
    }

    /// The integer the value holds: none when it is not a number, or not a whole one a `u32` holds.
    #[must_use]
    pub fn u32(&self) -> Option<u32> {
        self.integer()
    }

    /// The integer the value's number text states: none when it is not a number, or is a fraction, an exponent, or
    /// past what `T` holds.
    fn integer<T: FromStr>(&self) -> Option<T> {
        let Value::Number(digits) = self.value else {
            return None;
        };

        digits.parse().ok()
    }

    /// The boolean the value holds: none when it is not one.
    #[must_use]
    pub const fn boolean(&self) -> Option<bool> {
        let Value::Boolean(boolean) = self.value else {
            return None;
        };

        Some(*boolean)
    }

    /// Whether the value is `null`.
    #[must_use]
    pub const fn is_null(&self) -> bool {
        matches!(self.value, Value::Null)
    }

    /// The value as a JSON value of its own, written compact.
    #[must_use]
    pub fn json(&self) -> Json {
        Json::of_value(self.tree, self.value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Budget, read_json};
    use alloc::vec::Vec;

    /// The text every test looks into.
    const TEXT: &str = r#"{"b":[1,"two",null,true],"a":{"n":-7,"big":18446744073709551615,"f":1.5,"s":"x\"y"}}"#;

    /// `TEXT` read.
    fn read() -> Tree<'static> {
        let Ok(tree) = read_json(TEXT, &mut Budget::for_json(TEXT)) else {
            panic!("the text is JSON");
        };

        tree
    }

    #[test]
    fn lookups_answer_only_their_own_kind() {
        // Catches a lookup that answers for a value of another kind: a number's text as a string, a string's digits as
        // a number, a member looked up in an array.
        let tree = read();
        let root = JsonView::root(&tree);
        let a = root.field("a");
        let b = root.field("b");
        assert!(b.and_then(|b| b.field("a")).is_none());
        assert_eq!(a.and_then(|a| a.field("s")).and_then(|s| s.text()), Some("x\"y"));
        assert_eq!(a.and_then(|a| a.field("s")).and_then(|s| s.str()), Some(Str::from_static("x\"y")));
        assert_eq!(a.and_then(|a| a.field("s")).and_then(|s| s.i64()), None);
        assert_eq!(a.and_then(|a| a.field("n")).and_then(|n| n.text()), None);
        assert_eq!(a.and_then(|a| a.field("missing")).map(|missing| missing.is_null()), None);
        assert!(root.elements().is_none());
        assert!(b.and_then(|b| b.members()).is_none());
    }

    #[test]
    fn integers_are_answered_only_where_they_fit() {
        // Catches an integer read past its type's range, wrapped, or truncated from a fraction.
        let tree = read();
        let a = JsonView::root(&tree).field("a");
        let field = |name: &str| a.and_then(|a| a.field(name));
        assert_eq!(field("n").and_then(|n| n.i64()), Some(-7));
        assert_eq!(field("n").and_then(|n| n.i32()), Some(-7));
        assert_eq!(field("n").and_then(|n| n.u64()), None);
        assert_eq!(field("n").and_then(|n| n.u32()), None);
        assert_eq!(field("big").and_then(|big| big.u64()), Some(u64::MAX));
        assert_eq!(field("big").and_then(|big| big.i64()), None);
        assert_eq!(field("f").and_then(|f| f.i64()), None);
    }

    #[test]
    fn elements_and_members_keep_their_order() {
        // Catches elements read out of order or from another array's span, and members not in name order.
        let tree = read();
        let root = JsonView::root(&tree);
        let Some(elements) = root.field("b").and_then(|b| b.elements()) else {
            panic!("`b` is an array");
        };
        let elements: Vec<_> = elements.collect();
        assert_eq!(elements.len(), 4);
        assert_eq!(elements.first().and_then(JsonView::u32), Some(1));
        assert_eq!(elements.get(1).and_then(JsonView::text), Some("two"));
        assert_eq!(elements.get(2).map(JsonView::is_null), Some(true));
        assert_eq!(elements.get(3).and_then(JsonView::boolean), Some(true));
        let Some(members) = root.field("a").and_then(|a| a.members()) else {
            panic!("`a` is an object");
        };
        let names: Vec<_> = members.map(|(name, _)| name).collect();
        assert_eq!(names, ["big", "f", "n", "s"]);
    }

    #[test]
    fn a_part_is_its_own_json() {
        // Catches a view written as the whole tree rather than the part it looks at.
        let tree = read();
        let b = JsonView::root(&tree).field("b").map(|b| b.json());
        assert_eq!(b.as_ref().map(Json::as_str), Some(r#"[1,"two",null,true]"#));
    }
}
