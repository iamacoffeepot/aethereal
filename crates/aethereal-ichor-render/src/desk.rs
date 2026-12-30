//! A program that draws the stage on a real GPU with no window: its own frames are handed to the renderer, and read
//! back by asking it. The tests of this crate and, by the feature `harness`, of the cast draw with it.

use crate::stage::Stage;
use crate::{
    Character, Direct, Enter, Entered, EntityId, Grounded, Leave, Left, Likeness, Look, Material, Mount, Opens, Output,
    OutputTexture, Replace, Replaced, SetGround, SetMood, SetSuspended, SetTimeScale, SetWind, StageSettings,
    StepStage, StorybookMood,
};
use aethereal_actor::{Answered, Prepare, Render, Requests, Tick};
use aethereal_data::{Plain, text, to_bytes};
use aethereal_ichor_mesh::{Baker, Detail};
use aethereal_ichor_rig::{Contact, Intent, RigSpec, Wind};
use aethereal_ichor_sdf::{Form, RigidPose, Terrain};
use aethereal_math::{Quat, Vec3};
use aethereal_render::frame::Size;
use aethereal_render::mapping::{Mapped, Mapping};
use aethereal_render::readback::{Pixels, ReadBack, Readable};
use aethereal_render::shape::ColourFormat;
use aethereal_render::stats::FrameBudget;
use aethereal_render::surface::{Front, Handing, WindowFormat};
use aethereal_render::texture::{TextureFormat, TextureId};
use aethereal_render::timing::{TimeFrame, Timed};
use aethereal_render::{Gpu, Renderer, RendererConfig};
use aethereal_substrate::harness::Turned;
use aethereal_substrate::harness::{Asked, Harness, Steps, Unheard, desk};
use aethereal_substrate::{Bootstrap, Bootstrapping, EngineSettings, Feed, Host, Unbuilt};
use aethereal_window::{Event, InitialWindows, Mode, Opening, Surface, WindowFeed, WindowId, Windows};
use core::any::Any;
use core::f32::consts::FRAC_PI_2;
use core::time::Duration;
use std::env;

/// The pictures' size, which a figure of a metre and three quarters fills.
pub const WIDTH: u32 = 480;
pub const HEIGHT: u32 = 640;

const DETAIL: Detail = Detail { cell_meters: 0.016, halvings: 2 };

desk!(
    pub struct Easel(Kept);
);

#[derive(Default)]
pub struct Kept {
    windows: Vec<WindowFeed>,
    gpu: Vec<(wgpu::Device, Handing, Requests<Mapping>, Feed<Mapped>)>,
    ends: Vec<Box<dyn Any>>,
}

impl Kept {
    #[must_use]
    pub fn window(&self) -> WindowId {
        self.windows[0].window()
    }
}

impl Bootstrap<Easel> for Windows {
    const SECTION: &'static str = "windows";
    type Settings = ();
    type Needs = ();
    type Provides = (InitialWindows,);

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, Easel, Self>) -> Result<(InitialWindows,), Unbuilt> {
        let mut opening = Opening::new(cx.source(), cx.controller());
        let window = opening.open(text!("easel"), EASEL, Mode::Windowed, true);
        let (config, hosting) = opening.config();
        cx.begin(&(), config)?;

        let windows = InitialWindows::found(cx, window.window(), &[])?;
        cx.host().windows.push(window);
        cx.host().ends.push(Box::new(hosting));

        Ok((windows,))
    }
}

/// A Vulkan adapter's device with timestamps if it has them, or a noop one where there is none.
#[must_use]
pub fn device() -> (wgpu::Device, wgpu::Queue) {
    let described = wgpu::InstanceDescriptor {
        backends: wgpu::Backends::VULKAN,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    };
    let instance = wgpu::Instance::new(described);
    let opened = pollster::block_on(async {
        let adapter = instance.request_adapter(&wgpu::RequestAdapterOptions::default()).await.ok()?;
        let required_features = adapter.features() & wgpu::Features::TIMESTAMP_QUERY;
        adapter.request_device(&wgpu::DeviceDescriptor { required_features, ..Default::default() }).await.ok()
    });
    opened.unwrap_or_else(|| wgpu::Device::noop(&wgpu::DeviceDescriptor::default()))
}

/// Whether there is an adapter to draw on. Where there is none a test that looks at pixels ends early, but in CI,
/// which sets `AETHEREAL_REQUIRE_GPU`, it fails.
///
/// # Panics
///
/// Where a run must have an adapter and has none.
#[must_use]
pub fn draws() -> bool {
    let described = wgpu::InstanceDescriptor {
        backends: wgpu::Backends::VULKAN,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    };
    let instance = wgpu::Instance::new(described);
    let is_there = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())).is_ok();
    let is_required = env::var_os("AETHEREAL_REQUIRE_GPU").is_some_and(|value| !value.is_empty() && value != "0");
    assert!(is_there || !is_required, "no Vulkan adapter to draw on");
    is_there
}

impl Bootstrap<Easel> for Renderer {
    const SECTION: &'static str = "renderer";
    type Settings = ();
    type Needs = (InitialWindows,);
    type Provides = ();

    async fn bootstrap(
        (): (),
        (windows,): (InitialWindows,),
        cx: &mut Bootstrapping<'_, Easel, Self>,
    ) -> Result<(), Unbuilt> {
        let (device, queue) = device();
        let gpu = cx.hand(Gpu::new(device.clone(), queue));
        let (front, fronting) = Front::new(FrameBudget::UNTOLD);
        let front = cx.hand(front);
        let (presenting, presents) = cx.controller();
        let (mapping, mappings) = cx.controller();
        let (mapped, mapped_feed) = cx.source();
        let (surfaced, surfaced_feed) = cx.source();
        let window = windows.first().id();
        let drawn = vec![WindowFormat { window, format: ColourFormat::Rgba8Srgb }];
        let roots = cx.root_list();
        let config = RendererConfig { gpu, front, presenting, windows: drawn, mapping, mapped, surfaced, roots };
        cx.begin(&(), config)?;

        let kept = cx.host();
        kept.gpu.push((device, fronting.hand(window), mappings, mapped_feed));
        kept.ends.extend([Box::new(fronting) as Box<dyn Any>, Box::new(presents), Box::new(surfaced_feed)]);

        Ok(())
    }
}

/// A picture as it was shown: sRGB bytes, row by row from the top.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture(pub Vec<[u8; 4]>);

impl Picture {
    #[must_use]
    pub fn at(&self, column: u32, row: u32) -> [u8; 4] {
        self.0[(row * WIDTH + column) as usize]
    }

    /// The red, green, and blue about a pixel, each the mean of five by five, which evens the grain out.
    pub fn about(&self, (column, row): (u32, u32)) -> Vec3 {
        let pixels = (row - 2..=row + 2).flat_map(|row| (column - 2..=column + 2).map(move |column| (column, row)));
        let sum = pixels.fold(Vec3::ZERO, |sum, (column, row)| {
            let [red, green, blue, _] = self.at(column, row).map(f32::from);
            sum + Vec3::new(red, green, blue)
        });
        sum / 25.0
    }

    /// The most any channel of any pixel differs from the other picture's, and the pixel.
    #[must_use]
    pub fn most_apart(&self, other: &Self) -> Option<(u8, usize)> {
        let apart = |(one, other): (&[u8; 4], &[u8; 4])| one.iter().zip(other).map(|(a, b)| a.abs_diff(*b)).max();
        self.0.iter().zip(&other.0).enumerate().filter_map(|(at, pixels)| Some((apart(pixels)?, at))).max()
    }
}

/// The pixel that `at` shows in, seen from `look`.
///
/// # Panics
///
/// Where it is out of the picture.
#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a place in the picture is a pixel of it")]
#[expect(clippy::cast_precision_loss, reason = "a picture's sides are small")]
#[must_use]
pub fn pixel(look: &Look, at: Vec3) -> (u32, u32) {
    let seen = look.eye.rotation.conjugate() * (at - look.eye.translation);
    let (across, up) = (seen.x / -seen.z, seen.y / -seen.z);
    let scale = HEIGHT as f32 * 0.5 / (look.vertical_radians * 0.5).tan();
    let (column, row) = (across.mul_add(scale, WIDTH as f32 * 0.5), up.mul_add(-scale, HEIGHT as f32 * 0.5));
    let is_inside = (2.0..(WIDTH - 2) as f32).contains(&column) && (2.0..(HEIGHT - 2) as f32).contains(&row);
    assert!(is_inside, "{at:?} is out of the picture: {column} {row}");
    (column as u32, row as u32)
}

/// Seen straight down from `height` metres over the origin, with `-Z` up the picture.
#[must_use]
pub fn from_above(height: f32) -> Look {
    let rotation = Quat::from_axis_angle(Vec3::X, -FRAC_PI_2);
    Look { eye: RigidPose { rotation, translation: Vec3::Y * height }, ..Look::default() }
}

/// The stage with its harness, and a word for each thing a test does with it.
pub struct Studio {
    pub harness: Harness<Easel>,
    /// The window's size, in pixels.
    window: Surface,
}

const EASEL: Surface = Surface { width: WIDTH, height: HEIGHT, scale: 1.0 };

impl Studio {
    /// The stage on the easel's window.
    pub fn open() -> Result<Self, Unheard> {
        Self::begun(StageSettings::default())
    }

    /// The stage in a texture of `size` and `format`, with the easel's window left to itself.
    pub fn offscreen(size: Size, format: TextureFormat) -> Result<Self, Unheard> {
        Self::begun(StageSettings { opens: Opens::Offscreen { size, format } })
    }

    fn begun(stage: StageSettings) -> Result<Self, Unheard> {
        let program = Easel::program()
            .with_cycle::<(Tick, Prepare, Render)>()
            .with_engine(Self::engine())
            .root::<Windows>()
            .root::<Renderer>()
            .root::<Baker>()
            .root_with::<Stage>(stage)
            .draws::<(Stage,)>();
        Self::over(program.build().map_err(|error| Unheard::Program(error.to_string()))?)
    }

    /// Room for a character's documents and what is baked of them.
    #[must_use]
    pub fn engine() -> EngineSettings {
        EngineSettings { read_limit: 1 << 26, blob_bytes: 1 << 30, ..EngineSettings::default() }
    }

    /// The stage of `built`, a program that lists what [`Studio::open`] does and roots of its own beside it.
    pub fn over(built: Easel) -> Result<Self, Unheard> {
        let mut harness = Harness::over(built)?;
        Steps::engine(harness.host()).record_turns();
        harness.settle_blocking();

        Ok(Self { harness, window: EASEL })
    }

    /// Makes the window `width` by `height` pixels, to be timed at: a [`Picture`] is of the size it was opened at.
    ///
    /// # Panics
    ///
    /// Where the window has closed.
    pub fn resize(&mut self, width: u32, height: u32) {
        self.window = Surface { width, height, scale: 1.0 };
        let heard = self.harness.host().kept().windows[0].push(Event::Resized(self.window));
        heard.unwrap_or_else(|closed| panic!("the window is open: {closed:?}"));
    }

    /// Runs a cycle after `by` with no frame to draw it on.
    pub fn pass(&mut self, by: Duration) {
        self.harness.advance(by);
        self.harness.settle_blocking();
    }

    /// Hands the renderer a frame, runs a cycle after `by`, and brings in what the GPU mapped.
    ///
    /// # Panics
    ///
    /// Where the GPU is lost.
    pub fn cycle(&mut self, by: Duration) {
        let kept = self.harness.host().kept();
        let (device, hand, ..) = &kept.gpu[0];
        hand.put(device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d { width: self.window.width, height: self.window.height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        }));
        self.pass(by);

        let (device, _, mappings, mapped) = &self.harness.host().kept().gpu[0];
        for mapping in mappings.take() {
            let mapped = mapped.clone();
            mapping.start(move |done| {
                let _ = mapped.push(done);
            });
        }
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap_or_else(|error| panic!("the GPU goes on: {error}"));

        self.harness.settle_blocking();
    }

    /// Advances ticks of a sixtieth of a second until `asked` is answered, without rendering intermediate frames.
    pub fn hear<O>(&mut self, asked: Asked<O>) -> Result<Answered<O>, Unheard>
    where
        O: aethereal_data::Kind + aethereal_data::Decode<aethereal_actor::Actors>,
    {
        self.harness.settle_blocking();
        if !self.harness.is_answered(&asked) {
            for _ in 0..8 {
                self.pass(Duration::from_micros(16_667));
            }
        }
        self.harness.answer(asked)
    }

    /// Runs drawn cycles of a sixtieth of a second until `asked` is answered, for requests settled by a rendered frame.
    fn hear_drawn<O>(&mut self, asked: Asked<O>) -> Result<Answered<O>, Unheard>
    where
        O: aethereal_data::Kind + aethereal_data::Decode<aethereal_actor::Actors>,
    {
        for _ in 0..8 {
            if self.harness.is_answered(&asked) {
                break;
            }
            self.cycle(Duration::from_micros(16_667));
        }
        self.harness.answer(asked)
    }

    pub fn character(&mut self, form: &Form, rig: &RigSpec, materials: &[Material]) -> Result<Character, Unheard> {
        let form = self.document(form)?;
        let rig = self.document(rig)?;
        Ok(Character {
            form,
            sculpts: Vec::new(),
            rig,
            materials: materials.to_vec(),
            likeness: Likeness::PLAIN,
            detail: DETAIL,
        })
    }

    /// Keeps `document` as a blob.
    ///
    /// # Panics
    ///
    /// Where `document` is not written.
    pub fn document<T: Plain>(&mut self, document: &T) -> Result<aethereal_actor::Bytes, Unheard> {
        self.harness.put(to_bytes(document).unwrap_or_else(|error| panic!("it is written: {error}")))
    }

    pub fn enter(&mut self, entity: u16, at: Vec3, character: Character) -> Result<Answered<Entered>, Unheard> {
        self.enter_turned(entity, at, 0.0, character)
    }

    /// Enters `character` turned by `yaw` radians about the vertical.
    pub fn enter_turned(
        &mut self,
        entity: u16,
        at: Vec3,
        yaw: f32,
        character: Character,
    ) -> Result<Answered<Entered>, Unheard> {
        let asked = self.ask_to_enter(entity, at, yaw, character)?;
        self.hear(asked)
    }

    /// Asks for an entry, and runs no cycle.
    pub fn ask_to_enter(
        &mut self,
        entity: u16,
        at: Vec3,
        yaw: f32,
        character: Character,
    ) -> Result<Asked<Entered>, Unheard> {
        let stage = self.harness.root::<Stage>();
        let at = RigidPose { rotation: Quat::from_axis_angle(Vec3::Y, yaw), translation: at };
        self.harness.ask(stage, &Enter { entity: EntityId(entity), at, character })
    }

    pub fn replace(&mut self, entity: u16, character: Character) -> Result<Answered<Replaced>, Unheard> {
        let stage = self.harness.root::<Stage>();
        let asked = self.harness.ask(stage, &Replace { entity: EntityId(entity), character })?;
        self.hear(asked)
    }

    pub fn lay(&mut self, terrain: &Terrain, materials: &[Material]) -> Result<Answered<Grounded>, Unheard> {
        let stage = self.harness.root::<Stage>();
        let terrain = self.document(terrain)?;
        let asked = self.harness.ask(stage, &SetGround { terrain, materials: materials.to_vec() })?;
        self.hear(asked)
    }

    pub fn light(&mut self, mood: StorybookMood) -> Result<(), Unheard> {
        let stage = self.harness.root::<Stage>();
        self.harness.tell(stage, &SetMood { mood, over_nanos: 0 })
    }

    /// Has the wind turn to `wind`, which takes it a few seconds.
    pub fn blow(&mut self, wind: Wind) -> Result<(), Unheard> {
        let stage = self.harness.root::<Stage>();
        self.harness.tell(stage, &SetWind { wind })
    }

    /// Has the stage's time go at `scale` of the engine's.
    pub fn pace(&mut self, scale: f32) -> Result<(), Unheard> {
        let stage = self.harness.root::<Stage>();
        self.harness.tell(stage, &SetTimeScale { scale })
    }

    /// Has the stage rest, or wake.
    pub fn suspend(&mut self, suspended: bool) -> Result<(), Unheard> {
        let stage = self.harness.root::<Stage>();
        self.harness.tell(stage, &SetSuspended { suspended })
    }

    /// Has the stage's time go on by `delta_nanos` at the next cycle.
    pub fn step(&mut self, delta_nanos: u64) -> Result<(), Unheard> {
        let stage = self.harness.root::<Stage>();
        self.harness.tell(stage, &StepStage { delta_nanos })
    }

    /// Has `entity` do as `intent` says from now on.
    pub fn direct(&mut self, entity: u16, intent: Intent) -> Result<(), Unheard> {
        let stage = self.harness.root::<Stage>();
        self.harness.tell(stage, &Direct { entity: EntityId(entity), intent })
    }

    pub fn leave(&mut self, entity: u16) -> Result<Answered<Left>, Unheard> {
        let stage = self.harness.root::<Stage>();
        let asked = self.harness.ask(stage, &Leave { entity: EntityId(entity) })?;
        self.hear(asked)
    }

    pub fn see_from(&mut self, look: Look) -> Result<(), Unheard> {
        let stage = self.harness.root::<Stage>();
        self.harness.tell(stage, &look)
    }

    pub fn mount(&mut self, mount: Mount) -> Result<(), Unheard> {
        let stage = self.harness.root::<Stage>();
        self.harness.tell(stage, &mount)
    }

    /// The next frame, drawn as no time passes.
    ///
    /// # Panics
    ///
    /// Where the frame is not read.
    pub fn picture(&mut self) -> Result<Picture, Unheard> {
        let window = self.harness.host().kept().window();
        self.read_back(Readable::NextFrame(window))
    }

    /// Where the stage draws, once its frames are made.
    pub fn output(&mut self) -> Result<Answered<Output>, Unheard> {
        let stage = self.harness.root::<Stage>();
        let asked = self.harness.ask(stage, &OutputTexture)?;
        self.hear(asked)
    }

    /// What `texture`, of four bytes a pixel, holds after another frame drawn as no time passes.
    ///
    /// # Panics
    ///
    /// Where the texture is not read.
    pub fn picture_in(&mut self, texture: TextureId) -> Result<Picture, Unheard> {
        self.cycle(Duration::ZERO);
        self.read_back(Readable::Texture(texture))
    }

    fn read_back(&mut self, of: Readable) -> Result<Picture, Unheard> {
        let renderer = self.harness.root::<Renderer>();
        let asked = self.harness.ask(renderer, &ReadBack { of })?;
        for _ in 0..3 {
            self.cycle(Duration::ZERO);
            if self.harness.is_answered(&asked) {
                break;
            }
        }
        match self.harness.answer(asked)? {
            Answered::Yes(Pixels::Read { pixels, .. }) => {
                let bytes = self.harness.read(&pixels).unwrap_or_default();
                Ok(Picture(bytes.as_chunks::<4>().0.to_vec()))
            }
            refused => panic!("a frame is read: {refused:?}"),
        }
    }

    /// The turns run since the last time this was asked, in their order.
    pub fn turned(&mut self) -> Vec<Turned> {
        Steps::engine(self.harness.host()).take_turned()
    }

    /// The scene as the stage last wrote it, and the ground it last heard was drawn.
    pub fn stage(&mut self) -> Result<&Stage, Unheard> {
        let stage = self.harness.root::<Stage>();
        self.harness.state(stage)
    }

    /// The soles of all who stand in the scene, as the stage was last told.
    pub fn soles(&mut self) -> Result<Vec<Contact>, Unheard> {
        Ok(self.stage()?.scene.footprints.iter().flat_map(|told| &told.soles).copied().collect())
    }

    /// What the GPU took over each pass of a frame.
    pub fn timed(&mut self) -> Result<Answered<Timed>, Unheard> {
        let renderer = self.harness.root::<Renderer>();
        let asked = self.harness.ask(renderer, &TimeFrame)?;
        self.hear_drawn(asked)
    }
}
