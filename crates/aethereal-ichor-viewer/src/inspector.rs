//! [`Inspector`], a part (ADR-0056: Parts): a [`Viewport`] beside a drawer of the assets that can be opened in it.

use crate::driver::StageCommand;
use crate::state::AssetStatus;
use crate::view::{Viewport, ViewportProps};
use aethereal_data::{Plain, text};
use aethereal_ichor_asset::{AssetKind, AssetManifest, RigBinding, RigFamily};
use aethereal_lattice::controls::{
    AlertTone, ChromeButton, InlineAlert, ListRow, SplitCollapse, SplitPane, TagBadge, Tone,
};
use aethereal_lattice::palette::{Ink, Palette, Surface};
use aethereal_lattice::styles::{Spacing, body_small, mono_small, row_bar, surfaced};
use aethereal_ui::Axis;
use aethereal_ui::prelude::*;
use alloc::vec::Vec;
#[cfg(feature = "bloomery")]
use {aethereal_ichor_asset::DiscoveredAsset, alloc::string::ToString};

/// The drawer's share of the width, as it opens.
const DRAWER_RATIO: f32 = 0.28;

/// Whose an asset is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.viewer.asset_origin")]
pub enum AssetOrigin {
    /// The branch's that is looked at.
    Local,
    /// Another branch's, seen through a link: to be drawn, and not written to.
    Linked,
}

impl AssetOrigin {
    const fn label(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Linked => "link",
        }
    }
}

/// An asset as the drawer lists it.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "ichor.viewer.asset_summary")]
pub struct AssetSummary {
    /// The directory of its bundle, from the root that was searched: what tells it from the others, as an asset linked
    /// twice is found twice. Empty for the root.
    pub bundle: Str,
    /// What it is called.
    pub name: Str,
    /// What it is.
    pub kind: AssetKind,
    /// Whose motions it plays, or whom it moves, if it says.
    pub rig_family: RigBinding,
    /// Whose it is.
    pub origin: AssetOrigin,
}

impl AssetSummary {
    /// The asset of `manifest`, whose bundle is at `bundle`.
    #[must_use]
    pub fn new(bundle: Str, manifest: &AssetManifest, origin: AssetOrigin) -> Self {
        Self {
            bundle,
            name: manifest.name.clone(),
            kind: manifest.kind,
            rig_family: manifest.rig_family.clone(),
            origin,
        }
    }

    /// What it is and whom it fits, in a line.
    fn describe(&self) -> Str {
        let kind = self.kind;
        match &self.rig_family {
            RigBinding::Unrigged => text!("{kind:?}"),
            RigBinding::Family(RigFamily::Custom(family)) => text!("{kind:?} / {family}"),
            RigBinding::Family(family) => text!("{kind:?} / {family:?}"),
        }
    }
}

#[cfg(feature = "bloomery")]
impl From<&DiscoveredAsset> for AssetSummary {
    fn from(found: &DiscoveredAsset) -> Self {
        let bundle = found.bundle().map_or_else(Str::empty, |bundle| Str::from_owned(bundle.to_string()));
        let origin = if found.via_link {
            AssetOrigin::Linked
        } else {
            AssetOrigin::Local
        };

        Self::new(bundle, &found.manifest, origin)
    }
}

/// What an [`Inspector`] hands up.
#[derive(Debug, Clone, PartialEq)]
pub enum InspectorOut {
    /// For its holder to send the stage.
    Stage(StageCommand),
    /// For its holder to load, and enter or put in the last one's place: the asset whose bundle is here.
    Open {
        /// As [`AssetSummary::bundle`] has it.
        bundle: Str,
    },
}

/// Which asset the drawer has marked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.viewer.asset_mark")]
enum Marked {
    Nothing,
    /// The one at this place in the list.
    Asset(u32),
}

/// One row of the drawer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetRow {
    pub place: u32,
    pub name: Str,
    pub about: Str,
    pub origin: Str,
    pub is_marked: bool,
}

/// A viewport, the assets it can show, and what became of the last one opened.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "ichor.viewer.inspector")]
pub struct Inspector {
    viewport: Viewport,
    assets: Vec<AssetSummary>,
    marked: Marked,
    drawer_ratio: f32,
    collapsed: SplitCollapse,
}

aethereal_ui::style! {
    inspector_root(p: &Palette): surfaced(p, Surface::Deepest, Ink::Divider) {
        width: fill,
        height: fill,
        align_items: Alignment::Stretch,
    }
    head(p: &Palette): row_bar {
        width: fill,
        padding: Spacing::pad_xy(Spacing::Sm, Spacing::Xs),
        background: p.surface(Surface::Sheet),
        shrink: 0.0,
    }
    split { width: fill, grow: 1.0, basis: px(0.0), min_height: px(0.0) }
    drawer(p: &Palette) {
        width: fill,
        height: fill,
        padding: Spacing::Sm.pad_all(),
        gap: Spacing::Sm.gap_rows(),
        background: p.surface(Surface::Sheet),
        align_items: Alignment::Stretch,
    }
    list { width: fill, grow: 1.0, basis: px(0.0), min_height: px(0.0) }
}

aethereal_ui::part! { Inspector, (palette: Palette) -> InspectorOut,
    Column { style: inspector_root(&palette),
        Row { style: head(&palette),
            ChromeButton { palette: palette, tone: Tone::selected_if(self.collapsed == SplitCollapse::None), click => self.toggle_drawer(), "Assets" }
            Text { style: mono_small(&palette, Ink::Dim), "{self.headline()}" }
        }
        SplitPane {
            ..,
            style: split,
            palette: palette,
            axis: Axis::Row,
            ratio: self.drawer_ratio,
            default_ratio: DRAWER_RATIO,
            min_ratio: 0.15,
            max_ratio: 0.6,
            min_first_pixels: 200.0,
            min_second_pixels: 320.0,
            collapsed: self.collapsed,
            change => self.set_drawer_ratio(),
            Column { style: drawer(&palette),
                InlineAlert { .., palette: palette, tone: self.status_tone(), title: self.status_title(), detail: self.status_detail(), dismiss => self.clear_status() }
                Scroll { .., style: list, items: self.rows() as row key row.place,
                    ListRow { .., palette: palette, title: row.name, subtitle: row.about, selected: row.is_marked, click => self.open(row.place),
                        TagBadge { palette: palette, text: row.origin }
                    }
                }
                Text { style: body_small(&palette, Ink::Dim), "{self.count_label()}" }
            }
            self.viewport: Viewport { palette: palette, out => self.command() }
        }
    }
}

#[aethereal_ui::events]
impl Inspector {
    #[expect(clippy::unused_self, reason = "a part's event is handed to a method")]
    fn command(&mut self, command: StageCommand) -> InspectorOut {
        InspectorOut::Stage(command)
    }

    /// Marks the asset at `place`, and asks for it. It is loading from here on, until its holder says otherwise.
    fn open(&mut self, place: u32) -> Option<InspectorOut> {
        let bundle = usize::try_from(place).ok().and_then(|place| self.assets.get(place))?.bundle.clone();
        self.marked = Marked::Asset(place);
        self.set_status(AssetStatus::Loading);

        Some(InspectorOut::Open { bundle })
    }

    const fn toggle_drawer(&mut self) {
        self.collapsed = match self.collapsed {
            SplitCollapse::None => SplitCollapse::First,
            SplitCollapse::First | SplitCollapse::Second => SplitCollapse::None,
        };
    }

    const fn set_drawer_ratio(&mut self, ratio: f32) {
        self.drawer_ratio = ratio;
    }

    fn clear_status(&mut self) {
        self.set_status(AssetStatus::Empty);
    }
}

impl Inspector {
    /// An inspector of `viewport`, with its drawer open and nothing in it.
    #[must_use]
    pub const fn new(viewport: Viewport) -> Self {
        Self {
            viewport,
            assets: Vec::new(),
            marked: Marked::Nothing,
            drawer_ratio: DRAWER_RATIO,
            collapsed: SplitCollapse::None,
        }
    }

    /// Its viewport.
    #[must_use]
    pub const fn viewport(&self) -> &Viewport {
        &self.viewport
    }

    /// Its viewport, to be changed by more than its controls.
    pub const fn viewport_mut(&mut self) -> &mut Viewport {
        &mut self.viewport
    }

    /// Lists `assets`, in their order. The one that was marked stays so if it is still there.
    pub fn list(&mut self, assets: Vec<AssetSummary>) {
        let bundle = self.marked_asset().map(|asset| asset.bundle.clone());
        let place = (0..).zip(&assets).find(|(_, asset)| Some(&asset.bundle) == bundle.as_ref());
        self.marked = place.map_or(Marked::Nothing, |(place, _)| Marked::Asset(place));
        self.assets = assets;
    }

    /// Says what became of the asset that was asked for.
    pub fn set_status(&mut self, status: AssetStatus) {
        self.viewport.state_mut().set_asset(status);
    }

    /// Has the stage draw at the size that `screen` laid the viewport's canvas out at, as [`Viewport::laid_out`] does.
    /// `at` is where the inspector's holder placed it.
    #[must_use]
    pub fn laid_out(&mut self, screen: &Screen, at: &KeyPath) -> Option<StageCommand> {
        self.viewport.laid_out(screen, &viewport_at(at))
    }

    fn marked_asset(&self) -> Option<&AssetSummary> {
        match self.marked {
            Marked::Nothing => None,
            Marked::Asset(place) => usize::try_from(place).ok().and_then(|place| self.assets.get(place)),
        }
    }

    fn status(&self) -> &AssetStatus {
        self.viewport.state().asset()
    }

    /// The marked asset and what became of it, which is still read when the drawer is shut.
    fn headline(&self) -> Str {
        let title = self.status().title();
        self.marked_asset().map_or_else(|| Str::from_static(title), |asset| text!("{} - {title}", asset.name))
    }

    fn status_title(&self) -> Str {
        Str::from_static(self.status().title())
    }

    fn status_detail(&self) -> Str {
        self.status().detail()
    }

    fn status_tone(&self) -> AlertTone {
        match self.status() {
            AssetStatus::Empty | AssetStatus::Loading => AlertTone::Info,
            AssetStatus::Loaded => AlertTone::Success,
            AssetStatus::OutdatedLayout { .. } => AlertTone::Warn,
            AssetStatus::WrongKind { .. } | AssetStatus::MissingFile { .. } | AssetStatus::Error { .. } => {
                AlertTone::Error
            }
        }
    }

    fn rows(&self) -> Vec<AssetRow> {
        let row = |(place, asset): (u32, &AssetSummary)| AssetRow {
            place,
            name: asset.name.clone(),
            about: asset.describe(),
            origin: Str::from_static(asset.origin.label()),
            is_marked: self.marked == Marked::Asset(place),
        };

        (0..).zip(&self.assets).map(row).collect()
    }

    fn count_label(&self) -> Str {
        match self.assets.len() {
            0 => text!("No assets found"),
            1 => text!("1 asset"),
            count => text!("{count} assets"),
        }
    }
}

/// Where the [`Viewport`] is of an [`Inspector`] placed at `at`: the second pane of the split, which is second in the
/// column.
#[must_use]
pub fn viewport_at(at: &KeyPath) -> KeyPath {
    at.child(Segment::Place(1)).child(Segment::Place(1))
}

#[cfg(test)]
mod tests {
    use super::{AssetOrigin, AssetSummary, Inspector, InspectorEvent, InspectorOut};
    use crate::driver::StageCommand;
    use crate::state::{AssetStatus, ViewerState};
    use crate::view::{Viewport, ViewportEvent};
    use aethereal_ichor_asset::{AssetKind, RigBinding, RigFamily};
    use aethereal_ichor_render::EntityId;
    use aethereal_ui::{Part, Raised, Str, text};
    use alloc::vec;
    use alloc::vec::Vec;

    fn asset(bundle: Str, origin: AssetOrigin) -> AssetSummary {
        let rig_family = RigBinding::Family(RigFamily::Humanoid);
        AssetSummary { bundle, name: text!("Sample"), kind: AssetKind::Character, rig_family, origin }
    }

    fn inspector() -> Inspector {
        let mut inspector = Inspector::new(Viewport::new(ViewerState::new(EntityId(1))));
        inspector
            .list(vec![asset(text!("cast/one"), AssetOrigin::Local), asset(text!("linked/one"), AssetOrigin::Linked)]);

        inspector
    }

    #[test]
    fn an_opened_asset_is_told_by_its_bundle_and_stays_marked_as_the_list_changes() {
        // Catches two assets of one name, or one asset linked twice, opened for each other, and a mark that stays at its
        // place in a list whose assets have moved.
        let mut inspector = inspector();
        let opened = inspector.on(Raised::Event(InspectorEvent::Open(1)));
        assert_eq!(opened, Some(InspectorOut::Open { bundle: text!("linked/one") }));
        assert_eq!(*inspector.status(), AssetStatus::Loading);
        assert_eq!(inspector.on(Raised::Event(InspectorEvent::Open(2))), None);

        inspector.list(vec![asset(text!("linked/one"), AssetOrigin::Linked)]);
        assert_eq!(inspector.rows().iter().map(|row| row.is_marked).collect::<Vec<_>>(), [true]);
        inspector.list(vec![asset(text!("cast/one"), AssetOrigin::Local)]);
        assert_eq!(inspector.rows().iter().map(|row| row.is_marked).collect::<Vec<_>>(), [false]);
    }

    #[test]
    fn a_linked_asset_says_so() {
        // Catches another branch's asset shown as one that can be edited here.
        let rows = inspector().rows();
        assert_eq!(rows.iter().map(|row| row.origin.as_str()).collect::<Vec<_>>(), ["local", "link"]);
        assert_eq!(rows[0].about, "Character / Humanoid");
    }

    #[test]
    fn what_the_viewport_hands_up_is_handed_on() {
        // Catches a viewport whose controls do nothing once it is placed in an inspector.
        let raised = Raised::Event(InspectorEvent::Viewport(ViewportEvent::TogglePause));
        let handed = inspector().on(raised);
        assert!(matches!(handed, Some(InspectorOut::Stage(StageCommand::TimeScale(scale))) if scale.scale == 0.0));
    }
}
