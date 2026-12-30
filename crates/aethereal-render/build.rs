//! Packages the shared shader pieces in `shaders/` as the WESL package `aethereal_render`, for the build scripts of
//! the programs that import them (ADR-0030).

#[cfg(feature = "shaders")]
use std::error::Error;

#[cfg(feature = "shaders")]
fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo::rerun-if-changed=shaders");
    let mut package = wesl::PackageBuilder::new("aethereal_render").scan_root("shaders")?.validate()?;
    // `wesl` lists the modules in a hash set's order, another each run. What is written is compiled into this crate, so
    // each build would make another crate, and a compiler cache would hold neither it nor anything that depends on it.
    package.root.submodules.sort_by(|one, other| one.name.cmp(&other.name));
    package.build_artifact()?;

    Ok(())
}

#[cfg(not(feature = "shaders"))]
fn main() {}
