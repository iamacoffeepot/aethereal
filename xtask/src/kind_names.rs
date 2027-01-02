//! No two kinds with no type parameters share a name across the workspace's programs, and no kind's layout hangs on a
//! feature (ADR-0006).
//!
//! Checked in xtask's suite, which every selection runs ([`crate::affected::select::WORKSPACE_SCANNERS`]), since a
//! change to any package can add the second kind.
//!
//! A reference names a kind with no parameters by its name alone, so the name must stand for that kind in every build.
//! Nothing gathers a program's kinds as it starts, so this test reads what declares them: every `#[kind(name = "…")]`
//! on a struct or enum with no parameters, in the libraries and binaries of every crate under `crates/`, the
//! workspace's members and the guests built apart from it alike, the code every program is built from. Test code
//! (`#[cfg(test)]` modules and items) is left out, as are examples and integration tests, which are programs of their
//! own. A kind declared by a macro's expansion, or by a hand-written `impl Kind`, is not seen: the latter is keyed by
//! its id.
//!
//! The walk reads every module whatever `#[cfg]` it is behind, but tests', so two structs that declare one name in
//! modules a feature picks between, such as a `host` root and a guest's stand-in for it, are two kinds that share it.
//!
//! A kind's id is its name and its layout, so a type whose layout is data, one that derives `Plain` or `Bound` or
//! declares a `#[kind]`, has the one layout in every build: no field or variant of it is behind a `#[cfg]` or a
//! `#[cfg_attr]`. What a feature keeps out of a build is a whole item that is no kind: a derive such as `Bootstrap`, a
//! handler, or a resource a `Handle` holds, whose layout is its ticket whatever it holds.
//!
//! A kind written `#[aethereal_data::kind(name = "…", erase(without = "…"))]` is one declaration, read as the derive's
//! own `#[kind(name = "…")]` is: the attribute writes the type twice, as written and erased, each behind its `cfg`, but
//! both from the one field list read here, laid out alike as only what a `Handle`, `Given`, `Held`, or `ActorRef`
//! wraps differs between them. Its fields are held to the same rule, so no field of it hangs on a feature by hand.

use crate::guest_graphs::guests;
use crate::source::modules::{crate_roots, read_items};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use syn::parse::ParseStream;
use syn::visit::{self, Visit};
use syn::{Attribute, Fields, FnArg, Generics, ImplItem, Item, ItemEnum, ItemImpl, ItemStruct, LitStr, Meta};

/// The test guests built twice from one source, each build declaring its own of two kinds that share a name, to test one
/// taking over from the other: a name such a guest repeats counts once.
const TWINS: [&str; 2] = ["crates/aethereal-chassis-headless/guests/echo", "crates/aethereal-daemons/guests/sample"];

#[test]
fn every_guest_s_kinds_are_read() {
    // Catches a guest the walk does not reach, as every one a list of `crates/*/src` misses: no check here would hold
    // of the kinds it declares.
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let read: BTreeSet<PathBuf> = crate_roots(&workspace).into_iter().map(|root| root.directory).collect();
    let missed: Vec<PathBuf> = guests(&workspace).into_iter().filter(|guest| !read.contains(guest)).collect();

    assert!(missed.is_empty(), "guests whose sources are not read: {missed:?}");
}

#[test]
fn no_two_kinds_without_parameters_share_a_name() {
    // Catches a second kind declared under a name already given to one: a reference to either would be read as the
    // other's, whatever their layouts.
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut declared: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for root in crate_roots(&workspace) {
        let mut kinds = kinds_under(&root.file, &workspace);
        let builds_twins = TWINS.iter().any(|guest| root.directory == workspace.join(guest));
        if builds_twins {
            kinds.sort();
            kinds.dedup_by(|second, first| second.0 == first.0);
        }
        for (name, at) in kinds {
            declared.entry(name).or_default().push(at);
        }
    }

    let shared: Vec<String> = declared
        .iter()
        .filter(|(_, places)| places.len() > 1)
        .map(|(name, places)| format!("{name}: {}", places.join(", ")))
        .collect();
    assert!(!declared.is_empty(), "the workspace declares kinds");
    assert!(shared.is_empty(), "kinds that share a name:\n{}", shared.join("\n"));
}

#[test]
fn no_field_or_variant_of_a_kind_hangs_on_a_feature() {
    // Catches a field or variant of a kind's type kept out of some builds: the kind's layout, and so its id, would differ
    // between them, and a guest built without the feature would name a kind its host never spawned.
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut gated = Vec::new();
    let mut seen = 0_usize;
    for root in crate_roots(&workspace) {
        for (declared, place) in declared_under(&root.file, &workspace) {
            if !declared.is_data() {
                continue;
            }
            seen += 1;
            gated.extend(declared.gated().into_iter().map(|member| format!("{place}: {member}")));
        }
    }

    assert!(seen > 0, "the workspace declares kinds");
    assert!(gated.is_empty(), "fields or variants of kinds behind a `cfg`:\n{}", gated.join("\n"));
}

/// A struct or enum declared outside test code.
enum Declared {
    Struct(ItemStruct),
    Enum(ItemEnum),
}

impl Declared {
    /// Its attributes.
    fn attrs(&self) -> &[Attribute] {
        match self {
            Self::Struct(declared) => &declared.attrs,
            Self::Enum(declared) => &declared.attrs,
        }
    }

    /// Its parameters.
    const fn generics(&self) -> &Generics {
        match self {
            Self::Struct(declared) => &declared.generics,
            Self::Enum(declared) => &declared.generics,
        }
    }

    /// Its name.
    const fn ident(&self) -> &syn::Ident {
        match self {
            Self::Struct(declared) => &declared.ident,
            Self::Enum(declared) => &declared.ident,
        }
    }

    /// Whether its layout is data: it derives `Plain` or `Bound`, in every build or in some, or declares a kind.
    fn is_data(&self) -> bool {
        self.attrs().iter().any(|attr| {
            let path = attr.path();
            let is_derive = path.is_ident("derive") || path.is_ident("cfg_attr");
            let Meta::List(list) = &attr.meta else {
                return is_kind(attr);
            };
            let idents = idents_of(&list.tokens);
            let derives_data = idents.iter().any(|ident| ident == "Plain" || ident == "Bound");
            let derives = path.is_ident("derive") || idents.iter().any(|ident| ident == "derive");

            is_kind(attr) || (is_derive && derives && derives_data)
        })
    }

    /// Each field or variant of it behind a `#[cfg]` or a `#[cfg_attr]`, named for where it is.
    fn gated(&self) -> Vec<String> {
        let ident = self.ident();
        let mut gated = Vec::new();
        match self {
            Self::Struct(declared) => gated.extend(gated_fields(&declared.fields, &ident.to_string())),
            Self::Enum(declared) => {
                for variant in &declared.variants {
                    let at = format!("{ident}::{}", variant.ident);
                    if is_gated(&variant.attrs) {
                        gated.push(at.clone());
                    }
                    gated.extend(gated_fields(&variant.fields, &at));
                }
            }
        }

        gated
    }
}

/// Each of `fields`, of what `at` names, behind a `#[cfg]` or a `#[cfg_attr]`, named for where it is.
fn gated_fields(fields: &Fields, at: &str) -> Vec<String> {
    fields
        .iter()
        .enumerate()
        .filter(|(_, field)| is_gated(&field.attrs))
        .map(|(index, field)| {
            let name = field.ident.as_ref().map_or_else(|| index.to_string(), ToString::to_string);
            format!("{at}.{name}")
        })
        .collect()
}

/// Whether `attrs` hold a `#[cfg]` or a `#[cfg_attr]`.
fn is_gated(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|attr| attr.path().is_ident("cfg") || attr.path().is_ident("cfg_attr"))
}

/// Every word of `tokens`, written out: each identifier, however deep in its groups.
fn idents_of(tokens: &impl ToString) -> Vec<String> {
    tokens
        .to_string()
        .split(|character: char| !character.is_alphanumeric() && character != '_')
        .filter(|word| !word.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Each kind with no parameters declared in the module tree of the crate whose root file is `root`, with where it is
/// declared in `workspace`, outside test code.
fn kinds_under(root: &Path, workspace: &Path) -> Vec<(String, String)> {
    declared_under(root, workspace)
        .into_iter()
        .filter_map(|(declared, place)| kind_of(declared.attrs(), declared.generics(), declared.ident(), &place))
        .collect()
}

/// Each struct and enum declared in the module tree of the crate whose root file is `root`, with the file it is
/// declared in, in `workspace`, outside test code: in every module, whatever `#[cfg]` it is behind, but tests'.
fn declared_under(root: &Path, workspace: &Path) -> Vec<(Declared, String)> {
    let mut found = Vec::new();
    read_items(root, workspace, &["kind", "Plain", "Bound"], |item, place| match item {
        Item::Struct(declared) => found.push((Declared::Struct(declared.clone()), place.to_owned())),
        Item::Enum(declared) => found.push((Declared::Enum(declared.clone()), place.to_owned())),
        _ => {}
    });

    found
}

/// The name a type declares with `#[kind(name = "…")]`, with where, when it has no parameters and is not test code.
fn kind_of(attrs: &[Attribute], generics: &Generics, ident: &syn::Ident, file: &str) -> Option<(String, String)> {
    if !generics.params.is_empty() {
        return None;
    }
    let name = attrs.iter().filter(|attr| is_kind(attr)).find_map(name_of)?;

    Some((name.value(), format!("{file} ({ident})")))
}

/// Whether `attr` declares a kind: the derives' own `#[kind(…)]`, or the attribute `#[aethereal_data::kind(…)]`.
fn is_kind(attr: &Attribute) -> bool {
    let path = attr.path();
    let segments: Vec<String> = path.segments.iter().map(|segment| segment.ident.to_string()).collect();

    path.is_ident("kind") || segments == ["aethereal_data", "kind"]
}

/// The name literal of a `#[kind("…")]` or `#[kind(name = "…")]`, beside an `erase(without = "…")` when the attribute
/// writes one.
fn name_of(attr: &Attribute) -> Option<LitStr> {
    attr.parse_args_with(parse_kind_name).ok().flatten()
}

/// Parses the name literal out of `#[kind(…)]` arguments, ignoring any `erase(without = "…")` clause.
fn parse_kind_name(input: ParseStream<'_>) -> syn::Result<Option<LitStr>> {
    let mut name = None;

    while !input.is_empty() {
        if input.peek(LitStr) {
            name = Some(input.parse::<LitStr>()?);
        } else {
            let ident: syn::Ident = input.parse()?;
            if ident == "name" {
                let _eq: syn::Token![=] = input.parse()?;
                name = Some(input.parse::<LitStr>()?);
            } else {
                // What `erase` holds names a feature, not the kind.
                let content;
                syn::parenthesized!(content in input);
                let _inner: syn::Ident = content.parse()?;
                let _eq: syn::Token![=] = content.parse()?;
                let _feature: LitStr = content.parse()?;
            }
        }
        if !input.is_empty() {
            let _comma: syn::Token![,] = input.parse()?;
        }
    }

    Ok(name)
}

#[test]
fn an_erased_kind_is_read_by_its_name() {
    // Catches an erased kind the walk does not read, whose name a second kind could then take unseen.
    let declared: ItemStruct = syn::parse_quote! {
        #[aethereal_data::kind(name = "aether.render", erase(without = "host"))]
        #[derive(Bound)]
        pub struct Renderer {
            gpu: Handle<Gpu>,
        }
    };
    let found = kind_of(&declared.attrs, &declared.generics, &declared.ident, "rendering.rs");

    assert_eq!(found, Some((String::from("aether.render"), String::from("rendering.rs (Renderer)"))));
    assert!(Declared::Struct(declared).is_data());
}

#[test]
fn shorthand_kind_names_are_read_with_and_without_erase() {
    // Catches `#[kind("…")]` and `#[aethereal_data::kind("…", erase(without = "…"))]` slipping past the workspace
    // kind-name uniqueness scanner.
    let plain: ItemStruct = syn::parse_quote! {
        #[derive(Plain)]
        #[kind("aether.short")]
        pub struct Short;
    };
    let erased: ItemStruct = syn::parse_quote! {
        #[aethereal_data::kind("aether.short.erased", erase(without = "host"))]
        #[derive(Bound)]
        pub struct ShortErased {
            gpu: Handle<Gpu>,
        }
    };

    assert_eq!(
        kind_of(&plain.attrs, &plain.generics, &plain.ident, "short.rs"),
        Some((String::from("aether.short"), String::from("short.rs (Short)")))
    );
    assert_eq!(
        kind_of(&erased.attrs, &erased.generics, &erased.ident, "short.rs"),
        Some((String::from("aether.short.erased"), String::from("short.rs (ShortErased)")))
    );
}

#[test]
fn every_subscribed_journal_event_is_enrolled_in_schema_ledger() {
    // Catches a new `#[view]` / `#[reactor]` `#[on]` event subscription added without enrolling its kind in
    // `crates/aethereal-chassis-bloomery/schemas/journal-kinds.json` (ADR-0063, ADR-0065).
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let ledger_path = workspace.join("crates/aethereal-chassis-bloomery/schemas/journal-kinds.json");
    let ledger_text = fs::read_to_string(&ledger_path)
        .expect("crates/aethereal-chassis-bloomery/schemas/journal-kinds.json must exist");

    // Each kind's names by its type's identifier, and each event handled, read in one walk.
    let mut ident_to_kinds: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut subscribed = Vec::new();
    for root in crate_roots(&workspace) {
        read_items(&root.file, &workspace, &["kind", "view", "reactor"], |item, place| {
            let (attrs, generics, ident) = match item {
                Item::Struct(declared) => (&declared.attrs, &declared.generics, &declared.ident),
                Item::Enum(declared) => (&declared.attrs, &declared.generics, &declared.ident),
                Item::Impl(block) => {
                    subscribed.extend(subscribed_on_events(block, place));
                    return;
                }
                _ => return,
            };
            if let Some((name, _)) = kind_of(attrs, generics, ident, place) {
                ident_to_kinds.entry(ident.to_string()).or_default().push(name);
            }
        });
    }

    let mut missing = Vec::new();
    let mut checked = 0_usize;
    for (event_ident, where_at) in subscribed {
        let Some(kind_names) = ident_to_kinds.get(&event_ident) else {
            missing.push(format!("{where_at}: subscribed event `{event_ident}` has no `#[kind]` declaration"));
            continue;
        };
        checked += 1;
        let enrolled = kind_names.iter().any(|name| {
            ledger_text.contains(&format!("\"kind_name\":\"{name}\""))
                || ledger_text.contains(&format!("\"kind_name\": \"{name}\""))
        });
        if !enrolled {
            missing.push(format!(
                "{where_at}: subscribed event `{event_ident}` ({}) is missing from schemas/journal-kinds.json",
                kind_names.join(", ")
            ));
        }
    }

    assert!(checked >= 20, "expected at least 20 #[on] journal event handlers across workspace, found {checked}");
    assert!(missing.is_empty(), "unenrolled subscribed journal events:\n{}", missing.join("\n"));
}

#[test]
fn no_raw_entry_kind_key_dispatch_in_bloomery_consumers() {
    // Catches host-side or guest-side Bloomery journal consumers bypassing `#[view]`/`#[reactor]` `#[on]` or
    // `Entry::dispatch` with raw `entry.kind_key` checks (ADR-0063, ADR-0065).
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let roots = [
        workspace.join("crates/aethereal-chassis-bloomery/src/lib.rs"),
        workspace.join("crates/aethereal-chassis-bloomery/guests/views/src/lib.rs"),
        workspace.join("crates/aethereal-chassis-bloomery/guests/reactors/src/lib.rs"),
    ];

    let mut violations = BTreeSet::new();
    for root in &roots {
        read_items(root, &workspace, &["kind_key"], |item, place| {
            // The SQLite journal vault itself persists and hydrates `Entry::kind_key` columns directly.
            if place.starts_with("crates/aethereal-chassis-bloomery/src/host/journal/") {
                return;
            }
            let mut visitor = RawKindKeyVisitor { found: false };
            visit::visit_item(&mut visitor, item);
            if visitor.found {
                violations.insert(place.to_owned());
            }
        });
    }

    assert!(
        violations.is_empty(),
        "raw `entry.kind_key` field access found in Bloomery consumers (use `#[view]`/`#[reactor]` `#[on]` or `entry.dispatch(&schemas)` instead):\n{}",
        violations.into_iter().collect::<Vec<_>>().join("\n")
    );
}

/// Each event `block` takes with `#[on]`, by its type's name, with the handler that takes it, in the file at `place`:
/// none when it is no `#[view]` or `#[reactor]`.
fn subscribed_on_events(block: &ItemImpl, place: &str) -> Vec<(String, String)> {
    if !has_view_or_reactor_attr(&block.attrs) {
        return Vec::new();
    }
    let handlers = block.items.iter().filter_map(|member| match member {
        ImplItem::Fn(function) if has_event_on_attr(&function.attrs) => Some(&function.sig),
        _ => None,
    });

    handlers
        .filter_map(|signature| {
            let event = signature.inputs.iter().find_map(|argument| match argument {
                FnArg::Typed(typed) => last_type_ident(&typed.ty),
                FnArg::Receiver(_) => None,
            });

            Some((event?, format!("{place}::{}", signature.ident)))
        })
        .collect()
}

fn has_view_or_reactor_attr(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|attr| {
        let last = attr.path().segments.last().map(|seg| seg.ident.to_string());
        matches!(last.as_deref(), Some("view" | "reactor"))
    })
}

fn has_event_on_attr(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|attr| attr.path().is_ident("on") && matches!(attr.meta, Meta::Path(_)))
}

fn last_type_ident(ty: &syn::Type) -> Option<String> {
    match ty {
        syn::Type::Reference(reference) => last_type_ident(&reference.elem),
        syn::Type::Path(path) => path.path.segments.last().map(|seg| seg.ident.to_string()),
        _ => None,
    }
}

struct RawKindKeyVisitor {
    found: bool,
}

impl<'ast> Visit<'ast> for RawKindKeyVisitor {
    fn visit_expr_field(&mut self, node: &'ast syn::ExprField) {
        if let syn::Member::Named(ident) = &node.member {
            if ident == "kind_key" {
                self.found = true;
            }
        }
        visit::visit_expr_field(self, node);
    }
}
