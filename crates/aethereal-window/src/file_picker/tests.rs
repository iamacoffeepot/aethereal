//! Tests for [`PickFile`] jobs through the [`FilePicker`] host service seam.

use super::*;
use aethereal_actor::{Answered, Held, Later, Reply, Services, Turn, actor};
use aethereal_data::{Bound, text};
use aethereal_substrate::harness::{Bench, Harness, Unheard};
use aethereal_substrate::{Engine, Inline, Jobs};
use std::collections::VecDeque;
use std::num::NonZeroUsize;
use std::sync::Arc;

/// Context tag for [`PickerClient`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.picking")]
struct Picking;

/// Test actor that runs [`PickFile`] jobs and forwards their answers to the requester.
#[derive(Bound)]
#[kind(name = "aether.test.picker_client")]
struct PickerClient {
    pending: VecDeque<Held<PickedFile>>,
}

#[actor]
impl PickerClient {
    fn begin(_: Picking) -> Result<Self, Fault> {
        Ok(Self { pending: VecDeque::new() })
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
