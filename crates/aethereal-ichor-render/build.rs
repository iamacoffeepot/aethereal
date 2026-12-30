//! Links the stage's shaders in `shaders/` with the renderer's shared pieces, so that every build of the crate holds
//! them as text, a guest's too. With the `host` feature it also packages them as the WESL package
//! `aethereal_ichor_render` for the build scripts of programs that draw into the stage (ADR-0030, ICDR-0001), and with
//! `bundled` it compiles the guest whose stage a test draws.

#![allow(clippy::print_stdout, reason = "build scripts emit cargo:: directives to stdout")]

use aethereal_render::shaders::PACKAGE;
use std::error::Error;
use wesl::Compiler;
#[cfg(feature = "host")]
use {wesl::PackageBuilder, wesl_core::StaticPackage};

/// The modules that hold a program's or an effect's entry points.
const PROGRAMS: [&str; 10] =
    ["casts", "census", "surfaces", "veils", "inked", "glare", "soften", "glow", "halo", "compose"];

/// The renderer's pieces as the packager names a dependency: by its crate's identifier, which `PACKAGE` has with a dash.
#[cfg(feature = "host")]
static PIECES: StaticPackage =
    StaticPackage { crate_name: "aethereal_render", root: PACKAGE.root, dependencies: PACKAGE.dependencies };

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo::rerun-if-changed=shaders");
    let mut compiler = Compiler::default();
    compiler.options.dependencies.push(&PACKAGE);
    // `wesl` links the modules in a hash map's order, and lists a package's in a hash set's, another each run. Both are
    // compiled into this crate, so they are written in an order of their own: otherwise each build makes another crate,
    // which a compiler cache never holds. The order of a WGSL module's declarations means nothing.
    for program in PROGRAMS {
        let mut linked = compiler.compile(format!("shaders/{program}.wesl"))?;
        linked.syntax.global_declarations.sort_by_cached_key(ToString::to_string);
        linked.write_artifact(program);
    }

    #[cfg(feature = "host")]
    {
        let mut package =
            PackageBuilder::new("aethereal_ichor_render").add_package(&PIECES).scan_root("shaders")?.validate()?;
        package.root.submodules.sort_by(|one, other| one.name.cmp(&other.name));
        package.build_artifact()?;
    }

    let guest = aethereal_guest_build::build_crate_if_bundled(
        "guests/stage/Cargo.toml",
        "aethereal_guest_ichor_stage",
        &["shaders", "../aethereal-render/shaders"],
    );
    if let Some(wasm) = guest {
        println!("cargo::rustc-env=AETHEREAL_GUEST_ICHOR_STAGE={}", wasm.display());
    }

    Ok(())
}
