//! Static UI hygiene invariants for shared screens across the workspace (ADR-0060).
//!
//! Ensures shared screens (`aethereal-overlay`, Bloomery `desk`) resolve colours through their design-system palette
//! (`aethereal-lattice::Palette` or `desk-ui::styles::theme::chrome`) instead of scattering hardcoded RGB literals.

#![cfg(test)]

use std::fs;
use std::path::{Path, PathBuf};
use syn::visit::{self, Visit};
use syn::{Attribute, Expr, ExprLit, Item, Lit, Meta};

#[test]
fn no_raw_colour_literals_in_shared_screens() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let roots = [
        workspace.join("crates/aethereal-overlay/src/lib.rs"),
        workspace.join("crates/aethereal-chassis-bloomery/guests/desk/src/lib.rs"),
    ];

    let mut violations = Vec::new();
    for root in &roots {
        collect_colour_literal_violations_under(root, &workspace, &mut violations);
    }

    assert!(
        violations.is_empty(),
        "raw colour literals found in shared screen code (route colours through aethereal-lattice Palette or theme tokens instead):\n{}",
        violations.join("\n")
    );
}

fn collect_colour_literal_violations_under(root: &Path, workspace: &Path, violations: &mut Vec<String>) {
    let mut stack = vec![(root.to_path_buf(), own_directory(root))];
    while let Some((file, children)) = stack.pop() {
        let Ok(source) = fs::read_to_string(&file) else {
            continue;
        };
        let Ok(parsed) = syn::parse_file(&source) else {
            continue;
        };
        let relative = file.strip_prefix(workspace).unwrap_or(&file).display().to_string();
        let mut visitor = RawColourVisitor { found: Vec::new() };
        for item in &parsed.items {
            if is_test_only_item(item) {
                continue;
            }
            if let Item::Mod(module) = item {
                if module.content.is_none() {
                    let child = module_file(&children, &module.ident.to_string(), &module.attrs);
                    let grand = own_directory(&child);
                    stack.push((child, grand));
                    continue;
                }
            }
            visit::visit_item(&mut visitor, item);
        }
        for hit in visitor.found {
            violations.push(format!("{relative}: {hit}"));
        }
    }
}

struct RawColourVisitor {
    found: Vec<String>,
}

impl<'ast> Visit<'ast> for RawColourVisitor {
    fn visit_item_mod(&mut self, node: &'ast syn::ItemMod) {
        if !is_test_only(&node.attrs) {
            visit::visit_item_mod(self, node);
        }
    }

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

fn is_test_only(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|attr| {
        if !attr.path().is_ident("cfg") {
            return false;
        }
        let Meta::List(list) = &attr.meta else {
            return false;
        };
        list.tokens.to_string().contains("test")
    })
}

fn is_test_only_item(item: &Item) -> bool {
    match item {
        Item::Mod(m) => is_test_only(&m.attrs),
        Item::Fn(f) => is_test_only(&f.attrs) || f.attrs.iter().any(|attr| attr.path().is_ident("test")),
        Item::Impl(i) => is_test_only(&i.attrs),
        Item::Struct(s) => is_test_only(&s.attrs),
        Item::Enum(e) => is_test_only(&e.attrs),
        _ => false,
    }
}

fn own_directory(path: &Path) -> PathBuf {
    let parent = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
    if matches!(stem, "lib" | "main" | "mod") {
        parent
    } else {
        parent.join(stem)
    }
}

fn module_file(children: &Path, name: &str, attrs: &[Attribute]) -> PathBuf {
    if let Some(attr) = attrs.iter().find(|attr| attr.path().is_ident("path")) {
        if let Meta::NameValue(value) = &attr.meta {
            if let Expr::Lit(ExprLit { lit: Lit::Str(path), .. }) = &value.value {
                let parent = children.parent().map(Path::to_path_buf).unwrap_or_default();
                return parent.join(path.value());
            }
        }
    }
    let file = children.join(format!("{name}.rs"));
    if file.is_file() {
        file
    } else {
        children.join(name).join("mod.rs")
    }
}
