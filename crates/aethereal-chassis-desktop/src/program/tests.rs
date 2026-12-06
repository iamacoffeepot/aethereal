use crate::running::Desktop;
use aethereal_http::Http;
use aethereal_mobius_journal::Journal;
use aethereal_mobius_program::{Driver, DriverSettings};
use aethereal_mobius_reactor::{ReactorSettings, Reactors};
use aethereal_secrets::Secrets;
use aethereal_substrate::Host;
use aethereal_tcp::Tcp;
use aethereal_tls::Tls;

#[test]
fn a_desktop_program_listing_the_native_mobius_roots_reads_its_flags() {
    // The desktop cannot run without a display, so this reads the program as running it first would. Catches a section
    // of the roots the desktop now bootstraps colliding with the desktop's own, or a flag of theirs with one of the
    // desktop's: every desktop program listing them would refuse its command line. The driver's and the reactors'
    // settings suggest four flags of the same names, which a program listing both renames.
    let program = Desktop::program()
        .root::<Tcp>()
        .root::<Tls>()
        .root::<Http>()
        .root::<Secrets>()
        .root::<Journal>()
        .root::<Driver>()
        .root::<Reactors>()
        .flags(|flags| {
            flags
                .rename(DriverSettings::MAX_WASM_STACK_BYTES, "driver-max-wasm-stack-bytes")
                .rename(ReactorSettings::MAX_WASM_STACK_BYTES, "reactors-max-wasm-stack-bytes")
                .rename(DriverSettings::MAX_TABLE_ELEMENTS, "driver-max-table-elements")
                .rename(ReactorSettings::MAX_TABLE_ELEMENTS, "reactors-max-table-elements")
                .rename(DriverSettings::MOST_COMPILED_BUNDLES, "driver-most-compiled-bundles")
                .rename(ReactorSettings::MOST_COMPILED_BUNDLES, "reactors-most-compiled-bundles")
                .rename(DriverSettings::MOST_FAULT_DETAIL_BYTES, "driver-most-fault-detail-bytes")
                .rename(ReactorSettings::MOST_FAULT_DETAIL_BYTES, "reactors-most-fault-detail-bytes")
        });
    let flags = program.flag_table();

    assert!(flags.is_ok(), "the program's flags are read: {flags:?}");
}
