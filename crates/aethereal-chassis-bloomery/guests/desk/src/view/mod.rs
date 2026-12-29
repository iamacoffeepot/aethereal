//! Declarative view markup for the Studio v5 [`Desk`](super::Desk) workspace, split into focused [`aethereal_ui::subview!`] modules.

pub mod bloom_modal;
pub mod lens_strip;
pub mod projects_sidebar;
pub mod right_panel;
pub mod stage;
pub mod titlebar;

pub use bloom_modal::BloomModalNode;
pub use lens_strip::LensStripNode;
pub use projects_sidebar::ProjectsSidebarNode;
pub use right_panel::RightPanelNode;
pub use right_panel::chat::{ChatPaneNode, ChatThreadNode};
pub use right_panel::composer::ComposerNode;
pub use right_panel::export::ExportPaneNode;
pub use right_panel::files::FilesPaneNode;
pub use right_panel::queue::QueuePaneNode;
pub use right_panel::swarm::SwarmPaneNode;
pub use stage::{
    AgentStageNode, FileStageNode, HistoryStageNode, ReviewDomainCardsNode, ReviewPreviewBarNode, ReviewStageNode,
    SwarmStageNode,
};
pub use titlebar::TitlebarNode;

use crate::Desk;
use crate::Visibility;
use crate::canvas::{InspectOverlay, MarkupCanvas, WindowResizeEdge};
use crate::pins::TargetHighlight;
use crate::styles::{
    blank_stage_canvas, bloom_modal_scrim, compact_glyph_slot, edge_handle_btn, edge_handle_content, edge_handle_dock,
    spacer, tip_box, tip_text, whole, win_corner_cap, win_edge_horiz, win_edge_vert, win_perimeter_cap_row,
    win_perimeter_mid_row, workspace_body, workspace_frame,
};
use aethereal_lattice::controls::Lightbox;
use aethereal_ui::prelude::*;
use aethereal_window::ResizeDirection;

aethereal_ui::view! { Desk, ui,
    Stack { style: whole,
        Stack { style: whole,
            Column {
                name: blank_stage_canvas,
                show: self.show_stage_placeholder_canvas(),
                style: blank_stage_canvas(
                    self.blank_stage_left_pixels(),
                    self.blank_stage_top_pixels(),
                    self.blank_stage_width_pixels(),
                    self.blank_stage_height_pixels(),
                ) {
                    background: self.blank_stage_backdrop_colour(),
                    align_items: Alignment::Center,
                    justify_content: Distribute::Center,
                },
                subview stage::BlankStageCard { show: self.show_blank_stage_hint() }
            }
        }
        MarkupCanvas {
            name: markup_canvas,
            style: whole,
            mode: self.effective_tool(),
            listen_stage_click: self.listen_stage_click(),
            strokes: self.strokes,
            preview: self.pen_preview(),
            pins: self.picked_pins(),
            action => self.on_stage_canvas(),
        }
        Column { style: whole,
            subview titlebar::Titlebar { show: self.show_titlebar() }
            Stack { style: workspace_body,
                Stack {
                    style: workspace_frame,
            subview lens_strip::LensStrip { show: self.show_stage_lens_strip() }
            subview stage::FileStage { show: self.show_file_stage_surface() }
            subview stage::HistoryStage { show: self.show_history_stage_surface() }
            subview stage::AgentStage { show: self.show_agent_stage_surface() }
            subview stage::ReviewPreviewBar { show: self.is_review_live_mode() }
            subview stage::ReviewStage { show: self.show_review_diff_surface() }
            subview stage::SwarmStage { show: self.show_swarm_stage_surface() }
            subview right_panel::RightPanel { show: self.right_panel_open() }
            subview projects_sidebar::ProjectsSidebar { show: self.projects_sidebar_open() }
                }
                Column {
            show: self.state.visibility() == Visibility::Minimized,
            style: edge_handle_dock(self.is_left_rail()),
            Tooltip { side: Side::Above, delay: self.tip_delay(),
                Button {
                    name: pill_btn,
                    style: edge_handle_btn(self.theme),
                    click => self.toggle_play_direct(),
                    Column { style: edge_handle_content,
                        Svg { ..,
                            style: compact_glyph_slot(self.chevron_colour()),
                            source: self.edge_handle_chevron(),
                            fit: PictureFit::Contain,
                        }
                    }
                }
                Column { style: tip_box(self.theme),
                    Text { style: tip_text(self.theme), "Open Bloomery Studio Dock (F1)" }
                }
            }
        }
            }
        }
        Button {
            name: bloom_modal_scrim,
            show: self.bloom_modal_open(),
            style: bloom_modal_scrim(self.theme),
            click => self.close_bloom_modal(),
        }
        subview bloom_modal::BloomModal { show: self.bloom_modal_open() }
        Lightbox {
            palette: self.lattice_palette(),
            state: self.review_lightbox_state(),
            action => self.on_review_lightbox(),
        }
        TargetHighlight { name: target_highlight, style: whole, targets: self.pin_highlights() }
        InspectOverlay {
            name: inspect_overlay,
            style: whole,
            active: self.is_inspect(),
            stage_id: self.inspect_stage_id(),
            left_inset: self.projects_sidebar_width_pixels(),
            top_inset: self.titlebar_height_pixels(),
            hovered: self.hovered_inspect(),
            drag_pos: self.dock_drag_pos(),
            drag_target: self.dock_drag_target(),
            action => self.on_inspect(),
        }
        Column {
            show: self.show_window_resize_edges(),
            style: whole,
            Row { style: win_perimeter_cap_row,
                WindowResizeEdge { style: win_corner_cap, direction: ResizeDirection::NorthWest, rim_colour: self.sidebar_rim(), action => self.on_window_chrome() }
                WindowResizeEdge { name: win_resize_north, style: win_edge_horiz, direction: ResizeDirection::North, rim_colour: self.sidebar_rim(), action => self.on_window_chrome() }
                WindowResizeEdge { style: win_corner_cap, direction: ResizeDirection::NorthEast, rim_colour: self.sidebar_rim(), action => self.on_window_chrome() }
            }
            Row { style: win_perimeter_mid_row,
                WindowResizeEdge { name: win_resize_west, style: win_edge_vert, direction: ResizeDirection::West, rim_colour: self.sidebar_rim(), action => self.on_window_chrome() }
                Column { style: spacer }
                WindowResizeEdge { name: win_resize_east, style: win_edge_vert, direction: ResizeDirection::East, rim_colour: self.sidebar_rim(), action => self.on_window_chrome() }
            }
            Row { style: win_perimeter_cap_row,
                WindowResizeEdge { style: win_corner_cap, direction: ResizeDirection::SouthWest, rim_colour: self.sidebar_rim(), action => self.on_window_chrome() }
                WindowResizeEdge { name: win_resize_south, style: win_edge_horiz, direction: ResizeDirection::South, rim_colour: self.sidebar_rim(), action => self.on_window_chrome() }
                WindowResizeEdge { style: win_corner_cap, direction: ResizeDirection::SouthEast, rim_colour: self.sidebar_rim(), action => self.on_window_chrome() }
            }
        }
    }
}

impl DeskNode {
    /// Constructs a [`DeskNode`] inside the Right Panel's Chat pane.
    #[must_use]
    pub const fn chat(node: ChatPaneNode) -> Self {
        Self::RightPanel(RightPanelNode::ChatPane(node))
    }

    #[must_use]
    pub const fn chat_col() -> Self {
        Self::RightPanel(RightPanelNode::ChatPane(ChatPaneNode::ChatThread(ChatThreadNode::ChatCol)))
    }

    /// Constructs a [`DeskNode`] inside the Right Panel's docked Composer.
    #[must_use]
    pub const fn composer(node: ComposerNode) -> Self {
        Self::RightPanel(RightPanelNode::ChatPane(ChatPaneNode::Composer(node)))
    }

    /// Constructs a [`DeskNode`] inside the Right Panel's Queue pane.
    #[must_use]
    pub const fn queue(node: QueuePaneNode) -> Self {
        Self::RightPanel(RightPanelNode::QueuePane(node))
    }

    /// Constructs a [`DeskNode`] inside the Right Panel's Files pane.
    #[must_use]
    pub const fn files(node: FilesPaneNode) -> Self {
        Self::RightPanel(RightPanelNode::FilesPane(node))
    }

    /// Constructs a [`DeskNode`] inside the Right Panel's Swarm pane.
    #[must_use]
    pub const fn swarm(node: SwarmPaneNode) -> Self {
        Self::RightPanel(RightPanelNode::SwarmPane(node))
    }

    /// Constructs a [`DeskNode`] inside the Center Stage's Swarm Topology Map.
    #[must_use]
    pub const fn swarm_stage(node: SwarmStageNode) -> Self {
        Self::SwarmStage(node)
    }

    /// Constructs a [`DeskNode`] inside the Right Panel's Export pane.
    #[must_use]
    pub const fn export(node: ExportPaneNode) -> Self {
        Self::RightPanel(RightPanelNode::ExportPane(node))
    }
}
