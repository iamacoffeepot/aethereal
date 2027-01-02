//! Static UI hygiene invariants for shared screens across the workspace (ADR-0060).
//!
//! Ensures shared screens (Bloomery's `desk`) resolve colours through their design-system palette
//! (`aethereal-lattice::Palette` or `desk-ui::styles::theme::chrome`) instead of scattering hardcoded RGB literals.

use crate::source::modules::read_items;
use std::path::Path;
use syn::Expr;
use syn::visit::{self, Visit};

#[test]
fn no_raw_colour_literals_in_shared_screens() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let roots = [
        workspace.join("crates/aethereal-chassis-bloomery/guests/colony/src/lib.rs"),
        workspace.join("crates/aethereal-chassis-bloomery/guests/desk/src/lib.rs"),
        workspace.join("crates/aethereal-chassis-bloomery/guests/history/src/lib.rs"),
    ];

    let mut violations = Vec::new();
    for root in &roots {
        read_items(root, &workspace, &["Colour", "rgb"], |item, place| {
            let mut visitor = RawColourVisitor { found: Vec::new() };
            visit::visit_item(&mut visitor, item);
            violations.extend(visitor.found.into_iter().map(|hit| format!("{place}: {hit}")));
        });
    }

    assert!(
        violations.is_empty(),
        "raw colour literals found in shared screen code (route colours through aethereal-lattice Palette or theme tokens instead):\n{}",
        violations.join("\n")
    );
}

struct RawColourVisitor {
    found: Vec<String>,
}

impl<'ast> Visit<'ast> for RawColourVisitor {
    fn visit_expr_call(&mut self, node: &'ast syn::ExprCall) {
        if let Expr::Path(path) = &*node.func {
            let segments: Vec<String> = path.path.segments.iter().map(|s| s.ident.to_string()).collect();
            let is_colour_ctor = matches!(
                segments.as_slice(),
                [.., a, b] if a == "Colour" && matches!(b.as_str(), "opaque" | "rgba" | "rgb" | "new")
            );
            let is_rgb_fn = matches!(segments.as_slice(), [.., last] if matches!(last.as_str(), "rgb" | "rgba"));
            if is_colour_ctor || is_rgb_fn {
                self.found.push(segments.join("::"));
            }
        }
        visit::visit_expr_call(self, node);
    }
}
