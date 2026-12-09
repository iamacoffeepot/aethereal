//! A crate's diagnostics as text: each JSON item as rustc rendered it.

use aethereal_data::{Budget, JsonView, Str, read_json};
use alloc::string::String;

/// The diagnostics `items`, each one JSON object as rustc writes it under `--error-format=json`, as the text rustc
/// prints: each item's `rendered` text, or the item itself, on a line of its own, when it has none.
#[must_use]
pub fn render<'item>(items: impl IntoIterator<Item = &'item String>) -> Str {
    let mut text = String::new();
    for item in items {
        let tree = read_json(item, &mut Budget::for_json(item)).ok();
        let rendered = tree.as_ref().and_then(|tree| JsonView::root(tree).field("rendered")?.text());
        if let Some(rendered) = rendered {
            text.push_str(rendered);
        } else {
            text.push_str(item);
            text.push('\n');
        }
    }

    Str::from_owned(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_item_is_its_rendered_text_or_itself() {
        // Catches diagnostics shown as raw JSON where rustc rendered them, and an item with no rendering lost.
        let items = [
            String::from(r#"{"message":"unused","rendered":"warning: unused\n"}"#),
            String::from(r#"{"message":"bare"}"#),
        ];

        assert_eq!(render(&items).as_str(), "warning: unused\n{\"message\":\"bare\"}\n");
    }
}
