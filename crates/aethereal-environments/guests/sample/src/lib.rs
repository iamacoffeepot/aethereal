//! Sample WASM guest scenario actors for `aethereal-environments` integration tests (ADR-0077).

use aethereal_actor::{
    Answered, Fault, Portability, Sleep, Slept, Time, Turn, Upgrade, Upgrades, actor, path, path_as,
};
use aethereal_daemons::{DaemonList, Daemons, DaemonsQuery, ListDaemons};
use aethereal_data::{FilePath, Plain, text};
use aethereal_environments::{
    AdvanceFrames, FrameCapture, FramesAdvanced, NoConfig, ReadFrame, RecordEvidence, ReportFail, ReportPass,
    StartScenario, TestControl,
};
use aethereal_files::{FileRead, FileRemoved, FileWritten, Files, Mount, ReadFile, RemoveFile, WriteFile, Writes};
use aethereal_render::Renderer;
use aethereal_render::draw_list::{DrawList, Entry, Pointer};
use aethereal_render::frame::Frame;
use aethereal_render::mesh::{FullscreenQuad, MeshId, Meshed};
use aethereal_render::pass::Interface;
use aethereal_render::placement::{Bind, Drawn, Join, Place, Placed, Resource as RenderResource};
use aethereal_render::program::{Binding, BindingKind};
use aethereal_render::program::{CreateProgram, ProgramId, Programmed};
use aethereal_render::shape::{ColourFormat, Shape};
use aethereal_render::uniforms::{CreateUniforms, Uniformed, UniformsId, WriteUniforms};
use aethereal_window::{Event, KeyEvent, KeySet, Keyed, Subscribe, Window, WindowId};

/// Basic passing scenario that emits evidence and reports [`ReportPass`].
#[derive(Debug, Default, Plain, Portability)]
#[kind(name = "aether.env.sample.pass")]
pub struct PassScenario;

#[actor(parent = TestControl)]
impl PassScenario {
    fn begin(_: NoConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[tell]
    fn start(&mut self, _: StartScenario, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Ok(bytes) = turn.put(b"ok".to_vec()) {
            turn.to(turn.parent()).send(&RecordEvidence { label: text!("probe"), bytes })?;
        }
        turn.to(turn.parent()).send(&ReportPass { summary: text!("sample passed") })?;

        Ok(())
    }
}

/// Scenario that explicitly reports [`ReportFail`].
#[derive(Debug, Default, Plain, Portability)]
#[kind(name = "aether.env.sample.fail")]
pub struct FailScenario;

#[actor(parent = TestControl)]
impl FailScenario {
    fn begin(_: NoConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[tell]
    fn start(&mut self, _: StartScenario, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(turn.parent()).send(&ReportFail { reason: text!("intentional failure") })?;

        Ok(())
    }
}

/// Scenario that traps in WebAssembly without reporting a verdict.
#[derive(Debug, Default, Plain, Portability)]
#[kind(name = "aether.env.sample.trap")]
pub struct TrapScenario;

#[actor(parent = TestControl)]
impl TrapScenario {
    fn begin(_: NoConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[tell]
    fn start(&mut self, _: StartScenario, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
        panic!("intentional wasm trap");
    }
}

/// Self-sent message used by [`PingPongScenario`] to loop indefinitely across steps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.sample.bounce")]
pub struct Bounce;

/// Scenario that bounces mail to itself forever to test [`StepBudget`](aethereal_environments::StepBudget).
#[derive(Debug, Default, Plain, Portability)]
#[kind(name = "aether.env.sample.ping_pong")]
pub struct PingPongScenario;

#[actor(parent = TestControl)]
impl PingPongScenario {
    fn begin(_: NoConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[tell]
    fn start(&mut self, _: StartScenario, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(turn.me()).send(&Bounce)?;

        Ok(())
    }

    #[tell]
    fn bounce(&mut self, _: Bounce, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(turn.me()).send(&Bounce)?;

        Ok(())
    }
}

/// Scenario that becomes quiescent immediately without reporting a verdict to test stall detection.
#[derive(Debug, Default, Plain, Portability)]
#[kind(name = "aether.env.sample.stall")]
pub struct StallScenario;

#[actor(parent = TestControl)]
impl StallScenario {
    fn begin(_: NoConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[tell]
    fn start(&mut self, _: StartScenario, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
        Ok(())
    }
}

/// Context for [`SleepScenario`]'s timer wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.sample.sleep_ctx")]
pub struct SleepCtx;

/// Scenario that sleeps for 5 virtual seconds and passes once woken, proving deterministic fast-forward stepping.
#[derive(Debug, Default, Plain, Portability)]
#[kind(name = "aether.env.sample.sleep")]
pub struct SleepScenario;

#[actor(parent = TestControl)]
impl SleepScenario {
    fn begin(_: NoConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[tell]
    fn start(&mut self, _: StartScenario, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let until = Time::from_nanos(turn.now().nanos().saturating_add(5_000_000_000));
        turn.run(&Sleep { until }, &SleepCtx)?;

        Ok(())
    }

    #[answer]
    fn woke(
        &mut self,
        (answered, SleepCtx): (Answered<Slept>, SleepCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match answered {
            Answered::Yes(Slept) => {
                let millis = turn.now().nanos() / 1_000_000;
                turn.to(turn.parent()).send(&ReportPass { summary: text!("slept to {millis} millis") })?;
            }
            Answered::No(why) => {
                turn.to(turn.parent()).send(&ReportFail { reason: text!("sleep failed: {why:?}") })?;
            }
        }

        Ok(())
    }
}

/// Ask contexts for [`FilesOverlayScenario`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.sample.files_ctx")]
pub enum FilesCtx {
    ReadSeed,
    WriteNew,
    RemoveOld,
}

/// Scenario that reads a seeded file, writes an overlay file, removes another base file, and passes.
#[derive(Debug, Default, Plain, Portability)]
#[kind(name = "aether.env.sample.files_overlay")]
pub struct FilesOverlayScenario;

#[actor(parent = TestControl, depends(Files))]
impl FilesOverlayScenario {
    fn begin(_: NoConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[tell]
    fn start(&mut self, _: StartScenario, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Ok(path_seed) = FilePath::parse("hello.txt") else {
            return Ok(());
        };
        turn.to(path::<Files>(())).ask(&ReadFile { mount: Mount::save(), path: path_seed }, &FilesCtx::ReadSeed)?;

        Ok(())
    }

    #[answer]
    fn on_read(
        &mut self,
        (answered, ctx): (Answered<FileRead>, FilesCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if ctx != FilesCtx::ReadSeed {
            return Ok(());
        }
        let Answered::Yes(FileRead::Read { bytes }) = answered else {
            turn.to(turn.parent()).send(&ReportFail { reason: text!("could not read seeded hello.txt") })?;
            return Ok(());
        };
        if turn.read(&bytes) != b"world" {
            turn.to(turn.parent()).send(&ReportFail { reason: text!("unexpected seeded content") })?;
            return Ok(());
        }
        let Ok(created) = turn.put(b"overlay-data".to_vec()) else {
            turn.to(turn.parent()).send(&ReportFail { reason: text!("could not allocate blob") })?;
            return Ok(());
        };
        let Ok(new_path) = FilePath::parse("notes/out.txt") else {
            return Ok(());
        };
        turn.to(path::<Files>(())).ask(
            &WriteFile { mount: Mount::save(), path: new_path, bytes: created, how: Writes::Whole },
            &FilesCtx::WriteNew,
        )?;

        Ok(())
    }

    #[answer]
    fn on_written(
        &mut self,
        (answered, ctx): (Answered<FileWritten>, FilesCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if ctx != FilesCtx::WriteNew {
            return Ok(());
        }
        if answered != Answered::Yes(FileWritten::Written) {
            turn.to(turn.parent()).send(&ReportFail { reason: text!("overlay write failed: {answered:?}") })?;
            return Ok(());
        }
        let Ok(obsolete) = FilePath::parse("remove_me.txt") else {
            return Ok(());
        };
        turn.to(path::<Files>(())).ask(&RemoveFile { mount: Mount::save(), path: obsolete }, &FilesCtx::RemoveOld)?;

        Ok(())
    }

    #[answer]
    fn on_removed(
        &mut self,
        (answered, ctx): (Answered<FileRemoved>, FilesCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if ctx != FilesCtx::RemoveOld {
            return Ok(());
        }
        if answered == Answered::Yes(FileRemoved::Removed) {
            turn.to(turn.parent()).send(&ReportPass { summary: text!("files overlay verified") })?;
        } else {
            turn.to(turn.parent()).send(&ReportFail { reason: text!("overlay remove failed: {answered:?}") })?;
        }

        Ok(())
    }
}

/// Ask context for [`ReadOnlyFilesScenario`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.sample.ro_ctx")]
pub struct ReadOnlyCtx;

/// Scenario asserting that writes to a `FilesAccess::ReadOnly` mount are refused with `FileWritten::ReadOnly`.
#[derive(Debug, Default, Plain, Portability)]
#[kind(name = "aether.env.sample.read_only_files")]
pub struct ReadOnlyFilesScenario;

#[actor(parent = TestControl, depends(Files))]
impl ReadOnlyFilesScenario {
    fn begin(_: NoConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[tell]
    fn start(&mut self, _: StartScenario, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Ok(blob) = turn.put(b"blocked".to_vec()) else {
            return Ok(());
        };
        let Ok(target) = FilePath::parse("blocked.txt") else {
            return Ok(());
        };
        turn.to(path::<Files>(()))
            .ask(&WriteFile { mount: Mount::save(), path: target, bytes: blob, how: Writes::Whole }, &ReadOnlyCtx)?;

        Ok(())
    }

    #[answer]
    fn on_write(
        &mut self,
        (answered, ReadOnlyCtx): (Answered<FileWritten>, ReadOnlyCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if answered == Answered::Yes(FileWritten::ReadOnly) {
            turn.to(turn.parent()).send(&ReportPass { summary: text!("read-only mount enforced") })?;
        } else {
            turn.to(turn.parent()).send(&ReportFail { reason: text!("expected ReadOnly, got {answered:?}") })?;
        }

        Ok(())
    }
}

/// Ask context for [`DaemonsScenario`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.sample.daemons_ctx")]
pub struct DaemonsCtx;

/// Scenario verifying that `Library` + `Daemons` roots are live and reachable inside a child environment.
#[derive(Debug, Default, Plain, Portability)]
#[kind(name = "aether.env.sample.daemons")]
pub struct DaemonsScenario;

#[actor(parent = TestControl, depends(Daemons as DaemonsQuery))]
impl DaemonsScenario {
    fn begin(_: NoConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[tell]
    fn start(&mut self, _: StartScenario, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(path_as::<Daemons, DaemonsQuery>(())).ask(&ListDaemons, &DaemonsCtx)?;

        Ok(())
    }

    #[answer]
    fn listed(
        &mut self,
        (answered, DaemonsCtx): (Answered<DaemonList>, DaemonsCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match answered {
            Answered::Yes(list) => {
                let count = list.daemons.len();
                turn.to(turn.parent()).send(&ReportPass { summary: text!("daemons listed: {count}") })?;
            }
            Answered::No(why) => {
                turn.to(turn.parent()).send(&ReportFail { reason: text!("ListDaemons failed: {why:?}") })?;
            }
        }

        Ok(())
    }
}

aethereal_actor::guest!(
    PassScenario,
    FailScenario,
    TrapScenario,
    PingPongScenario,
    StallScenario,
    SleepScenario,
    FilesOverlayScenario,
    ReadOnlyFilesScenario,
    DaemonsScenario,
    OffscreenRenderScenario,
    ReadFrameWithoutRenderScenario,
    InteractivePlaytestScenario,
);

impl Upgrades for PassScenario {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}

impl Upgrades for FailScenario {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}

impl Upgrades for TrapScenario {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}

impl Upgrades for PingPongScenario {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}

impl Upgrades for StallScenario {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}

impl Upgrades for SleepScenario {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}

impl Upgrades for FilesOverlayScenario {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}

impl Upgrades for ReadOnlyFilesScenario {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}

impl Upgrades for DaemonsScenario {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}

/// Solid coral fullscreen quad WGSL shader rendered by [`OffscreenRenderScenario`].
const SOLID_QUAD_WGSL: &str = r#"
@vertex
fn vs(@location(0) pos: vec2<f32>) -> @builtin(position) vec4<f32> {
    return vec4<f32>(pos, 0.0, 1.0);
}

@fragment
fn fs() -> @location(0) vec4<f32> {
    return vec4<f32>(0.85, 0.25, 0.15, 1.0);
}
"#;

/// Ask contexts for [`OffscreenRenderScenario`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.sample.render_ctx")]
pub enum RenderCtx {
    MakeMesh,
    MakeProgram,
    PlaceQuad,
    Advance,
    Capture,
}

/// Resource setup phase inside [`OffscreenRenderScenario`] (Rule 7: explicit enum, no `Option`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.sample.render_setup")]
pub enum RenderSetup {
    #[default]
    Waiting,
    HaveMesh(MeshId),
    HaveProgram(ProgramId),
    Ready,
}

/// Scenario that renders a solid coral fullscreen quad into the offscreen window, steps a frame, captures a PNG via
/// [`ReadFrame`], checks the PNG magic signature, and reports [`ReportPass`].
#[derive(Debug, Default, Plain, Portability)]
#[kind(name = "aether.env.sample.offscreen_render")]
pub struct OffscreenRenderScenario {
    setup: RenderSetup,
}

#[actor(parent = TestControl, depends(Renderer))]
impl OffscreenRenderScenario {
    fn begin(_: NoConfig) -> Result<Self, Fault> {
        Ok(Self::default())
    }

    #[tell]
    fn start(&mut self, _: StartScenario, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Ok(mesh) = FullscreenQuad::create_mesh(turn) else {
            turn.to(turn.parent()).send(&ReportFail { reason: text!("failed to allocate mesh blobs") })?;
            return Ok(());
        };
        let Ok(wgsl) = turn.put(SOLID_QUAD_WGSL.as_bytes().to_vec()) else {
            turn.to(turn.parent()).send(&ReportFail { reason: text!("failed to allocate WGSL blob") })?;
            return Ok(());
        };
        let program = CreateProgram::new(
            wgsl,
            text!("vs"),
            text!("fs"),
            FullscreenQuad::layout(),
            Shape::flat(ColourFormat::Bgra8Srgb),
        );
        turn.to(path::<Renderer>(())).ask(&mesh, &RenderCtx::MakeMesh)?.ask(&program, &RenderCtx::MakeProgram)?;

        Ok(())
    }

    #[answer]
    fn on_mesh(
        &mut self,
        (answered, ctx): (Answered<Meshed>, RenderCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if ctx != RenderCtx::MakeMesh {
            return Ok(());
        }
        let Answered::Yes(Meshed::Made(mesh)) = answered else {
            turn.to(turn.parent()).send(&ReportFail { reason: text!("mesh creation refused: {answered:?}") })?;
            return Ok(());
        };
        match self.setup {
            RenderSetup::HaveProgram(program) => {
                self.setup = RenderSetup::Ready;
                self.place_quad(mesh, program, turn)?;
            }
            _ => self.setup = RenderSetup::HaveMesh(mesh),
        }

        Ok(())
    }

    #[answer]
    fn on_program(
        &mut self,
        (answered, ctx): (Answered<Programmed>, RenderCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if ctx != RenderCtx::MakeProgram {
            return Ok(());
        }
        let Answered::Yes(Programmed::Made(program)) = answered else {
            turn.to(turn.parent()).send(&ReportFail { reason: text!("program creation refused: {answered:?}") })?;
            return Ok(());
        };
        match self.setup {
            RenderSetup::HaveMesh(mesh) => {
                self.setup = RenderSetup::Ready;
                self.place_quad(mesh, program, turn)?;
            }
            _ => self.setup = RenderSetup::HaveProgram(program),
        }

        Ok(())
    }

    #[answer]
    fn on_placed(
        &mut self,
        (answered, ctx): (Answered<Placed>, RenderCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if ctx != RenderCtx::PlaceQuad {
            return Ok(());
        }
        let Answered::Yes(Placed::Made(placement)) = answered else {
            turn.to(turn.parent()).send(&ReportFail { reason: text!("quad placement refused: {answered:?}") })?;
            return Ok(());
        };

        turn.to(path::<Renderer>(()))
            .send(&DrawList { entries: vec![Entry::Draw { placement, pointer: Pointer::Ignores }] })?;
        turn.to(turn.parent()).ask(&AdvanceFrames { count: 1 }, &RenderCtx::Advance)?;

        Ok(())
    }

    #[answer]
    fn on_advanced(
        &mut self,
        (answered, ctx): (Answered<FramesAdvanced>, RenderCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if ctx != RenderCtx::Advance {
            return Ok(());
        }
        let Answered::Yes(FramesAdvanced::Advanced { frames_run }) = answered else {
            turn.to(turn.parent()).send(&ReportFail { reason: text!("advance_frames failed: {answered:?}") })?;
            return Ok(());
        };
        if frames_run != 1 {
            turn.to(turn.parent()).send(&ReportFail { reason: text!("unexpected frames_run: {frames_run}") })?;
            return Ok(());
        }

        turn.to(turn.parent()).ask(&ReadFrame::labeled(text!("offscreen-quad")), &RenderCtx::Capture)?;

        Ok(())
    }

    #[answer]
    fn on_captured(
        &mut self,
        (answered, ctx): (Answered<FrameCapture>, RenderCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if ctx != RenderCtx::Capture {
            return Ok(());
        }
        let Answered::Yes(FrameCapture::Captured { width_pixels, height_pixels, png, .. }) = answered else {
            turn.to(turn.parent()).send(&ReportFail { reason: text!("ReadFrame failed: {answered:?}") })?;
            return Ok(());
        };
        let bytes = turn.read(&png);
        if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            turn.to(turn.parent()).send(&ReportFail { reason: text!("captured bytes missing PNG header") })?;
            return Ok(());
        }

        turn.to(turn.parent()).send(&ReportPass { summary: text!("captured {width_pixels}x{height_pixels}") })?;

        Ok(())
    }

    fn place_quad(&self, mesh: MeshId, program: ProgramId, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let place = Place {
            mesh,
            instances: Drawn::Count(1),
            joins: vec![Join::to::<Interface>(Frame::Main(WindowId::PRIMARY), program, Vec::new())],
        };
        turn.to(path::<Renderer>(())).ask(&place, &RenderCtx::PlaceQuad)?;

        Ok(())
    }
}

/// Scenario that requests [`ReadFrame`] in a CPU-only child environment and asserts `FrameCapture::Failed`.
#[derive(Debug, Default, Plain, Portability)]
#[kind(name = "aether.env.sample.read_frame_no_render")]
pub struct ReadFrameWithoutRenderScenario;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.sample.no_render_ctx")]
pub struct NoRenderCtx;

#[actor(parent = TestControl)]
impl ReadFrameWithoutRenderScenario {
    fn begin(_: NoConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[tell]
    fn start(&mut self, _: StartScenario, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(turn.parent()).ask(&ReadFrame::labeled(text!("missing")), &NoRenderCtx)?;

        Ok(())
    }

    #[answer]
    fn on_captured(
        &mut self,
        (answered, NoRenderCtx): (Answered<FrameCapture>, NoRenderCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match answered {
            Answered::Yes(FrameCapture::Failed { .. }) => {
                turn.to(turn.parent()).send(&ReportPass { summary: text!("read_frame rejected without render") })?;
            }
            other => {
                turn.to(turn.parent())
                    .send(&ReportFail { reason: text!("expected FrameCapture::Failed, got {other:?}") })?;
            }
        }

        Ok(())
    }
}

impl Upgrades for OffscreenRenderScenario {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}

impl Upgrades for ReadFrameWithoutRenderScenario {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}

/// Uniform-tinted fullscreen quad WGSL shader rendered by [`InteractivePlaytestScenario`].
const TINTED_QUAD_WGSL: &str = r#"
@group(0) @binding(0) var<uniform> tint: vec4<f32>;

@vertex
fn vs(@location(0) pos: vec2<f32>) -> @builtin(position) vec4<f32> {
    return vec4<f32>(pos, 0.0, 1.0);
}

@fragment
fn fs() -> @location(0) vec4<f32> {
    return tint;
}
"#;

/// Ask contexts for [`InteractivePlaytestScenario`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.sample.interactive_ctx")]
pub enum InteractiveCtx {
    MakeMesh,
    MakeProgram,
    MakeUniforms,
    PlaceQuad,
    WriteOverlay,
}

/// Explicit linear setup lifecycle inside [`InteractivePlaytestScenario`] (Rule 7: no `Option` or phase flags).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.sample.interactive_phase")]
pub enum InteractivePhase {
    #[default]
    Waiting,
    MakingProgram {
        mesh: MeshId,
    },
    MakingUniforms {
        mesh: MeshId,
        program: ProgramId,
    },
    Placing {
        uniforms: UniformsId,
    },
    Ready {
        uniforms: UniformsId,
    },
}

/// Interactive playtest scenario rendering a uniform-tinted quad whose color responds to held keys (orange), pointer
/// clicks (emerald + overlay file write), and `FocusLost` releasing held keys back to idle (teal).
#[derive(Debug, Default, Plain, Portability)]
#[kind(name = "aether.env.sample.interactive_playtest")]
pub struct InteractivePlaytestScenario {
    phase: InteractivePhase,
    held_keys: u32,
    clicks: u32,
}

impl InteractivePlaytestScenario {
    fn encode_tint(&self) -> Vec<u8> {
        let rgba: [f32; 4] = if self.held_keys > 0 {
            [0.95, 0.45, 0.10, 1.0]
        } else if self.clicks > 0 {
            [0.15, 0.85, 0.30, 1.0]
        } else {
            [0.15, 0.65, 0.85, 1.0]
        };
        let mut bytes = Vec::with_capacity(16);
        for channel in rgba {
            bytes.extend_from_slice(&channel.to_le_bytes());
        }

        bytes
    }

    fn update_tint(&self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let InteractivePhase::Ready { uniforms } = self.phase else {
            return Ok(());
        };
        let Ok(bytes) = turn.put(self.encode_tint()) else {
            return Ok(());
        };
        turn.to(path::<Renderer>(())).send(&WriteUniforms { uniforms, first: 0, bytes })?;

        Ok(())
    }
}

#[actor(parent = TestControl, depends(Renderer, Files, Window))]
impl InteractivePlaytestScenario {
    fn begin(_: NoConfig) -> Result<Self, Fault> {
        Ok(Self::default())
    }

    #[tell]
    fn start(&mut self, _: StartScenario, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(path::<Window>(WindowId::PRIMARY)).send(&Subscribe)?;
        let Ok(mesh) = FullscreenQuad::create_mesh(turn) else {
            return Ok(());
        };
        turn.to(path::<Renderer>(())).ask(&mesh, &InteractiveCtx::MakeMesh)?;

        Ok(())
    }

    #[tell]
    fn on_window_event(&mut self, event: Event, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match event {
            Event::PointerDown { .. } => {
                self.clicks = self.clicks.saturating_add(1);
                self.update_tint(turn)?;
                if let (Ok(file_path), Ok(bytes)) =
                    (FilePath::parse("playtest/click.txt"), turn.put(b"clicked".to_vec()))
                {
                    turn.to(path::<Files>(())).ask(
                        &WriteFile { mount: Mount::save(), path: file_path, bytes, how: Writes::Whole },
                        &InteractiveCtx::WriteOverlay,
                    )?;
                }
            }
            Event::FocusLost => {
                self.update_tint(turn)?;
            }
            _ => {}
        }

        Ok(())
    }

    #[tell]
    fn on_keyed(&mut self, keyed: Keyed, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match keyed.event {
            KeyEvent::KeyDown { repeat: false, .. } => {
                self.held_keys = self.held_keys.saturating_add(1);
                self.update_tint(turn)?;
            }
            KeyEvent::KeyUp { .. } => {
                self.held_keys = self.held_keys.saturating_sub(1);
                self.update_tint(turn)?;
            }
            _ => {}
        }

        Ok(())
    }

    #[answer]
    fn on_mesh(
        &mut self,
        (answered, ctx): (Answered<Meshed>, InteractiveCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if ctx != InteractiveCtx::MakeMesh {
            return Ok(());
        }
        let Answered::Yes(Meshed::Made(mesh)) = answered else {
            return Ok(());
        };
        let Ok(wgsl) = turn.put(TINTED_QUAD_WGSL.as_bytes().to_vec()) else {
            return Ok(());
        };
        let mut program = CreateProgram::new(
            wgsl,
            text!("vs"),
            text!("fs"),
            FullscreenQuad::layout(),
            Shape::flat(ColourFormat::Bgra8Srgb),
        );
        program.bindings = vec![Binding { group: 0, binding: 0, kind: BindingKind::Uniform { bytes: 16 } }];
        self.phase = InteractivePhase::MakingProgram { mesh };
        turn.to(path::<Renderer>(())).ask(&program, &InteractiveCtx::MakeProgram)?;

        Ok(())
    }

    #[answer]
    fn on_program(
        &mut self,
        (answered, ctx): (Answered<Programmed>, InteractiveCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if ctx != InteractiveCtx::MakeProgram {
            return Ok(());
        }
        let Answered::Yes(Programmed::Made(program)) = answered else {
            return Ok(());
        };
        let InteractivePhase::MakingProgram { mesh } = self.phase else {
            return Ok(());
        };
        let Ok(initial) = turn.put(self.encode_tint()) else {
            return Ok(());
        };
        self.phase = InteractivePhase::MakingUniforms { mesh, program };
        turn.to(path::<Renderer>(())).ask(&CreateUniforms { bytes: initial }, &InteractiveCtx::MakeUniforms)?;

        Ok(())
    }

    #[answer]
    fn on_uniforms(
        &mut self,
        (answered, ctx): (Answered<Uniformed>, InteractiveCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if ctx != InteractiveCtx::MakeUniforms {
            return Ok(());
        }
        let Answered::Yes(Uniformed::Made(uniforms)) = answered else {
            return Ok(());
        };
        let InteractivePhase::MakingUniforms { mesh, program } = self.phase else {
            return Ok(());
        };
        let place = Place {
            mesh,
            instances: Drawn::Count(1),
            joins: vec![Join::to::<Interface>(
                Frame::Main(WindowId::PRIMARY),
                program,
                vec![Bind { group: 0, binding: 0, to: RenderResource::Uniforms(uniforms) }],
            )],
        };
        self.phase = InteractivePhase::Placing { uniforms };
        turn.to(path::<Renderer>(())).ask(&place, &InteractiveCtx::PlaceQuad)?;

        Ok(())
    }

    #[answer]
    fn on_placed(
        &mut self,
        (answered, ctx): (Answered<Placed>, InteractiveCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if ctx != InteractiveCtx::PlaceQuad {
            return Ok(());
        }
        let Answered::Yes(Placed::Made(placement)) = answered else {
            return Ok(());
        };
        let InteractivePhase::Placing { uniforms } = self.phase else {
            return Ok(());
        };
        self.phase = InteractivePhase::Ready { uniforms };
        turn.to(path::<Renderer>(())).send(&DrawList {
            entries: vec![
                Entry::Draw { placement, pointer: Pointer::Ignores },
                Entry::Keys { frame: Frame::Main(WindowId::PRIMARY), keys: KeySet::All, blocks: true },
            ],
        })?;
        self.update_tint(turn)
    }

    #[answer]
    fn on_write(
        &mut self,
        (_answered, _ctx): (Answered<FileWritten>, InteractiveCtx),
        _: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        Ok(())
    }
}

impl Upgrades for InteractivePlaytestScenario {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}
