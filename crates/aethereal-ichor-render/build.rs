//! Links the stage's shaders in `shaders/` with the renderer's shared pieces, and packages them as the WESL package
//! `aethereal_ichor_render` for the build scripts of programs that draw into the stage (ADR-0030, ICDR-0001).

#[cfg(feature = "host")]
use {
    aethereal_render::shaders::PACKAGE,
    std::error::Error,
    wesl::{Compiler, PackageBuilder},
    wesl_core::StaticPackage,
};

/// The modules that hold a program's or an effect's entry points.
#[cfg(feature = "host")]
const PROGRAMS: [&str; 10] =
    ["casts", "census", "surfaces", "veils", "inked", "glare", "soften", "glow", "halo", "compose"];

/// The renderer's pieces as the packager names a dependency: by its crate's identifier, which `PACKAGE` has with a dash.
#[cfg(feature = "host")]
static PIECES: StaticPackage =
    StaticPackage { crate_name: "aethereal_render", root: PACKAGE.root, dependencies: PACKAGE.dependencies };

#[cfg(feature = "host")]
fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo::rerun-if-changed=shaders");
    let mut compiler = Compiler::default();
    compiler.options.dependencies.push(&PACKAGE);
    for program in PROGRAMS {
        compiler.compile(format!("shaders/{program}.wesl"))?.write_artifact(program);
    }

    PackageBuilder::new("aethereal_ichor_render")
        .add_package(&PIECES)
        .scan_root("shaders")?
        .validate()?
        .build_artifact()?;
    Ok(())
}

#[cfg(not(feature = "host"))]
fn main() {}
