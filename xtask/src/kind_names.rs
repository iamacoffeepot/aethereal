//! No two kinds with no type parameters share a name across the workspace's programs, and no kind's layout hangs on a
//! feature (ADR-0006).
//!
//! Checked in xtask's suite, which every selection runs ([`crate::affected::select::WORKSPACE_SCANNERS`]), since a
//! change to any package can add the second kind.
//!
//! A reference names a kind with no parameters by its name alone, so the name must stand for that kind in every build.
//! Nothing gathers a program's kinds as it starts, so this test reads what declares them: every `#[kind(name = "…")]`
//! on a struct or enum with no parameters, in the libraries and binaries of the workspace's members, the code every
//! program is built from. Test code (`#[cfg(test)]` modules and items) is left out, as are examples and test fixtures,
//! which are programs of their own. A kind declared by a macro's expansion, or by a hand-written `impl Kind`, is not
//! seen: the latter is keyed by its id.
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

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use syn::parse::ParseStream;
use syn::visit::{self, Visit};
use syn::{Attribute, Expr, ExprLit, Fields, Generics, Item, ItemEnum, ItemStruct, Lit, LitStr, Meta};

#[test]
fn no_two_kinds_without_parameters_share_a_name() {
    // Catches a second kind declared under a name already given to one: a reference to either would be read as the
    // other's, whatever their layouts.
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut declared: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for root in crate_roots(&workspace) {
        for (name, at) in kinds_under(&root, &workspace) {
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
        for (declared, place) in declared_under(&root, &workspace) {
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

/// The root file of every library and binary of the workspace's members.
fn crate_roots(workspace: &Path) -> Vec<PathBuf> {
    let Ok(crates) = fs::read_dir(workspace.join("crates")) else {
        panic!("the workspace has a `crates` directory");
    };
    let mut roots = Vec::new();
    for entry in crates.flatten() {
        let source = entry.path().join("src");
        let entries = ["lib.rs", "main.rs"].map(|file| source.join(file));
        roots.extend(entries.into_iter().filter(|path| path.is_file()));
        let Ok(binaries) = fs::read_dir(source.join("bin")) else {
            continue;
        };
        for binary in binaries.flatten() {
            let path = binary.path();
            let nested = path.join("main.rs");
            let root = if path.is_dir() {
                nested
            } else {
                path
            };
            roots.push(root);
        }
    }
    roots.sort();

    roots
}

/// A module's items still to read, and the directory its out-of-line child modules are found in.
struct Pending {
    items: Vec<Item>,
    children: PathBuf,
    file: PathBuf,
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
    let mut stack = vec![pending(root, own_directory(root))];
    while let Some(Pending { items, children, file }) = stack.pop() {
        let place = file.strip_prefix(workspace).unwrap_or(&file).display().to_string();
        for item in items {
            match item {
                Item::Mod(module) if is_test_only(&module.attrs) => {}
                Item::Mod(module) => {
                    let name = module.ident.to_string();
                    let below = children.join(&name);
                    let next = if let Some((_, items)) = module.content {
                        Pending { items, children: below, file: file.clone() }
                    } else {
                        let path = module_file(&children, &name, &module.attrs);
                        pending(&path, own_directory(&path))
                    };
                    stack.push(next);
                }
                Item::Struct(declared) if !is_test_only(&declared.attrs) => {
                    found.push((Declared::Struct(declared), place.clone()));
                }
                Item::Enum(declared) if !is_test_only(&declared.attrs) => {
                    found.push((Declared::Enum(declared), place.clone()));
                }
                _ => {}
            }
        }
    }

    found
}

/// The items of the file at `path`, its child modules found in `children`.
fn pending(path: &Path, children: PathBuf) -> Pending {
    let Ok(text) = fs::read_to_string(path) else {
        panic!("{} is read", path.display());
    };
    let relevant = text.contains("mod ")
        || text.contains("mod\n")
        || text.contains("mod\t")
        || text.contains("kind")
        || text.contains("Plain")
        || text.contains("Bound");
    if !relevant {
        return Pending { items: Vec::new(), children, file: path.to_path_buf() };
    }
    let parsed = syn::parse_file(&text);
    let Ok(file) = parsed else {
        panic!("{} parses", path.display());
    };

    Pending { items: file.items, children, file: path.to_path_buf() }
}

/// Where the out-of-line children of the module in the file at `path` are: its own directory for a `lib.rs`, `main.rs`,
/// or `mod.rs`, and a directory named for it beside it otherwise.
fn own_directory(path: &Path) -> PathBuf {
    let parent = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let stem = path.file_stem().and_then(|stem| stem.to_str()).unwrap_or_default();
    let owns_its_directory = matches!(stem, "lib" | "main" | "mod");
    if owns_its_directory {
        return parent;
    }

    parent.join(stem)
}

/// The file of the out-of-line module `name`, in `children`: its `#[path]` when it states one, else `name.rs` or
/// `name/mod.rs`.
fn module_file(children: &Path, name: &str, attrs: &[Attribute]) -> PathBuf {
    let stated = attrs.iter().find(|attr| attr.path().is_ident("path"));
    if let Some(attr) = stated {
        let Meta::NameValue(value) = &attr.meta else {
            panic!("a `path` attribute is `path = \"…\"`");
        };
        let Expr::Lit(ExprLit { lit: Lit::Str(path), .. }) = &value.value else {
            panic!("a `path` attribute holds a string");
        };
        let parent = children.parent().map(Path::to_path_buf).unwrap_or_default();

        return parent.join(path.value());
    }

    let file = children.join(format!("{name}.rs"));
    if file.is_file() {
        return file;
    }

    children.join(name).join("mod.rs")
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

/// Whether `attrs` hold `#[cfg(test)]` or `#[cfg(all(test, …))]`: the item is built for tests alone.
fn is_test_only(attrs: &[Attribute]) -> bool {
    attrs.iter().filter(|attr| attr.path().is_ident("cfg")).any(|attr| {
        let Meta::List(list) = &attr.meta else {
            return false;
        };
        let condition = list.tokens.to_string();

        condition == "test" || condition.starts_with("all (test ,") || condition.starts_with("all(test,")
    })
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

    // Map Rust type identifier -> kind name(s) across all non-test workspace kinds.
    let mut ident_to_kinds: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for root in crate_roots(&workspace) {
        for (name, place) in kinds_under(&root, &workspace) {
            if let Some(ident) = place.rsplit_once('(').and_then(|(_, rest)| rest.strip_suffix(')')) {
                ident_to_kinds.entry(ident.to_owned()).or_default().push(name);
            }
        }
    }

    let mut missing = Vec::new();
    let mut checked = 0_usize;
    for root in crate_roots(&workspace) {
        for (event_ident, where_at) in subscribed_on_events_under(&root, &workspace) {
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

    let mut violations = Vec::new();
    for root in &roots {
        collect_raw_kind_key_violations_under(root, &workspace, &mut violations);
    }

    assert!(
        violations.is_empty(),
        "raw `entry.kind_key` field access found in Bloomery consumers (use `#[view]`/`#[reactor]` `#[on]` or `entry.dispatch(&schemas)` instead):\n{}",
        violations.join("\n")
    );
}

fn subscribed_on_events_under(root: &Path, workspace: &Path) -> Vec<(String, String)> {
    let mut found = Vec::new();
    let mut stack = vec![(root.to_path_buf(), own_directory(root))];
    while let Some((file, children)) = stack.pop() {
        let Ok(source) = fs::read_to_string(&file) else {
            continue;
        };
        let Ok(parsed) = syn::parse_file(&source) else {
            continue;
        };
        let relative = file.strip_prefix(workspace).unwrap_or(&file).display().to_string();
        collect_on_events_in_items(&parsed.items, &children, &relative, &mut stack, &mut found);
    }
    found
}

fn collect_on_events_in_items(
    items: &[Item],
    children: &Path,
    relative: &str,
    stack: &mut Vec<(PathBuf, PathBuf)>,
    found: &mut Vec<(String, String)>,
) {
    for item in items {
        match item {
            Item::Mod(module) if !is_test_only(&module.attrs) => {
                if let Some((_, inner)) = &module.content {
                    let sub = children.join(module.ident.to_string());
                    collect_on_events_in_items(inner, &sub, relative, stack, found);
                } else {
                    let child = module_file(children, &module.ident.to_string(), &module.attrs);
                    let grand = own_directory(&child);
                    stack.push((child, grand));
                }
            }
            Item::Impl(imp) if !is_test_only(&imp.attrs) && has_view_or_reactor_attr(&imp.attrs) => {
                for impl_item in &imp.items {
                    let syn::ImplItem::Fn(func) = impl_item else {
                        continue;
                    };
                    if !has_event_on_attr(&func.attrs) {
                        continue;
                    }
                    let first_ty = func.sig.inputs.iter().find_map(|arg| match arg {
                        syn::FnArg::Typed(pat_ty) => Some(&*pat_ty.ty),
                        syn::FnArg::Receiver(_) => None,
                    });
                    if let Some(ident) = first_ty.and_then(last_type_ident) {
                        found.push((ident, format!("{relative}::{}", func.sig.ident)));
                    }
                }
            }
            _ => {}
        }
    }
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

fn collect_raw_kind_key_violations_under(root: &Path, workspace: &Path, violations: &mut Vec<String>) {
    let mut stack = vec![(root.to_path_buf(), own_directory(root))];
    while let Some((file, children)) = stack.pop() {
        let Ok(source) = fs::read_to_string(&file) else {
            continue;
        };
        let Ok(parsed) = syn::parse_file(&source) else {
            continue;
        };
        let relative = file.strip_prefix(workspace).unwrap_or(&file).display().to_string();
        // The SQLite journal vault itself persists and hydrates `Entry::kind_key` columns directly.
        if relative.starts_with("crates/aethereal-chassis-bloomery/src/host/journal/") {
            continue;
        }
        let mut visitor = RawKindKeyVisitor { found: false };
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
        if visitor.found {
            violations.push(relative);
        }
    }
}

struct RawKindKeyVisitor {
    found: bool,
}

impl<'ast> Visit<'ast> for RawKindKeyVisitor {
    fn visit_item_mod(&mut self, node: &'ast syn::ItemMod) {
        if !is_test_only(&node.attrs) {
            visit::visit_item_mod(self, node);
        }
    }

    fn visit_expr_field(&mut self, node: &'ast syn::ExprField) {
        if let syn::Member::Named(ident) = &node.member {
            if ident == "kind_key" {
                self.found = true;
            }
        }
        visit::visit_expr_field(self, node);
    }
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
