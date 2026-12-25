//! Tests for [`PickFile`] and [`SaveFile`] jobs through the [`FilePicker`] host service seam.

use super::*;
use aethereal_actor::{Answered, Held, Later, Reply, Services, Turn, actor};
use aethereal_data::{Bound, text};
use aethereal_substrate::harness::{Bench, Harness, Unheard};
use aethereal_substrate::{Engine, Inline, Jobs};
use std::collections::VecDeque;
use std::num::NonZeroUsize;
use std::sync::Arc;

/// Context tag for [`PickerClient`] pick jobs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.picking")]
struct Picking;

/// Context tag for [`PickerClient`] save jobs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.saving")]
struct Saving;

/// Test actor that runs [`PickFile`] and [`SaveFile`] jobs and forwards their answers to the requester.
#[derive(Bound)]
#[kind(name = "aether.test.picker_client")]
struct PickerClient {
    pending: VecDeque<Held<PickedFile>>,
    pending_saves: VecDeque<Held<SavedFile>>,
}

#[actor]
impl PickerClient {
    fn begin(_: Picking) -> Result<Self, Fault> {
        Ok(Self { pending: VecDeque::new(), pending_saves: VecDeque::new() })
    }

    #[request]
    fn ask_pick(&mut self, request: PickFile, turn: &mut Turn<'_, Self>) -> Result<Reply<PickedFile>, Fault> {
        turn.run(&request, &Picking)?;
        let (held, later): (Held<PickedFile>, Later<PickedFile>) = turn.hold();
        self.pending.push_back(held);

        Ok(Reply::Later(later))
    }

    #[answer]
    fn picked(&mut self, (picked, _): (Answered<PickedFile>, Picking), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let (Some(held), Answered::Yes(picked)) = (self.pending.pop_front(), picked) else {
            return Ok(());
        };
        turn.answer(held, &picked)?;

        Ok(())
    }

    #[request]
    fn ask_save(&mut self, request: SaveFile, turn: &mut Turn<'_, Self>) -> Result<Reply<SavedFile>, Fault> {
        turn.run(&request, &Saving)?;
        let (held, later): (Held<SavedFile>, Later<SavedFile>) = turn.hold();
        self.pending_saves.push_back(held);

        Ok(Reply::Later(later))
    }

    #[answer]
    fn saved(&mut self, (saved, _): (Answered<SavedFile>, Saving), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let (Some(held), Answered::Yes(saved)) = (self.pending_saves.pop_front(), saved) else {
            return Ok(());
        };
        turn.answer(held, &saved)?;

        Ok(())
    }
}

fn harness_with_services(services: Services) -> Result<Harness<Bench>, Unheard> {
    let jobs: Arc<dyn Jobs> = Arc::new(Inline::new(Arc::new(services)));
    let engine = Engine::new(NonZeroUsize::MIN, 1024, 0, 1 << 20, 0)
        .with_jobs(jobs)
        .with_cycle::<()>()
        .add_root::<PickerClient>(&(), Picking)?
        .ready();

    Harness::bare(engine)
}

#[test]
fn pick_file_returns_unavailable_when_host_serves_no_picker() -> Result<(), Unheard> {
    // Catches missing FilePicker service fallback causing a fault instead of Unavailable.
    let mut harness = harness_with_services(Services::none())?;
    let actor = harness.root::<PickerClient>();
    let req = PickFile {
        mode: FilePickerMode::OpenFile,
        title: text!("Open Bundle"),
        filters: vec![FileFilter { name: text!("Bloomery"), extensions: vec![text!("bloom")] }],
        default_name: text!(""),
        default_directory: text!(""),
    };
    let reply = harness.ask(actor, &req)?;
    assert_eq!(harness.answer(reply)?, Answered::Yes(PickedFile::Unavailable));

    Ok(())
}

#[test]
fn pick_file_forwards_modes_filters_and_answers() -> Result<(), Unheard> {
    // Catches dropped dialog metadata or mismatched FilePicked -> PickedFile translation.
    let picker = Arc::new(ScriptedFilePicker::with_answers([
        FilePicked::Chosen(String::from("/tmp/demo.bloom")),
        FilePicked::Cancelled,
        FilePicked::Chosen(String::from("/tmp/my-project")),
    ]));
    let services = Services::none().with::<dyn FilePicker>(Arc::clone(&picker) as Arc<dyn FilePicker>);
    let mut harness = harness_with_services(services)?;
    let actor = harness.root::<PickerClient>();

    let open_req = PickFile {
        mode: FilePickerMode::OpenFile,
        title: text!("Import .bloom"),
        filters: vec![FileFilter { name: text!("Bloomery Bundle"), extensions: vec![text!("bloom")] }],
        default_name: text!(""),
        default_directory: text!("/tmp"),
    };
    let save_req = PickFile {
        mode: FilePickerMode::SaveFile,
        title: text!("Export .bloom"),
        filters: vec![FileFilter { name: text!("Bloomery Bundle"), extensions: vec![text!("bloom")] }],
        default_name: text!("pong.bloom"),
        default_directory: text!(""),
    };
    let dir_req = PickFile {
        mode: FilePickerMode::PickDirectory,
        title: text!("Select Project Directory"),
        filters: Vec::new(),
        default_name: text!(""),
        default_directory: text!(""),
    };

    let open_ans = harness.ask(actor, &open_req)?;
    assert_eq!(harness.answer(open_ans)?, Answered::Yes(PickedFile::Chosen { path: text!("/tmp/demo.bloom") }));

    let save_ans = harness.ask(actor, &save_req)?;
    assert_eq!(harness.answer(save_ans)?, Answered::Yes(PickedFile::Cancelled));

    let dir_ans = harness.ask(actor, &dir_req)?;
    assert_eq!(harness.answer(dir_ans)?, Answered::Yes(PickedFile::Chosen { path: text!("/tmp/my-project") }));

    assert_eq!(picker.recorded(), vec![open_req, save_req, dir_req]);

    Ok(())
}

#[test]
fn save_file_returns_unavailable_when_host_serves_no_picker() -> Result<(), Unheard> {
    // Catches missing FilePicker service fallback on SaveFile causing a fault instead of Unavailable.
    let mut harness = harness_with_services(Services::none())?;
    let actor = harness.root::<PickerClient>();
    let payload = harness.put(b"RIFFdemo".to_vec())?;
    let req = SaveFile {
        title: text!("Export Audio"),
        filters: vec![FileFilter { name: text!("WAV Audio"), extensions: vec![text!("wav")] }],
        default_name: text!("mix.wav"),
        default_directory: text!(""),
        contents: payload,
    };
    let reply = harness.ask(actor, &req)?;
    assert_eq!(harness.answer(reply)?, Answered::Yes(SavedFile::Unavailable));

    Ok(())
}

#[test]
fn save_file_reads_blob_forwards_metadata_and_translates_all_outcomes() -> Result<(), Unheard> {
    // Catches corrupted Bytes blob reads, dropped filters/default_name, or mis-mapped FileSaved variants.
    let wav_payload = b"RIFF\x24\x00\x00\x00WAVEfmt ".to_vec();
    let midi_payload = b"MThd\x00\x00\x00\x06\x00\x01\x00\x01\x01\xe0".to_vec();
    let xml_payload = b"<score-partwise/>".to_vec();
    let mp3_payload = vec![0xFF, 0xFB, 0xE0, 0x00, 0x42, 0x99];

    let picker = Arc::new(ScriptedFilePicker::with_save_answers([
        FileSaved::Saved {
            path: String::from("/tmp/sonata.wav"),
            bytes_written: u64::try_from(wav_payload.len()).unwrap_or(u64::MAX),
        },
        FileSaved::Cancelled,
        FileSaved::Unavailable,
        FileSaved::Failed { message: String::from("disk full") },
    ]));
    let services = Services::none().with::<dyn FilePicker>(Arc::clone(&picker) as Arc<dyn FilePicker>);
    let mut harness = harness_with_services(services)?;
    let actor = harness.root::<PickerClient>();

    let wav_blob = harness.put(wav_payload.clone())?;
    let wav_req = SaveFile {
        title: text!("Export WAV"),
        filters: vec![FileFilter { name: text!("WAV Audio"), extensions: vec![text!("wav")] }],
        default_name: text!("sonata.wav"),
        default_directory: text!("/tmp"),
        contents: wav_blob,
    };
    let wav_ans = harness.ask(actor, &wav_req)?;
    assert_eq!(
        harness.answer(wav_ans)?,
        Answered::Yes(SavedFile::Saved {
            path: text!("/tmp/sonata.wav"),
            bytes_written: u64::try_from(wav_payload.len()).unwrap_or(u64::MAX),
        })
    );

    let midi_blob = harness.put(midi_payload.clone())?;
    let midi_req = SaveFile {
        title: text!("Export MIDI"),
        filters: vec![FileFilter { name: text!("Standard MIDI"), extensions: vec![text!("mid"), text!("midi")] }],
        default_name: text!("sonata.mid"),
        default_directory: text!(""),
        contents: midi_blob,
    };
    let midi_ans = harness.ask(actor, &midi_req)?;
    assert_eq!(harness.answer(midi_ans)?, Answered::Yes(SavedFile::Cancelled));

    let xml_blob = harness.put(xml_payload.clone())?;
    let xml_req = SaveFile {
        title: text!("Export MusicXML"),
        filters: vec![FileFilter { name: text!("MusicXML"), extensions: vec![text!("musicxml")] }],
        default_name: text!("sonata.musicxml"),
        default_directory: text!(""),
        contents: xml_blob,
    };
    let xml_ans = harness.ask(actor, &xml_req)?;
    assert_eq!(harness.answer(xml_ans)?, Answered::Yes(SavedFile::Unavailable));

    let mp3_blob = harness.put(mp3_payload.clone())?;
    let mp3_req = SaveFile {
        title: text!("Export MP3"),
        filters: vec![FileFilter { name: text!("MP3 Audio"), extensions: vec![text!("mp3")] }],
        default_name: text!("sonata.mp3"),
        default_directory: text!(""),
        contents: mp3_blob,
    };
    let mp3_ans = harness.ask(actor, &mp3_req)?;
    assert_eq!(harness.answer(mp3_ans)?, Answered::Yes(SavedFile::Failed { message: text!("disk full") }));

    let recorded = picker.recorded_saves();
    assert_eq!(recorded.len(), 4);
    assert_eq!(recorded[0].metadata.title, text!("Export WAV"));
    assert_eq!(recorded[0].metadata.default_name, text!("sonata.wav"));
    assert_eq!(recorded[0].metadata.default_directory, text!("/tmp"));
    assert_eq!(
        recorded[0].metadata.filters,
        vec![FileFilter { name: text!("WAV Audio"), extensions: vec![text!("wav")] }]
    );
    assert_eq!(recorded[0].contents, wav_payload);
    assert_eq!(recorded[1].contents, midi_payload);
    assert_eq!(recorded[2].contents, xml_payload);
    assert_eq!(recorded[3].contents, mp3_payload);

    Ok(())
}

#[test]
fn fluent_builders_populate_pick_file_and_save_file_fields() -> Result<(), Unheard> {
    // Catches swapped mode/title/name/directory fields or dropped filters in PickFile and SaveFile fluent builders.
    let open = PickFile::open(text!("Import Project"))
        .filter(text!("Bloomery Bundle"), [text!("bloom")])
        .filter(text!("All Files"), [text!("*")])
        .in_dir(text!("/tmp/projects"));
    assert_eq!(
        open,
        PickFile {
            mode: FilePickerMode::OpenFile,
            title: text!("Import Project"),
            filters: vec![
                FileFilter { name: text!("Bloomery Bundle"), extensions: vec![text!("bloom")] },
                FileFilter { name: text!("All Files"), extensions: vec![text!("*")] },
            ],
            default_name: text!(""),
            default_directory: text!("/tmp/projects"),
        }
    );

    let save = PickFile::save(text!("Export Bundle"))
        .filter(text!("Bloomery Bundle"), [text!("bloom")])
        .default_name(text!("game.bloom"))
        .in_dir(text!("/tmp/out"));
    assert_eq!(
        save,
        PickFile {
            mode: FilePickerMode::SaveFile,
            title: text!("Export Bundle"),
            filters: vec![FileFilter { name: text!("Bloomery Bundle"), extensions: vec![text!("bloom")] }],
            default_name: text!("game.bloom"),
            default_directory: text!("/tmp/out"),
        }
    );

    let dir = PickFile::directory(text!("Choose Folder")).in_dir(text!("/tmp"));
    assert_eq!(
        dir,
        PickFile {
            mode: FilePickerMode::PickDirectory,
            title: text!("Choose Folder"),
            filters: Vec::new(),
            default_name: text!(""),
            default_directory: text!("/tmp"),
        }
    );

    let picker = Arc::new(ScriptedFilePicker::with_save_answers([FileSaved::Saved {
        path: String::from("/tmp/export/song.mid"),
        bytes_written: 4,
    }]));
    let services = Services::none().with::<dyn FilePicker>(Arc::clone(&picker) as Arc<dyn FilePicker>);
    let mut harness = harness_with_services(services)?;
    let actor = harness.root::<PickerClient>();
    let blob = harness.put(b"MThd".to_vec())?;
    let save_file = SaveFile::new(text!("song.mid"), blob)
        .title(text!("Export MIDI"))
        .filter(text!("Standard MIDI"), [text!("mid"), text!("midi")])
        .in_dir(text!("/tmp/export"));
    let reply = harness.ask(actor, &save_file)?;
    assert_eq!(
        harness.answer(reply)?,
        Answered::Yes(SavedFile::Saved { path: text!("/tmp/export/song.mid"), bytes_written: 4 })
    );

    let recorded = picker.recorded_saves();
    assert_eq!(recorded.len(), 1);
    assert_eq!(
        recorded[0].metadata,
        SaveFileMetadata {
            title: text!("Export MIDI"),
            filters: vec![FileFilter { name: text!("Standard MIDI"), extensions: vec![text!("mid"), text!("midi")] }],
            default_name: text!("song.mid"),
            default_directory: text!("/tmp/export"),
        }
    );
    assert_eq!(recorded[0].contents, b"MThd");

    Ok(())
}
