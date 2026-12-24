use crate::running::Desktop;
use aethereal_audio::Audio;
use aethereal_bloomery_journal::Journal;
use aethereal_bloomery_program::Driver;
use aethereal_bloomery_reactor::Reactors;
use aethereal_http::Http;
use aethereal_render::Renderer;
use aethereal_secrets::Secrets;
use aethereal_substrate::Host;
use aethereal_tcp::Tcp;
use aethereal_tls::Tls;
use aethereal_window::Windows;

#[test]
fn a_desktop_program_listing_the_native_bloomery_roots_reads_its_flags() {
    // The desktop cannot run without a display, so this reads the program as running it first would. Catches a section
    // of the roots the desktop now bootstraps colliding with the desktop's own, or a flag of theirs with one of the
    // desktop's: every desktop program listing them would refuse its command line. The driver's and the reactors'
    // settings suggest four flags of the same names, which their sections name apart, so none is renamed here.
    let program = Desktop::program()
        .root::<Tcp>()
        .root::<Tls>()
        .root::<Http>()
        .root::<Secrets>()
        .root::<Journal>()
        .root::<Driver>()
        .root::<Reactors>();
    let flags = program.flag_table();

    assert!(flags.is_ok(), "the program's flags are read: {flags:?}");
}

#[test]
fn a_desktop_program_listing_audio_reads_its_flags() {
    // Catches missing `Serves<AudioSink>` / `Serves<Service<dyn AudioAssetStore>>` wiring on `Desktop` or flag
    // collisions between `Audio` (`audio.*`), `Windows`, and `Renderer`.
    let program = Desktop::program().root::<Windows>().root::<Renderer>().root::<Audio>();
    let flags = program.flag_table();

    assert!(flags.is_ok(), "the audio-enabled desktop program's flags are read: {flags:?}");
}
