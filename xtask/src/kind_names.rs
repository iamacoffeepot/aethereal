//! No two kinds with no type parameters share a name across the workspace's programs (ADR-0006).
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

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use syn::{Attribute, Expr, ExprLit, Generics, Item, Lit, LitStr, Meta};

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

/// Each kind with no parameters declared in the module tree of the crate whose root file is `root`, with where it is
/// declared in `workspace`, outside test code.
fn kinds_under(root: &Path, workspace: &Path) -> Vec<(String, String)> {
    let mut found = Vec::new();
    let mut stack = vec![pending(root, own_directory(root))];
    while let Some(Pending { items, children, file }) = stack.pop() {
        let place = file.strip_prefix(workspace).unwrap_or(&file).to_path_buf();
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
                Item::Struct(declared) => {
                    found.extend(kind_of(&declared.attrs, &declared.generics, &declared.ident, &place));
                }
                Item::Enum(declared) => {
                    found.extend(kind_of(&declared.attrs, &declared.generics, &declared.ident, &place));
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
fn kind_of(attrs: &[Attribute], generics: &Generics, ident: &syn::Ident, file: &Path) -> Option<(String, String)> {
    let skipped = is_test_only(attrs) || !generics.params.is_empty();
    if skipped {
        return None;
    }
    let name = attrs.iter().filter(|attr| attr.path().is_ident("kind")).find_map(name_of)?;

    Some((name.value(), format!("{} ({ident})", file.display())))
}

/// The name literal of a `#[kind(name = "…")]`.
fn name_of(attr: &Attribute) -> Option<LitStr> {
    let mut name = None;
    let parsed = attr.parse_nested_meta(|meta| {
        name = Some(meta.value()?.parse::<LitStr>()?);
        Ok(())
    });

    parsed.ok().and(name)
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
