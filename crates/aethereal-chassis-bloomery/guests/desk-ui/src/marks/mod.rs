//! Marks for `Desk` (ADR-0061): the hanko seal stacked from three silhouettes tinted apart, plus Studio
//! transport and rail-collapse SVG glyphs, each a small document of filled shapes beside this module, drawn by an
//! [`Svg`] at any size.

#[cfg(test)]
mod tests;

use aethereal_math::Vec2;
use aethereal_render::text::Colour;
use aethereal_ui::prelude::*;
use aethereal_ui::{Arrange, Cycle, Draws, Laid, Measuring, Offer, Stateless, Widget};
use core::f32::consts::TAU;
use std::sync::LazyLock;

/// A document of the seal or Studio transport glyph, each a layer or icon the desk draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Document {
    SealHero,
    Seal,
    Blossom,
    Stamens,
    Play,
    Pause,
    PanelRightClose,
    PanelLeftClose,
    DrawerPanel,
    Reload,
    Archive,
    PopOut,
    MoreHorizontal,
    Folder,
    File,
    GitBranch,
    History,
    ProviderAntigravity,
    ProviderClaude,
    ProviderCodex,
    ProviderGemini,
    ProviderGeneric,
    StageSquare,
    AgentPersistent,
    AgentEphemeral,
    AgentThinking,
    AgentDone,
    AgentPaused,
    AgentError,
    CodeFile,
    Inbox,
    Fullscreen,
}

static SEAL_HERO: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Document::SealHero.text()));
static SEAL: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Document::Seal.text()));
static BLOSSOM: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Document::Blossom.text()));
static STAMENS: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Document::Stamens.text()));
static PLAY: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Document::Play.text()));
static PAUSE: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Document::Pause.text()));
static PANEL_RIGHT_CLOSE: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Document::PanelRightClose.text()));
static PANEL_LEFT_CLOSE: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Document::PanelLeftClose.text()));
static DRAWER_PANEL: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Document::DrawerPanel.text()));
static RELOAD: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Document::Reload.text()));
static ARCHIVE: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Document::Archive.text()));
static POP_OUT: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Document::PopOut.text()));
static MORE_HORIZONTAL: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Document::MoreHorizontal.text()));
static FOLDER: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Document::Folder.text()));
static FILE: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Document::File.text()));
static GIT_BRANCH: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Document::GitBranch.text()));
static HISTORY: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Document::History.text()));
static PROVIDER_ANTIGRAVITY: LazyLock<SvgSource> =
    LazyLock::new(|| SvgSource::new(Document::ProviderAntigravity.text()));
static PROVIDER_CLAUDE: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Document::ProviderClaude.text()));
static PROVIDER_CODEX: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Document::ProviderCodex.text()));
static PROVIDER_GEMINI: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Document::ProviderGemini.text()));
static PROVIDER_GENERIC: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Document::ProviderGeneric.text()));
static STAGE_SQUARE: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Document::StageSquare.text()));
static AGENT_PERSISTENT: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Document::AgentPersistent.text()));
static AGENT_EPHEMERAL: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Document::AgentEphemeral.text()));
static AGENT_THINKING: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Document::AgentThinking.text()));
static AGENT_DONE: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Document::AgentDone.text()));
static AGENT_PAUSED: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Document::AgentPaused.text()));
static AGENT_ERROR: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Document::AgentError.text()));
static CODE_FILE: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Document::CodeFile.text()));
static INBOX: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Document::Inbox.text()));
static FULLSCREEN: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Document::Fullscreen.text()));

impl Document {
    pub const ALL: [Self; 32] = [
        Self::SealHero,
        Self::Seal,
        Self::Blossom,
        Self::Stamens,
        Self::Play,
        Self::Pause,
        Self::PanelRightClose,
        Self::PanelLeftClose,
        Self::DrawerPanel,
        Self::Reload,
        Self::Archive,
        Self::PopOut,
        Self::MoreHorizontal,
        Self::Folder,
        Self::File,
        Self::GitBranch,
        Self::History,
        Self::ProviderAntigravity,
        Self::ProviderClaude,
        Self::ProviderCodex,
        Self::ProviderGemini,
        Self::ProviderGeneric,
        Self::StageSquare,
        Self::AgentPersistent,
        Self::AgentEphemeral,
        Self::AgentThinking,
        Self::AgentDone,
        Self::AgentPaused,
        Self::AgentError,
        Self::CodeFile,
        Self::Inbox,
        Self::Fullscreen,
    ];

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::SealHero => "seal_hero",
            Self::Seal => "seal",
            Self::Blossom => "blossom",
            Self::Stamens => "stamens",
            Self::Play => "play",
            Self::Pause => "pause",
            Self::PanelRightClose => "panel_right_close",
            Self::PanelLeftClose => "panel_left_close",
            Self::DrawerPanel => "drawer_panel",
            Self::Reload => "reload",
            Self::Archive => "archive",
            Self::PopOut => "pop_out",
            Self::MoreHorizontal => "more_horizontal",
            Self::Folder => "folder",
            Self::File => "file",
            Self::GitBranch => "git_branch",
            Self::History => "history",
            Self::ProviderAntigravity => "provider_antigravity",
            Self::ProviderClaude => "provider_claude",
            Self::ProviderCodex => "provider_codex",
            Self::ProviderGemini => "provider_gemini",
            Self::ProviderGeneric => "provider_generic",
            Self::StageSquare => "stage_square",
            Self::AgentPersistent => "agent_persistent",
            Self::AgentEphemeral => "agent_ephemeral",
            Self::AgentThinking => "agent_thinking",
            Self::AgentDone => "agent_done",
            Self::AgentPaused => "agent_paused",
            Self::AgentError => "agent_error",
            Self::CodeFile => "code_file",
            Self::Inbox => "inbox",
            Self::Fullscreen => "fullscreen",
        }
    }

    #[must_use]
    pub const fn text(self) -> &'static str {
        match self {
            Self::SealHero => include_str!("seal_hero.svg"),
            Self::Seal => include_str!("seal.svg"),
            Self::Blossom => include_str!("blossom.svg"),
            Self::Stamens => include_str!("stamens.svg"),
            Self::Play => include_str!("play.svg"),
            Self::Pause => include_str!("pause.svg"),
            Self::PanelRightClose => include_str!("panel_right_close.svg"),
            Self::PanelLeftClose => include_str!("panel_left_close.svg"),
            Self::DrawerPanel => include_str!("drawer_panel.svg"),
            Self::Reload => include_str!("reload.svg"),
            Self::Archive => include_str!("archive.svg"),
            Self::PopOut => include_str!("pop_out.svg"),
            Self::MoreHorizontal => include_str!("more_horizontal.svg"),
            Self::Folder => include_str!("folder.svg"),
            Self::File => include_str!("file.svg"),
            Self::GitBranch => include_str!("git_branch.svg"),
            Self::History => include_str!("history.svg"),
            Self::ProviderAntigravity => include_str!("provider_antigravity.svg"),
            Self::ProviderClaude => include_str!("provider_claude.svg"),
            Self::ProviderCodex => include_str!("provider_codex.svg"),
            Self::ProviderGemini => include_str!("provider_gemini.svg"),
            Self::ProviderGeneric => include_str!("provider_generic.svg"),
            Self::StageSquare => include_str!("stage_square.svg"),
            Self::AgentPersistent => include_str!("agent_persistent.svg"),
            Self::AgentEphemeral => include_str!("agent_ephemeral.svg"),
            Self::AgentThinking => include_str!("agent_thinking.svg"),
            Self::AgentDone => include_str!("agent_done.svg"),
            Self::AgentPaused => include_str!("agent_paused.svg"),
            Self::AgentError => include_str!("agent_error.svg"),
            Self::CodeFile => include_str!("code_file.svg"),
            Self::Inbox => include_str!("inbox.svg"),
            Self::Fullscreen => include_str!("fullscreen.svg"),
        }
    }

    fn source(self) -> SvgSource {
        let source: &LazyLock<SvgSource> = match self {
            Self::SealHero => &SEAL_HERO,
            Self::Seal => &SEAL,
            Self::Blossom => &BLOSSOM,
            Self::Stamens => &STAMENS,
            Self::Play => &PLAY,
            Self::Pause => &PAUSE,
            Self::PanelRightClose => &PANEL_RIGHT_CLOSE,
            Self::PanelLeftClose => &PANEL_LEFT_CLOSE,
            Self::DrawerPanel => &DRAWER_PANEL,
            Self::Reload => &RELOAD,
            Self::Archive => &ARCHIVE,
            Self::PopOut => &POP_OUT,
            Self::MoreHorizontal => &MORE_HORIZONTAL,
            Self::Folder => &FOLDER,
            Self::File => &FILE,
            Self::GitBranch => &GIT_BRANCH,
            Self::History => &HISTORY,
            Self::ProviderAntigravity => &PROVIDER_ANTIGRAVITY,
            Self::ProviderClaude => &PROVIDER_CLAUDE,
            Self::ProviderCodex => &PROVIDER_CODEX,
            Self::ProviderGemini => &PROVIDER_GEMINI,
            Self::ProviderGeneric => &PROVIDER_GENERIC,
            Self::StageSquare => &STAGE_SQUARE,
            Self::AgentPersistent => &AGENT_PERSISTENT,
            Self::AgentEphemeral => &AGENT_EPHEMERAL,
            Self::AgentThinking => &AGENT_THINKING,
            Self::AgentDone => &AGENT_DONE,
            Self::AgentPaused => &AGENT_PAUSED,
            Self::AgentError => &AGENT_ERROR,
            Self::CodeFile => &CODE_FILE,
            Self::Inbox => &INBOX,
            Self::Fullscreen => &FULLSCREEN,
        };

        SvgSource::clone(source)
    }
}

/// The turn of one petal, a fifth of a turn: what the blossom turns by in one cycle and still looks as it did.
const PETAL_TURN: f32 = TAU / 5.0;

/// The hanko seal frame: the hero double frame when `twin`, else the compact one.
#[must_use]
pub fn seal(twin: bool) -> SvgSource {
    if twin {
        Document::SealHero.source()
    } else {
        Document::Seal.source()
    }
}

/// The five-petal blossom.
#[must_use]
pub fn blossom() -> SvgSource {
    Document::Blossom.source()
}

/// The blossom heart and stamens.
#[must_use]
pub fn stamens() -> SvgSource {
    Document::Stamens.source()
}

/// Simulation play triangle SVG glyph.
#[must_use]
pub fn play() -> SvgSource {
    Document::Play.source()
}

/// Simulation pause twin-bar SVG glyph.
#[must_use]
pub fn pause() -> SvgSource {
    Document::Pause.source()
}

/// Rail collapse icon oriented toward the active dock edge (`left_side`).
#[must_use]
pub fn panel_collapse(left_side: bool) -> SvgSource {
    if left_side {
        Document::PanelLeftClose.source()
    } else {
        Document::PanelRightClose.source()
    }
}

/// Studio drawer toggle icon (Queue · Review · Files).
#[must_use]
pub fn drawer_panel() -> SvgSource {
    Document::DrawerPanel.source()
}

/// The blossom turn, in radians clockwise, at `phase` of its cycle in `[0, 1)`.
#[must_use]
pub fn bloom_turn(phase: f32) -> f32 {
    let eased = phase - (TAU * phase).sin() / TAU;

    PETAL_TURN * eased
}

/// Circular refresh arrow glyph for the Files tab reload action.
#[must_use]
pub fn reload() -> SvgSource {
    Document::Reload.source()
}

/// Lidded archive storage box glyph for archiving a project in the left Projects Sidebar.
#[must_use]
pub fn archive() -> SvgSource {
    Document::Archive.source()
}

/// Pop-out diagonal arrow glyph for opening an agent on the full stage.
#[must_use]
pub fn pop_out() -> SvgSource {
    POP_OUT.clone()
}

/// Three-dot horizontal overflow menu glyph.
#[must_use]
pub fn more_horizontal() -> SvgSource {
    MORE_HORIZONTAL.clone()
}

/// Folder glyph for directory rows in the Files browser.
#[must_use]
pub fn folder() -> SvgSource {
    FOLDER.clone()
}

/// Document glyph for source file rows in the Files browser.
#[must_use]
pub fn file() -> SvgSource {
    FILE.clone()
}

/// Branch glyph for the Files branch selector and agent tab context menu header.
#[must_use]
pub fn git_branch() -> SvgSource {
    GIT_BRANCH.clone()
}

/// History clock glyph for the lightweight Chat history popover trigger.
#[must_use]
pub fn history() -> SvgSource {
    HISTORY.clone()
}

/// Geometric orbital glyph representing the Antigravity provider.
#[must_use]
pub fn provider_antigravity() -> SvgSource {
    PROVIDER_ANTIGRAVITY.clone()
}

/// Geometric starburst rosette glyph representing the Claude provider.
#[must_use]
pub fn provider_claude() -> SvgSource {
    PROVIDER_CLAUDE.clone()
}

/// Geometric terminal hexagon glyph representing the Codex provider.
#[must_use]
pub fn provider_codex() -> SvgSource {
    PROVIDER_CODEX.clone()
}

/// Geometric four-point diamond star glyph representing the Gemini provider.
#[must_use]
pub fn provider_gemini() -> SvgSource {
    PROVIDER_GEMINI.clone()
}

/// Geometric concentric node glyph for custom or unmapped providers.
#[must_use]
pub fn provider_generic() -> SvgSource {
    PROVIDER_GENERIC.clone()
}

/// Returns the monochrome geometric mark for an ACP provider profile name.
#[must_use]
pub fn provider_icon(profile: &str) -> SvgSource {
    match profile.trim().to_ascii_lowercase().as_str() {
        "" | "agy" | "antigravity" => provider_antigravity(),
        "claude" => provider_claude(),
        "codex" => provider_codex(),
        "gemini" => provider_gemini(),
        _ => provider_generic(),
    }
}

/// Clean rounded square glyph for Stage rows in the unified project tree.
#[must_use]
pub fn stage_square() -> SvgSource {
    STAGE_SQUARE.clone()
}

/// Circle-core glyph representing a persistent colony agent.
#[must_use]
pub fn agent_persistent() -> SvgSource {
    AGENT_PERSISTENT.clone()
}

/// Lighter open ring glyph representing an ephemeral colony agent.
#[must_use]
pub fn agent_ephemeral() -> SvgSource {
    AGENT_EPHEMERAL.clone()
}

/// Arc glyph representing an agent actively executing an LLM cortex turn.
#[must_use]
pub fn agent_thinking() -> SvgSource {
    AGENT_THINKING.clone()
}

/// Checkmark glyph representing a completed ephemeral agent awaiting auto-archive.
#[must_use]
pub fn agent_done() -> SvgSource {
    AGENT_DONE.clone()
}

/// Dashed hollow ring glyph representing a paused agent.
#[must_use]
pub fn agent_paused() -> SvgSource {
    AGENT_PAUSED.clone()
}

/// Exclamation glyph representing a faulted or compile-errored agent.
#[must_use]
pub fn agent_error() -> SvgSource {
    AGENT_ERROR.clone()
}

/// Code brackets glyph representing an agent Code Stage tab or source button.
#[must_use]
pub fn code_file() -> SvgSource {
    CODE_FILE.clone()
}

/// Mailbox tray glyph representing the Human Inbox Stage tab.
#[must_use]
pub fn inbox() -> SvgSource {
    INBOX.clone()
}

/// Four-corner fullscreen frame glyph differentiating Fullscreen Play Mode from simulation Resume (`Play`).
#[must_use]
pub fn fullscreen() -> SvgSource {
    FULLSCREEN.clone()
}

/// Period of one full clockwise revolution for a `Thinking` agent mark, in milliseconds.
pub const THINKING_SPIN_PERIOD_MILLIS: u32 = 900;

/// Period of one full opacity pulse cycle for a `Reflex` agent mark, in milliseconds.
pub const REFLEX_PULSE_PERIOD_MILLIS: u32 = 1_400;

/// Targeted animation mode for [`AgentStatusMark`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MarkMotion {
    /// Crisp static vector mark (`Resting`, `NeedsYou`, `Done`, `Paused`, `Error`, `Stage`).
    #[default]
    Static,
    /// Continuous clockwise rotation on `aethereal-ui`'s targeted animation fast path (`Thinking`).
    Spin,
    /// Smooth calm opacity pulse between `0.45` and `1.0` (`Reflex`).
    Pulse,
}

/// Lifecycle status vector mark with zero-reflow targeted rotation (`Thinking`) or opacity pulse (`Reflex`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AgentStatusMark {
    pub source: SvgSource,
    pub fit: PictureFit,
    pub motion: MarkMotion,
}

impl Widget for AgentStatusMark {
    type State = Stateless;

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    fn same_layout(&self, other: &Self) -> bool {
        self.source == other.source && self.fit == other.fit
    }

    fn measure(&self, style: &Style, measuring: &mut Measuring<'_>, _offer: Offer) -> Vec2 {
        let side = match style.width {
            Length::Pixels(pixels) if pixels.is_finite() => pixels.max(1.0),
            _ => 12.0,
        };
        Vec2::splat(side * measuring.scale())
    }

    fn svg_source(&self) -> Option<&SvgSource> {
        Some(&self.source)
    }

    fn draw(&self, _: &Stateless, style: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        match self.motion {
            MarkMotion::Static => {
                Svg::draw_mark(&self.source, self.fit, 0.0, style, laid, draws);
            }
            MarkMotion::Spin => {
                let cycle = Cycle::new(THINKING_SPIN_PERIOD_MILLIS);
                let angle = draws.animate_cycle(cycle).map_or(0.0, |phase| phase * TAU);
                Svg::draw_mark(&self.source, self.fit, angle, style, laid, draws);
            }
            MarkMotion::Pulse => {
                let cycle = Cycle::new(REFLEX_PULSE_PERIOD_MILLIS);
                let alpha_scale =
                    draws.animate_cycle(cycle).map_or(1.0, |phase| 0.275_f32.mul_add((phase * TAU).cos(), 0.725));
                let mut tinted = style.clone();
                tinted.colour = Colour { alpha: style.colour.alpha * alpha_scale, ..style.colour };
                Svg::draw_mark(&self.source, self.fit, 0.0, &tinted, laid, draws);
            }
        }
    }
}
