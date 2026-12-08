//! The manifest as a bundle's constant writes it, and as a host reads it back.

use super::*;
use crate::samples::{Clocked, Double, Doubled, SumAll, custom, module};
use crate::section::{self, Declared};
use crate::{ClockNow, ClockUntil};
use aethereal_data::{Kind, KindId, to_bytes};
use alloc::vec;

crate::bundle!(Double, SumAll, Clocked);

const PROGRAMS: &[&Declared] = &[&Declared::of::<Double>(), &Declared::of::<SumAll>(), &Declared::of::<Clocked>()];
const ROOM: usize = section::room(PROGRAMS);
const LEN: usize = section::len::<ROOM>(PROGRAMS);
const SECTION: [u8; LEN] = section::bytes::<LEN, ROOM>(PROGRAMS);

/// The manifest of the sample bundle, as a native caller makes it from the programs' types.
fn manifest() -> BundleManifest {
    BundleManifest {
        programs: vec![
            ProgramManifest::of::<Double>(),
            ProgramManifest::of::<SumAll>(),
            ProgramManifest::of::<Clocked>(),
        ],
    }
}

/// A module whose section is the manifest `manifest` encodes to.
fn module_of(manifest: &BundleManifest) -> Vec<u8> {
    let Ok(bytes) = to_bytes(manifest) else {
        panic!("a manifest encodes")
    };
    module(&[custom(SECTION_NAME, &bytes)])
}

#[test]
fn a_section_written_in_a_constant_is_the_manifest_its_programs_make() {
    // Catches the constant writer and the manifest's plain layout drifting apart: a field written out of order, a
    // mode's selector numbered otherwise, or a kind's schema written other than `SchemaNodes::of` makes it.
    assert_eq!(to_bytes(&manifest()), Ok(SECTION.to_vec()));
}

#[test]
fn a_modules_manifest_reads_back_and_finds_each_program() {
    // Catches a reader that reads another section, or a lookup that finds a program by another's name.
    let Ok(read) = read_manifest(&module(&[custom(SECTION_NAME, &SECTION)])) else {
        panic!("the section reads back");
    };
    assert_eq!(read, manifest());
    assert_eq!(read.program(&Double::NAME).map(|program| program.effects.as_slice()), Some(&[][..]));
    assert_eq!(read.program(&SumAll::NAME).map(|program| program.mode), Some(Mode::Sampled));
    assert_eq!(
        read.program(&Clocked::NAME).map(|program| program.effects.as_slice()),
        Some(&[ClockNow::KEY, ClockUntil::KEY][..])
    );
    assert_eq!(read.program(&ProgramName::new("absent")), None);
}

#[test]
fn a_manifest_misstating_a_kind_or_naming_a_program_twice_is_refused() {
    // Catches a reader that trusts the ids a manifest states, so a driver checks inputs against a kind the program
    // does not take, or takes the first of two programs of one name.
    let mut misstated = manifest();
    misstated.programs[0].input.kind_id = KindId::of::<Doubled>();
    let mut repeated = manifest();
    repeated.programs[1].name = Double::NAME;
    let mut pure_with_effect = manifest();
    pure_with_effect.programs[0].effects.push(ClockNow::KEY);
    assert_eq!(read_manifest(&module_of(&misstated)), Err(ManifestError::Misstated { program: Double::NAME }));
    assert_eq!(read_manifest(&module_of(&pure_with_effect)), Err(ManifestError::Misstated { program: Double::NAME }));
    assert_eq!(read_manifest(&module_of(&repeated)), Err(ManifestError::Repeated { program: Double::NAME }));
    assert_eq!(read_manifest(&module(&[])), Err(ManifestError::Missing));
}
