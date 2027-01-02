//! The items of the workspace's crates, read from each crate's root file through every module it declares.
//!
//! Every module is read whatever `#[cfg]` it is behind, but tests'. An item of a function's body, and one a macro
//! expands to, are not followed.

use crate::source::walk;
use std::fs;
use std::path::{Path, PathBuf};
use syn::{Attribute, Expr, ExprLit, Item, Lit, Meta};
use toml::{Table, Value};

/// One crate's root file, with the directory of the crate it belongs to, both absolute.
pub struct CrateRoot {
    pub directory: PathBuf,
    pub file: PathBuf,
}

/// A module's items still to read.
struct Pending {
    items: Vec<Item>,
    file: PathBuf,
    /// Where its out-of-line child modules are found.
    children: PathBuf,
    /// Where a child's `#[path]` starts: the file's own directory, or its `children` in a module written inline.
    beside: PathBuf,
}

/// The root file of every library and binary of each crate under `workspace`'s `crates/`, as its manifest names them:
/// every member's, and every guest's, which the workspace builds apart or leaves out.
pub fn crate_roots(workspace: &Path) -> Vec<CrateRoot> {
    let mut roots = Vec::new();
    for manifest in walk::manifests(&workspace.join("crates")) {
        let directory = manifest.parent().map(Path::to_path_buf).unwrap_or_default();
        let files = root_files(&directory, &table(&manifest));
        roots.extend(files.into_iter().map(|file| CrateRoot { directory: directory.clone(), file }));
    }

    roots
}

/// The root file of each library and binary of the crate in `directory`, whose manifest is `manifest`: those it gives a
/// `path`, and those cargo finds where it gives none.
fn root_files(directory: &Path, manifest: &Table) -> Vec<PathBuf> {
    let binaries = manifest.get("bin").and_then(Value::as_array).into_iter().flatten();
    let stated = manifest
        .get("lib")
        .into_iter()
        .chain(binaries)
        .filter_map(|target| target.get("path"))
        .filter_map(Value::as_str)
        .map(|path| directory.join(path));
    let found = ["src/lib.rs", "src/main.rs"].map(|file| directory.join(file));
    let named = fs::read_dir(directory.join("src/bin")).into_iter().flatten().flatten().map(|entry| {
        let path = entry.path();
        if path.is_dir() {
            return path.join("main.rs");
        }

        path
    });
    let mut files: Vec<PathBuf> = stated.chain(found).chain(named).filter(|path| path.is_file()).collect();
    files.sort();
    files.dedup();

    files
}

/// The manifest at `path`, parsed.
fn table(path: &Path) -> Table {
    let Ok(text) = fs::read_to_string(path) else {
        panic!("{} is read", path.display());
    };
    let Ok(table) = text.parse::<Table>() else {
        panic!("{} parses", path.display());
    };

    table
}

/// Hands `read` each item, outside test code, of the module tree of the crate whose root file is `root`, with the file
/// it is in, relative to `workspace`. A module is not handed over, but its items are.
///
/// A file holding none of `words` is read for its modules alone.
pub fn read_items(root: &Path, workspace: &Path, words: &[&str], mut read: impl FnMut(&Item, &str)) {
    let mut stack = vec![pending(root, words)];
    while let Some(Pending { items, file, children, beside }) = stack.pop() {
        let place = file.strip_prefix(workspace).unwrap_or(&file).display().to_string();
        for item in items.into_iter().filter(|item| !is_test_only_item(item)) {
            let Item::Mod(module) = item else {
                read(&item, &place);
                continue;
            };
            let name = module.ident.to_string();
            let next = if let Some((_, items)) = module.content {
                let below = children.join(name);
                Pending { items, file: file.clone(), children: below.clone(), beside: below }
            } else {
                pending(&module_file(&children, &beside, &name, &module.attrs), words)
            };
            stack.push(next);
        }
    }
}

/// The items of the file at `path`: none when it declares no module and holds none of `words`.
fn pending(path: &Path, words: &[&str]) -> Pending {
    let Ok(text) = fs::read_to_string(path) else {
        panic!("{} is read", path.display());
    };
    let declares = ["mod ", "mod\n", "mod\t"].iter().any(|word| text.contains(word));
    let holds = words.iter().any(|word| text.contains(word));
    let items = if declares || holds {
        let Ok(file) = syn::parse_file(&text) else {
            panic!("{} parses", path.display());
        };
        file.items
    } else {
        Vec::new()
    };
    let beside = path.parent().map(Path::to_path_buf).unwrap_or_default();

    Pending { items, file: path.to_path_buf(), children: own_directory(path), beside }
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

/// The file of the out-of-line module `name`: its `#[path]` from `beside` when it states one, else `name.rs` or
/// `name/mod.rs` in `children`.
fn module_file(children: &Path, beside: &Path, name: &str, attrs: &[Attribute]) -> PathBuf {
    let stated = attrs.iter().find(|attr| attr.path().is_ident("path"));
    if let Some(attr) = stated {
        let Meta::NameValue(value) = &attr.meta else {
            panic!("a `path` attribute is `path = \"…\"`");
        };
        let Expr::Lit(ExprLit { lit: Lit::Str(path), .. }) = &value.value else {
            panic!("a `path` attribute holds a string");
        };

        return beside.join(path.value());
    }

    let file = children.join(format!("{name}.rs"));
    if file.is_file() {
        return file;
    }

    children.join(name).join("mod.rs")
}

/// Whether `item` is built for tests alone: a `#[test]`, or an item behind a `cfg` that holds only for tests.
fn is_test_only_item(item: &Item) -> bool {
    match item {
        Item::Mod(module) => is_test_only(&module.attrs),
        Item::Fn(function) => {
            is_test_only(&function.attrs) || function.attrs.iter().any(|attr| attr.path().is_ident("test"))
        }
        Item::Impl(block) => is_test_only(&block.attrs),
        Item::Struct(declared) => is_test_only(&declared.attrs),
        Item::Enum(declared) => is_test_only(&declared.attrs),
        _ => false,
    }
}

/// Whether `attrs` hold `#[cfg(test)]` or `#[cfg(all(test, …))]`: what they are on is built for tests alone.
fn is_test_only(attrs: &[Attribute]) -> bool {
    attrs.iter().filter(|attr| attr.path().is_ident("cfg")).any(|attr| {
        let Meta::List(list) = &attr.meta else {
            return false;
        };
        let condition = list.tokens.to_string();

        condition == "test" || condition.starts_with("all (test ,") || condition.starts_with("all(test,")
    })
}

#[cfg(test)]
mod tests {
    use super::is_test_only;
    use syn::parse_quote;

    #[test]
    fn only_a_cfg_that_holds_for_tests_alone_is_test_code() {
        // Catches a `cfg` taken for a test's because it holds the word: what `not(test)` or a feature gates ships, and
        // every check over these items would pass over it.
        assert!(is_test_only(&[parse_quote!(#[cfg(test)])]));
        assert!(is_test_only(&[parse_quote!(#[cfg(all(test, feature = "host"))])]));

        assert!(!is_test_only(&[parse_quote!(#[cfg(not(test))])]));
        assert!(!is_test_only(&[parse_quote!(#[cfg(feature = "testing")])]));
        assert!(!is_test_only(&[parse_quote!(#[cfg(any(test, feature = "harness"))])]));
    }
}
