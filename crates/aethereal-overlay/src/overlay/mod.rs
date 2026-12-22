//! The overlay's actor (ADR-0053): a root on the program's first window, and a screen of the widget library (ADR-0056),
//! which lays out and draws its band and console in its own draw list in the window's interface pass, declares the keys
//! it hears, and takes in what its list reaches. It subscribes to its window for its size, and to the engine's tools
//! root for the tools the console calls; as it begins it spawns the worker of its own tools and offers them. It serves
//! no tool itself: the worker mails it what needs its state.
//!
//! ```text
//! Tick, FrameStats, GpuTimes, the engine's figures and log ──> the band's and the console's state
//! Prepare ──> view (`view`): the band's primitives and the console's widgets ──> the library lays out and draws
//! the backtick, Escape, Tab, Up, Down, Page Up, Page Down ──> Controls::key;  the line's edit and submit ──> events
//! the line submitted ──> CallTool to the tools root ──> Called ──> printed into the scrollback
//! a relay's Relays ──> kept;  its ShowSessions, ShowEvents, ShowAsk ──> the chat ──> Chat to the relay (ADR-0057);
//!   its ShowDeclined ──> printed in the console's open tab
//! begun ──> spawn OverlayTools ──> Offer `mark`, `memory`, `set_theme` with it as their worker
//! first listed ──> Offer the chat's words with the same worker
//! the worker's Marked ──> a mark kept;  Choice ──> the palette of the theme named, ThemesShown;
//!   ChatWord ──> Chat to the link, Worded
//! ```

#[cfg(all(test, feature = "bundled", not(target_arch = "wasm32")))]
mod bundled_tests;
mod chat;
mod console;
mod controls;
mod host;
mod stats;
#[cfg(test)]
mod tests;
mod themed;
mod tools;
mod view;

pub use console::{Calling, Offering};
pub use host::{OverlayHost, OverlayHostConfig};

use crate::chat::Chats;
use crate::console::{Alerts, Console};
use crate::frames::{Figures, FrameTimes};
use crate::gpu::{GpuFigures, GpuTiming};
use crate::layout::CONSOLE_SHARE;
use crate::lines::FrameLines;
use crate::marks::Marks;
use crate::meters::{EngineMemory, MeterHistories};
use crate::relay::{ChatRelay, Relaying, Relays, SubscribeChat};
use crate::stop::Stop;
use crate::tools::{ChatWord, Choice, Marked, OpacitiesShown, OpacityChoice, OverlayTools, ThemesShown, Worded};
use aethereal_actor::{
    ActorRef, Answered, Anywhere, Beginning, Fault, Portability, Portable, Speaks, TakeOverError, Tick, Turn, Upgrade,
    Upgrades, actor, path,
};
use aethereal_data::{ActorPath, Bound, Kind, PathSegment};
use aethereal_lattice::palette::Palette;
use aethereal_render::pass::Interface;
use aethereal_render::stats::{FrameBudget, FrameStats, GpuTimes};
use aethereal_sessions::{ShowAsk, ShowDeclined, ShowEvents, ShowSessions};
use aethereal_tools::{Called, Offered, Sheets, Tools};
use aethereal_ui::{PinConfig, Screen, Target, Unpin};
use chat::Linking;
use stats::Columns;
use themed::Themed;

/// How often the figures beneath the chart, and the engine's memory for the meters, are worked out again while the
/// overlay is shown: four times a second. The library writes a text again only when what it shows changes.
const FIGURES_EVERY_NANOS: u64 = 250_000_000;

/// How often the engine's recent log is read while the overlay is shown: about once a second (ADR-0053).
const LOGS_EVERY_NANOS: u64 = 1_000_000_000;

/// The dev overlay: it steps through its stops at each backtick its window hears, and while it is shown keeps each
/// cycle's time, each frame's statistics, and the GPU's time over each frame's passes, which its band shows against
/// the frame budget the renderer's statistics bring. At the console's stop its line takes every key of the window, and
/// its panel the pointer and the wheel over it, and its line calls the engine's tools. While it is hidden it draws
/// nothing and hears no `Tick` and no statistics, only its window, the backtick, its tools' worker, and the library's
/// `Prepare`, whose tree is then the same each frame, so nothing is laid out or sent and the renderer counts nothing for
/// it.
#[derive(Bound, Portability)]
#[kind(name = "aether.overlay")]
pub struct Overlay {
    stop: Stop,
    /// What the widget library keeps of the overlay's screen: its size, its widgets' state, and what it drew.
    ui: Screen,
    frames: FrameTimes,
    /// How many columns the charts and the meters' graphs were last cut into, from the boxes the screen laid them out
    /// in.
    columns: Columns,
    /// The frame time the chart measures each cycle against, as the renderer's statistics last said: the program's own,
    /// which follows its present mode and the display its window is on (ADR-0053: Frame statistics). Until they first
    /// say, the fallback refresh, drawn as a reference.
    budget: FrameBudget,
    /// The GPU's time over each frame's passes as the renderer tells it, or that the device has no timestamps.
    gpu: GpuTiming,
    /// The figures beneath the GPU's graph, as they were last worked out.
    gpu_figures: GpuFigures,
    /// Each frame's draws, triangles, and bytes uploaded, as its statistics tell them.
    lines: FrameLines,
    /// The figures beneath the chart, as they were last worked out.
    figures: Figures,
    /// The program's time from which the figures are next worked out.
    figures_due_nanos: u64,
    console: Console,
    marks: Marks,
    /// The warnings and errors logged since the console was last opened.
    alerts: Alerts,
    /// The engine's memory as the band's meters last read it, four times a second while it is shown.
    memory: EngineMemory,
    /// The last minute of the meters with no limit, process, guests, and GPU, which their rows graph.
    histories: MeterHistories,
    /// The step the engine's recent log is next read from (ADR-0053: Logs in the console).
    logs_since: u64,
    /// The program's time from which the log is next read.
    logs_due_nanos: u64,
    /// The chat the engine's link shows it through its relay, which the console shows once the hub lists the sessions
    /// (ADR-0057).
    chats: Chats,
    /// What carries the chat to the engine's link, once an actor says it does.
    linking: Linking,
    /// The share of the window's height the console takes, as its grip was last dragged: the engine's own, never sent.
    console_share: f32,
    /// The program's time as the latest `Tick` told it, which the session tabs' status icons pulse by.
    now_nanos: u64,
    /// The colours the overlay draws in, of the theme `set_theme` last named, lichen grey until it names one: the
    /// engine's own, as the console's height is, never sent and not kept past the engine's end.
    palette: Themed,
    /// The worker of every tool the overlay offers, spawned as it begins: the chat's words are offered with it too,
    /// once the hub lists the sessions.
    tools: ActorRef<OverlayTools>,
}

#[cfg(all(feature = "bundled", not(target_arch = "wasm32")))]
impl aethereal_ui::DefaultPin for Overlay {
    const PIN: aethereal_ui::PinName = aethereal_ui::PinName::new("overlay");
    const LAYER: aethereal_ui::PinLayer = aethereal_ui::PinLayer::Top;
    const WASM: &'static [u8] = include_bytes!(env!("AETHEREAL_OVERLAY_WASM"));
}

#[actor(parent = Anywhere, key = u64, with(aethereal_ui::screen), depends(Tools), spawns(OverlayTools))]
impl Overlay {
    /// Begins its screen in the window's interface pass, hidden (hearing backtick), subscribes to `Tools`, spawns and
    /// offers its [`OverlayTools`] worker, and attaches to [`ChatRelay`] if the program lists one.
    fn begin(config: PinConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let target = Target::of::<Interface>(config.frame);
        let ui = Screen::begin(target, config.viewport, turn)?;
        turn.to(path::<Tools>(())).send(&aethereal_tools::Subscribe)?;
        let tools = Self::spawn_tools(turn)?;
        let relay_path = ActorPath::from_root(&PathSegment::new(ChatRelay::NAME, &()));
        if let Some(relay) = turn.resolve(&relay_path).and_then(|found| turn.cast::<(SubscribeChat,)>(found)) {
            turn.to(relay).send(&SubscribeChat)?;
        }

        Ok(Self {
            stop: Stop::Hidden,
            ui,
            frames: FrameTimes::default(),
            columns: Columns::FIRST,
            budget: FrameBudget::UNTOLD,
            gpu: GpuTiming::default(),
            gpu_figures: GpuFigures::default(),
            lines: FrameLines::default(),
            figures: Figures::default(),
            figures_due_nanos: 0,
            console: Console::default(),
            marks: Marks::default(),
            alerts: Alerts::default(),
            memory: EngineMemory::Unread,
            histories: MeterHistories::default(),
            logs_since: 0,
            logs_due_nanos: 0,
            chats: Chats::default(),
            linking: Linking::Unlinked,
            console_share: CONSOLE_SHARE,
            now_nanos: 0,
            palette: Themed::default(),
            tools,
        })
    }

    #[tell]
    #[allow(clippy::unnecessary_wraps, reason = "handler returns Result<(), Fault>")]
    #[allow(clippy::unused_self, reason = "handler takes &mut self")]
    fn unpin(&mut self, _: Unpin, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.close();

        Ok(())
    }

    #[on]
    fn tick(&mut self, tick: Tick, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_tick(tick, turn)
    }

    #[tell]
    fn frame_stats(&mut self, stats: FrameStats) -> Result<(), Fault> {
        self.handle_frame_stats(stats)
    }

    #[tell]
    fn gpu_times(&mut self, told: GpuTimes) -> Result<(), Fault> {
        self.handle_gpu_times(told)
    }

    #[tell]
    fn sheets(&mut self, sheets: Sheets) -> Result<(), Fault> {
        self.handle_sheets(sheets)
    }

    #[answer]
    fn called(&mut self, mail: (Answered<Called>, Calling), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_called(mail, turn)
    }

    #[answer]
    fn offered(&mut self, mail: (Answered<Offered>, Offering), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_offered(mail, turn)
    }

    #[tell]
    fn marked(&mut self, marked: Marked) -> Result<(), Fault> {
        self.handle_marked(marked)
    }

    #[tell]
    fn show_sessions(&mut self, shown: ShowSessions, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_show_sessions(shown, turn)
    }

    #[tell]
    fn show_events(&mut self, shown: ShowEvents) -> Result<(), Fault> {
        self.handle_show_events(shown)
    }

    #[tell]
    fn show_ask(&mut self, ask: ShowAsk, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_show_ask(ask, turn)
    }

    #[tell]
    fn show_declined(&mut self, declined: ShowDeclined, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_show_declined(&declined, turn)
    }

    #[tell]
    fn relays(&mut self, mail: Relays, turn: &mut Turn<'_, Self, Speaks<Relaying>>) -> Result<(), Fault> {
        self.handle_relays(mail, turn)
    }

    #[request]
    fn choice(&mut self, choice: Choice) -> Result<ThemesShown, Fault> {
        self.handle_choice(choice)
    }

    #[request]
    fn opacity_choice(&mut self, choice: OpacityChoice) -> Result<OpacitiesShown, Fault> {
        self.handle_opacity_choice(choice)
    }

    #[request]
    fn chat_word(&mut self, word: ChatWord, turn: &mut Turn<'_, Self>) -> Result<Worded, Fault> {
        self.handle_chat_word(word, turn)
    }
}

impl Upgrades for Overlay {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }

    fn take_over(old: Portable<Self>) -> Result<Self, TakeOverError> {
        let Some(ui) = old.form.ui? else {
            return Err(TakeOverError::missing("ui"));
        };
        let Some(tools) = old.form.tools? else {
            return Err(TakeOverError::missing("tools"));
        };

        Ok(Self {
            stop: old.form.stop?.unwrap_or(Stop::Hidden),
            ui,
            frames: old.form.frames?.unwrap_or_default(),
            columns: old.form.columns?.unwrap_or(Columns::FIRST),
            budget: old.form.budget?.unwrap_or(FrameBudget::UNTOLD),
            gpu: old.form.gpu?.unwrap_or_default(),
            gpu_figures: old.form.gpu_figures?.unwrap_or_default(),
            lines: old.form.lines?.unwrap_or_default(),
            figures: old.form.figures?.unwrap_or_default(),
            figures_due_nanos: old.form.figures_due_nanos?.unwrap_or(0),
            console: old.form.console?.unwrap_or_default(),
            marks: old.form.marks?.unwrap_or_default(),
            alerts: old.form.alerts?.unwrap_or_default(),
            memory: old.form.memory?.unwrap_or(EngineMemory::Unread),
            histories: old.form.histories?.unwrap_or_default(),
            logs_since: old.form.logs_since?.unwrap_or(0),
            logs_due_nanos: old.form.logs_due_nanos?.unwrap_or(0),
            chats: old.form.chats?.unwrap_or_default(),
            linking: old.form.linking?.unwrap_or(Linking::Unlinked),
            console_share: old.form.console_share?.unwrap_or(CONSOLE_SHARE),
            now_nanos: old.form.now_nanos?.unwrap_or(0),
            palette: old.form.palette?.map_or_else(Themed::default, |saved| {
                let saved = saved.palette();

                Themed::new(&Palette::of(saved.theme(), saved.opacity()))
            }),
            tools,
        })
    }
}
