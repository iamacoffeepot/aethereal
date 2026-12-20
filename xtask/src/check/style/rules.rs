//! AST style rules enforced by `cargo xtask check fmt`:
//!
//! - `glued-item`: sibling items/methods after a `{ ... }` item must be separated by at least one blank line.
//! - `restricted-visibility`: only `pub` or private visibility is allowed (no `pub(crate)`, `pub(super)`, `pub(in ...)`).
//! - `complex-guard`: no `if let ... && ...` / `while let ... && ...` let-chains and no multi-line `let ... else`.
//! - `option-actor-state`: no `Option<T>` fields directly on `#[actor]` state structs.

use std::collections::BTreeSet;
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{
    Attribute, Expr, ExprIf, ExprWhile, Field, Fields, GenericArgument, ImplItem, Item, ItemImpl, ItemStruct, Local,
    PathArguments, TraitItem, Type, Visibility,
};

/// Which style gate a violation belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rule {
    GluedItem,
    RestrictedVisibility,
    ComplexGuard,
    OptionActorState,
}

impl Rule {
    /// Machine-readable name printed in diagnostics and baseline tables.
    pub const fn name(self) -> &'static str {
        match self {
            Self::GluedItem => "glued-item",
            Self::RestrictedVisibility => "restricted-visibility",
            Self::ComplexGuard => "complex-guard",
            Self::OptionActorState => "option-actor-state",
        }
    }
}

/// One style violation found in a parsed Rust source file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    pub rule: Rule,
    pub line: usize,
    pub detail: String,
}

/// Scans one parsed source file and returns all style violations in line order.
pub fn scan_file(file: &syn::File) -> Vec<Violation> {
    let mut visitor = StyleVisitor { violations: Vec::new(), actor_structs: collect_actor_structs(&file.items) };

    check_sibling_items(&file.items, &mut visitor.violations);
    visitor.visit_file(file);
    visitor.violations.sort_by_key(|v| (v.line, v.rule));
    visitor.violations
}

struct StyleVisitor {
    violations: Vec<Violation>,
    actor_structs: BTreeSet<String>,
}

impl<'ast> Visit<'ast> for StyleVisitor {
    fn visit_visibility(&mut self, vis: &'ast Visibility) {
        if let Visibility::Restricted(restricted) = vis {
            let line = restricted.pub_token.span().start().line;
            let scope = path_text(&restricted.path);
            let detail = format!("use `pub` or private instead of `pub({scope})`");
            self.violations.push(Violation { rule: Rule::RestrictedVisibility, line, detail });
        }

        visit::visit_visibility(self, vis);
    }

    fn visit_item_mod(&mut self, node: &'ast syn::ItemMod) {
        if let Some((_, items)) = &node.content {
            check_sibling_items(items, &mut self.violations);
            let nested_actors = collect_actor_structs(items);
            self.actor_structs.extend(nested_actors);
        }

        visit::visit_item_mod(self, node);
    }

    fn visit_item_impl(&mut self, node: &'ast ItemImpl) {
        check_sibling_impl_items(&node.items, &mut self.violations);
        visit::visit_item_impl(self, node);
    }

    fn visit_item_trait(&mut self, node: &'ast syn::ItemTrait) {
        check_sibling_trait_items(&node.items, &mut self.violations);
        visit::visit_item_trait(self, node);
    }

    fn visit_item_struct(&mut self, node: &'ast ItemStruct) {
        if self.actor_structs.contains(&node.ident.to_string()) {
            check_actor_struct_fields(node, &mut self.violations);
        }

        visit::visit_item_struct(self, node);
    }

    fn visit_expr_if(&mut self, node: &'ast ExprIf) {
        if is_let_chain(&node.cond) {
            let line = node.if_token.span().start().line;
            let detail = String::from("avoid `if let ... && ...` chains; extract first or split the check");
            self.violations.push(Violation { rule: Rule::ComplexGuard, line, detail });
        }

        visit::visit_expr_if(self, node);
    }

    fn visit_expr_while(&mut self, node: &'ast ExprWhile) {
        if is_let_chain(&node.cond) {
            let line = node.while_token.span().start().line;
            let detail = String::from("avoid `while let ... && ...` chains; extract first or split the check");
            self.violations.push(Violation { rule: Rule::ComplexGuard, line, detail });
        }

        visit::visit_expr_while(self, node);
    }

    fn visit_local(&mut self, node: &'ast Local) {
        if let Some(init) = &node.init {
            if let Some((else_token, _)) = &init.diverge {
                let let_line = node.let_token.span().start().line;
                let else_line = else_token.span().start().line;
                if let_line != else_line {
                    let detail =
                        String::from("multi-line `let ... else`; use a helper or `match` so guards stay single-line");
                    self.violations.push(Violation { rule: Rule::ComplexGuard, line: let_line, detail });
                }
            }
        }

        visit::visit_local(self, node);
    }
}

fn collect_actor_structs(items: &[Item]) -> BTreeSet<String> {
    let mut actors = BTreeSet::new();

    for item in items {
        let Item::Impl(item_impl) = item else {
            continue;
        };

        let is_actor = item_impl.attrs.iter().any(|attr| attr.path().is_ident("actor"));
        if !is_actor {
            continue;
        }

        if let Some(name) = type_head_ident(&item_impl.self_ty) {
            actors.insert(name);
        }
    }

    actors
}

fn check_actor_struct_fields(node: &ItemStruct, violations: &mut Vec<Violation>) {
    let fields: Vec<&Field> = match &node.fields {
        Fields::Named(named) => named.named.iter().collect(),
        Fields::Unnamed(unnamed) => unnamed.unnamed.iter().collect(),
        Fields::Unit => Vec::new(),
    };

    for field in fields {
        if !is_option_type(&field.ty) {
            continue;
        }

        let line = field.span().start().line;
        let field_name = field.ident.as_ref().map_or_else(|| String::from("<tuple>"), ToString::to_string);
        let detail =
            format!("actor `{}` field `{field_name}` uses `Option<...>`; model state with an enum", node.ident);
        violations.push(Violation { rule: Rule::OptionActorState, line, detail });
    }
}

fn check_sibling_items(items: &[Item], violations: &mut Vec<Violation>) {
    for pair in items.windows(2) {
        let prev = &pair[0];
        let next = &pair[1];
        if !item_has_braced_body(prev) {
            continue;
        }

        let prev_end = prev.span().end().line;
        let next_start = item_start_line(next);
        if next_start <= prev_end + 1 {
            let detail = String::from("add a blank line between sibling items");
            violations.push(Violation { rule: Rule::GluedItem, line: next_start, detail });
        }
    }
}

fn check_sibling_impl_items(items: &[ImplItem], violations: &mut Vec<Violation>) {
    for pair in items.windows(2) {
        let prev = &pair[0];
        let next = &pair[1];
        if !matches!(prev, ImplItem::Fn(_)) {
            continue;
        }

        let prev_end = prev.span().end().line;
        let next_start = impl_item_start_line(next);
        if next_start <= prev_end + 1 {
            let detail = String::from("add a blank line between sibling methods/items");
            violations.push(Violation { rule: Rule::GluedItem, line: next_start, detail });
        }
    }
}

fn check_sibling_trait_items(items: &[TraitItem], violations: &mut Vec<Violation>) {
    for pair in items.windows(2) {
        let prev = &pair[0];
        let next = &pair[1];
        let prev_has_body = match prev {
            TraitItem::Fn(func) => func.default.is_some(),
            _ => false,
        };
        if !prev_has_body {
            continue;
        }

        let prev_end = prev.span().end().line;
        let next_start = trait_item_start_line(next);
        if next_start <= prev_end + 1 {
            let detail = String::from("add a blank line between sibling trait methods");
            violations.push(Violation { rule: Rule::GluedItem, line: next_start, detail });
        }
    }
}

fn item_has_braced_body(item: &Item) -> bool {
    match item {
        Item::Fn(_) | Item::Impl(_) | Item::Trait(_) | Item::Enum(_) | Item::Union(_) => true,
        Item::Struct(node) => matches!(node.fields, Fields::Named(_)),
        Item::Mod(node) => node.content.is_some(),
        _ => false,
    }
}

fn first_attr_line(attrs: &[Attribute], fallback: usize) -> usize {
    attrs.iter().map(|attr| attr.span().start().line).min().map_or(fallback, |line| line.min(fallback))
}

fn item_start_line(item: &Item) -> usize {
    let fallback = item.span().start().line;
    let attrs = match item {
        Item::Const(n) => &n.attrs,
        Item::Enum(n) => &n.attrs,
        Item::ExternCrate(n) => &n.attrs,
        Item::Fn(n) => &n.attrs,
        Item::ForeignMod(n) => &n.attrs,
        Item::Impl(n) => &n.attrs,
        Item::Macro(n) => &n.attrs,
        Item::Mod(n) => &n.attrs,
        Item::Static(n) => &n.attrs,
        Item::Struct(n) => &n.attrs,
        Item::Trait(n) => &n.attrs,
        Item::TraitAlias(n) => &n.attrs,
        Item::Type(n) => &n.attrs,
        Item::Union(n) => &n.attrs,
        Item::Use(n) => &n.attrs,
        _ => return fallback,
    };

    first_attr_line(attrs, fallback)
}

fn impl_item_start_line(item: &ImplItem) -> usize {
    let fallback = item.span().start().line;
    let attrs = match item {
        ImplItem::Const(n) => &n.attrs,
        ImplItem::Fn(n) => &n.attrs,
        ImplItem::Type(n) => &n.attrs,
        ImplItem::Macro(n) => &n.attrs,
        _ => return fallback,
    };

    first_attr_line(attrs, fallback)
}

fn trait_item_start_line(item: &TraitItem) -> usize {
    let fallback = item.span().start().line;
    let attrs = match item {
        TraitItem::Const(n) => &n.attrs,
        TraitItem::Fn(n) => &n.attrs,
        TraitItem::Type(n) => &n.attrs,
        TraitItem::Macro(n) => &n.attrs,
        _ => return fallback,
    };

    first_attr_line(attrs, fallback)
}

fn is_let_chain(expr: &Expr) -> bool {
    let Expr::Binary(binary) = expr else {
        return false;
    };

    contains_let(&binary.left) || contains_let(&binary.right)
}

fn contains_let(expr: &Expr) -> bool {
    match expr {
        Expr::Let(_) => true,
        Expr::Binary(binary) => contains_let(&binary.left) || contains_let(&binary.right),
        Expr::Paren(paren) => contains_let(&paren.expr),
        _ => false,
    }
}

fn is_option_type(ty: &Type) -> bool {
    let Type::Path(type_path) = ty else {
        return false;
    };

    let Some(last) = type_path.path.segments.last() else {
        return false;
    };

    if last.ident != "Option" {
        return false;
    }

    match &last.arguments {
        PathArguments::AngleBracketed(args) => args.args.iter().any(|arg| matches!(arg, GenericArgument::Type(_))),
        _ => false,
    }
}

fn type_head_ident(ty: &Type) -> Option<String> {
    let Type::Path(type_path) = ty else {
        return None;
    };

    type_path.path.segments.last().map(|segment| segment.ident.to_string())
}

fn path_text(path: &syn::Path) -> String {
    let parts: Vec<String> = path.segments.iter().map(|seg| seg.ident.to_string()).collect();
    parts.join("::")
}

#[cfg(test)]
mod tests {
    use super::{Rule, scan_file};

    fn rules_in(source: &str) -> Vec<Rule> {
        let parsed = syn::parse_file(source).expect("valid Rust snippet");
        scan_file(&parsed).into_iter().map(|v| v.rule).collect()
    }

    #[test]
    fn flags_glued_methods_and_allows_grouped_uses_and_consts() {
        let glued = r"
            use std::fmt;
            use std::io;

            const A: u32 = 1;
            const B: u32 = 2;

            struct S;

            impl S {
                fn one(&self) {}
                fn two(&self) {}
            }
        ";

        assert_eq!(rules_in(glued), vec![Rule::GluedItem]);
    }

    #[test]
    fn flags_restricted_visibility_on_items_methods_and_fields() {
        let source = r"
            pub(crate) struct S {
                pub(super) field: u32,
            }

            impl S {
                pub(crate) fn helper(&self) -> u32 {
                    self.field
                }
            }
        ";

        assert_eq!(
            rules_in(source),
            vec![Rule::RestrictedVisibility, Rule::RestrictedVisibility, Rule::RestrictedVisibility]
        );
    }

    #[test]
    fn flags_let_chains_and_multiline_let_else_while_allowing_single_line() {
        let source = r"
            fn demo(a: Option<u32>, b: Option<u32>) -> u32 {
                let Some(x) = a else {
                    return 0;
                };

                let Some(y) =
                    b
                else {
                    return 0;
                };

                if let Some(z) = a && z > 1 {
                    return x + y + z;
                }

                x + y
            }
        ";

        assert_eq!(rules_in(source), vec![Rule::ComplexGuard, Rule::ComplexGuard]);
    }

    #[test]
    fn flags_option_fields_only_on_actor_state_structs() {
        let source = r"
            pub struct ToolInput {
                pub timeout_millis: Option<u32>,
            }

            pub struct MyActor {
                pending: Option<u64>,
                ready: bool,
            }

            #[actor(parent = Anywhere)]
            impl MyActor {}
        ";

        assert_eq!(rules_in(source), vec![Rule::OptionActorState]);
    }
}
