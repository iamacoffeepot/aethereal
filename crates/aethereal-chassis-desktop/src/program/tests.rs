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

#[test]
fn a_desktop_program_reads_blocking_workers_flag() {
    // Catches a flag collision or parse failure for `--running.blocking-workers` on `Desktop`.
    use crate::RunningSettings;
    use aethereal_chassis_headless::native::{Invocation, Invoked, NativeLayers};
    use aethereal_data::config::RootSettings;
    use aethereal_substrate::{ENGINE, EngineSettings, RUNNING};
    use core::num::NonZeroU32;
    use std::ffi::OsString;
    use std::iter;

    let invoked = Desktop::program()
        .root::<Windows>()
        .root::<Renderer>()
        .read(
            "desktop",
            Invocation::new(
                ["desktop", "--engine.workers", "4", "--running.blocking-workers", "16"],
                iter::empty::<(OsString, OsString)>(),
            ),
        )
        .expect("desktop worker flags parse");
    let Invoked::Run(program) = invoked else {
        panic!("expected Invoked::Run");
    };
    let mut config = program.configuration().expect("desktop config decodes");
    let engine = EngineSettings::take(&mut config, ENGINE).expect("engine section decodes");
    let running = RunningSettings::take(&mut config, RUNNING).expect("running section decodes");

    assert_eq!(engine.workers, NonZeroU32::new(4).expect("4 is non-zero"));
    assert_eq!(running.blocking_workers, NonZeroU32::new(16));
}

#[test]
fn host_controls_placement_matches_target_os() {
    // Catches macOS desktop builds failing to advertise left-side window controls to wasm32 guest screens.
    use super::windows::host_controls_placement;
    use aethereal_window::ControlsPlacement;

    let expected = if cfg!(target_os = "macos") {
        ControlsPlacement::Left
    } else {
        ControlsPlacement::Right
    };
    assert_eq!(host_controls_placement(), expected);
}
