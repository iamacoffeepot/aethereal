//! The page's entry points and an actor that writes a save, reads it back, and fetches an asset through [`Files`].

use crate::said::{Program, say};
use aethereal_actor::{Answered, Beginning, Fault, Render, Start, Tick, Turn, actor, path};
use aethereal_chassis_browser::Browser;
use aethereal_data::{Bound, FilePath, Plain};
use aethereal_files::{FileRead, FileWritten, Files, Namespace, ReadFile, WriteFile, Writes};
use aethereal_render::Renderer;
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use aethereal_window::Windows;
use wasm_bindgen::JsError;
use wasm_bindgen::prelude::wasm_bindgen;

/// Bootstraps the program on the page with windows, the renderer, the file capability, and the actor exercising saves
/// and assets.
///
/// # Errors
///
/// When the canvas or WebGPU on it will not open, the page will not be listened to, or a root does not begin.
#[wasm_bindgen(wasm_bindgen_futures = aethereal_chassis_browser::wasm_bindgen_futures)]
pub async fn start() -> Result<Program, JsError> {
    let program = Browser::program()
        .with_cycle::<(Tick, Render)>()
        .root::<Windows>()
        .root::<Renderer>()
        .root::<Files>()
        .root::<FilesProbe>();

    Ok(Program::from(program.run()?.await?))
}

/// The probe needs no window and has no settings.
impl<H: Host> Bootstrap<H> for FilesProbe {
    const SECTION: &'static str = "files_probe";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), ProbeConfig)?;

        Ok(())
    }
}

/// An empty config for [`FilesProbe`].
#[derive(Plain)]
#[kind(name = "aether.example.files_config")]
struct ProbeConfig;

/// Which file request was asked, kept until it is answered.
#[derive(Plain)]
#[kind(name = "aether.example.files_asked")]
enum Asked {
    Save,
    ReadBack,
    Asset,
}

/// An actor that writes a save, reads it back once written, and fetches an asset beside the page.
#[derive(Bound)]
#[kind(name = "aether.example.files_probe")]
struct FilesProbe;

/// The save path written and read back.
const SAVE_PATH: &str = "notes/check.txt";

/// The asset fetched from beneath `assets/`.
const ASSET_PATH: &str = "greeting.txt";

#[actor(depends(Files))]
impl FilesProbe {
    fn begin(_: ProbeConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.subscribe::<Start>();

        Ok(Self)
    }

    #[on]
    fn start(&mut self, _: Start, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Ok(save_path) = FilePath::parse(SAVE_PATH) else {
            say(String::from("invalid save path"));
            return Ok(());
        };
        let Ok(asset_path) = FilePath::parse(ASSET_PATH) else {
            say(String::from("invalid asset path"));
            return Ok(());
        };
        let bytes = match turn.put(b"saved from the browser".to_vec()) {
            Ok(bytes) => bytes,
            Err(why) => {
                say(format!("save blob refused: {why}"));
                return Ok(());
            }
        };

        let write = WriteFile { namespace: Namespace::Save, path: save_path, bytes, how: Writes::Whole };
        let read_asset = ReadFile { namespace: Namespace::Assets, path: asset_path };
        turn.to(path::<Files>(())).ask(&write, &Asked::Save)?.ask(&read_asset, &Asked::Asset)?;

        Ok(())
    }

    #[answer]
    fn written(
        &mut self,
        (answered, asked): (Answered<FileWritten>, Asked),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let label = label_of(&asked);
        match answered {
            Answered::Yes(FileWritten::Written) => {
                say(format!("{label}: written"));
                if let Ok(save_path) = FilePath::parse(SAVE_PATH) {
                    let read = ReadFile { namespace: Namespace::Save, path: save_path };
                    turn.to(path::<Files>(())).ask(&read, &Asked::ReadBack)?;
                }
            }
            Answered::Yes(other) => say(format!("{label}: {other:?}")),
            Answered::No(why) => say(format!("{label}: unanswered, {why:?}")),
        }

        Ok(())
    }

    #[answer]
    fn read(&mut self, (answered, asked): (Answered<FileRead>, Asked), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let label = label_of(&asked);
        match answered {
            Answered::Yes(FileRead::Read { bytes }) => {
                let text = String::from_utf8_lossy(turn.read(&bytes));
                say(format!("{label}: {}", text.trim()));
            }
            Answered::Yes(FileRead::Missing) => say(format!("{label}: missing")),
            Answered::Yes(FileRead::Unavailable) => say(format!("{label}: unavailable")),
            Answered::Yes(FileRead::Failed) => say(format!("{label}: failed")),
            Answered::No(why) => say(format!("{label}: unanswered, {why:?}")),
        }

        Ok(())
    }
}

/// How each ask is labelled in the page's log.
const fn label_of(asked: &Asked) -> &'static str {
    match asked {
        Asked::Save => "save",
        Asked::ReadBack => "read back",
        Asked::Asset => "asset",
    }
}
