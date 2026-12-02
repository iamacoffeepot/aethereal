//! [`BarPrefs`], how the owner has the Ticket Bar laid out: whether it is open and on which tab, how wide, docked
//! where, and how tall its list and its ticket detail are drawn.

use aethereal_data::Plain;

/// The heights the `Tickets` and `Logs` lists are kept between, in logical pixels.
const LIST_HEIGHTS: (f32, f32) = (120.0, 720.0);

/// The heights the ticket detail's picture is kept between, in logical pixels.
const PREVIEW_HEIGHTS: (f32, f32) = (220.0, 820.0);

/// Which tab is active inside the expanded Ticket Bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.overlay.ticket_bar_tab")]
pub enum BarTab {
    New,
    Tickets,
    Logs,
}

/// How the owner has the Ticket Bar laid out.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "aether.overlay.ticket_bar_prefs")]
pub struct BarPrefs {
    pub expanded: bool,
    pub tab: BarTab,
    pub wide: bool,
    pub dock_top: bool,
    pub tray_list_height: f32,
    pub preview_height: f32,
}

impl Default for BarPrefs {
    fn default() -> Self {
        Self {
            expanded: false,
            tab: BarTab::New,
            wide: false,
            dock_top: false,
            tray_list_height: 240.0,
            preview_height: 360.0,
        }
    }
}

impl BarPrefs {
    /// These prefs with each height kept within its bounds, as a version that bounded them otherwise may have left
    /// them.
    #[must_use]
    pub const fn clamped(self) -> Self {
        Self {
            tray_list_height: self.tray_list_height.clamp(LIST_HEIGHTS.0, LIST_HEIGHTS.1),
            preview_height: self.preview_height.clamp(PREVIEW_HEIGHTS.0, PREVIEW_HEIGHTS.1),
            ..self
        }
    }

    /// Whether the bar is expanded on `tab`.
    #[must_use]
    pub fn shows(&self, tab: BarTab) -> bool {
        self.expanded && self.tab == tab
    }

    /// Grows the list by a grip's drag of `by`, which pulls away from the edge the bar is docked to.
    pub const fn resize_list(&mut self, by: f32) {
        self.tray_list_height = (self.tray_list_height + self.away(by)).clamp(LIST_HEIGHTS.0, LIST_HEIGHTS.1);
    }

    /// Grows the ticket detail by a grip's drag of `by`, which pulls away from the edge the bar is docked to.
    pub const fn resize_preview(&mut self, by: f32) {
        self.preview_height = (self.preview_height + self.away(by)).clamp(PREVIEW_HEIGHTS.0, PREVIEW_HEIGHTS.1);
    }

    /// A drag of `by` down the screen, as growth away from the docked edge.
    const fn away(&self, by: f32) -> f32 {
        if self.dock_top {
            by
        } else {
            -by
        }
    }
}

#[cfg(test)]
mod tests {
    use super::BarPrefs;

    #[test]
    fn drags_grow_away_from_the_docked_edge_within_bounds() {
        // Catches a grip that grows the wrong way on one dock, or a height dragged past its bounds.
        let mut bottom = BarPrefs::default();
        bottom.resize_list(-40.0);
        bottom.resize_preview(10_000.0);

        assert_eq!(bottom.tray_list_height, 280.0);
        assert_eq!(bottom.preview_height, 220.0);

        let mut top = BarPrefs { dock_top: true, ..BarPrefs::default() };
        top.resize_list(-40.0);

        assert_eq!(top.tray_list_height, 200.0);
    }

    #[test]
    fn clamped_bounds_heights_a_move_carried() {
        // Catches a move that carries a height an older version left out of bounds.
        let carried = BarPrefs { tray_list_height: 5.0, preview_height: 5_000.0, ..BarPrefs::default() }.clamped();

        assert_eq!((carried.tray_list_height, carried.preview_height), (120.0, 820.0));
    }
}
