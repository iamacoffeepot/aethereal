//! Declarative view markup for the Studio v5 [`Desk`](super::Desk) workspace, split into focused [`aethereal_ui::subview!`] modules.

pub mod lens_strip;
pub mod projects_sidebar;
pub mod right_panel;
mod settings_audio;
mod settings_daemons;
pub mod settings_modal;
mod settings_storage;
mod settings_viewers;
pub mod stage;
pub mod titlebar;

pub use lens_strip::LensStripNode;
pub use projects_sidebar::ProjectsSidebarNode;
pub use right_panel::RightPanelNode;
pub use right_panel::chat::{ChatPaneNode, ChatThreadNode};
pub use right_panel::composer::ComposerNode;
pub use right_panel::files::FilesPaneNode;
pub use right_panel::inbox::InboxPaneNode;
pub use settings_audio::SettingsAudioPaneNode;
pub use settings_daemons::SettingsDaemonsPaneNode;
pub use settings_modal::SettingsModalNode;
pub use settings_storage::SettingsStoragePaneNode;
pub use settings_viewers::SettingsViewersPaneNode;
pub use stage::{AppStageNode, FileStageNode, InboxStageNode};
pub use titlebar::TitlebarNode;

use crate::Desk;
use crate::Visibility;
use crate::canvas::{InspectOverlay, MarkupCanvas, WindowResizeEdge};
use crate::pins::TargetHighlight;
use crate::styles::{WorkbenchTheme, chrome};
use crate::styles::{
    agent_stage_shell, compact_glyph_slot, delete_project_action_btn, delete_project_action_text,
    delete_project_actions, delete_project_body, delete_project_danger_btn, delete_project_danger_text,
    delete_project_modal_card, delete_project_title, edge_handle_btn, edge_handle_content, edge_handle_dock,
    play_mode_exit_btn, play_mode_exit_text, spacer, tip_box, tip_text, whole, win_corner_cap, win_edge_horiz,
    win_edge_vert, win_perimeter_cap_row, win_perimeter_mid_row, workspace_body, workspace_frame,
};
use aethereal_bloomery_desk_ui::canvas::INKS;
use aethereal_lattice::controls::Modal;
use aethereal_render::text::Font;
use aethereal_ui::prelude::*;
use aethereal_window::ResizeDirection;

aethereal_ui::style! {
    /// Left-edge reopen pull-tab dock, shifted up when the collapsed Left-docked Right Panel also sits on the left.
    projects_edge_dock(stacked: bool): edge_handle_dock(true) {
        padding: Edges {
            left: Space::Pixels(6.0),
            right: Space::Pixels(6.0),
            top: Space::Pixels(0.0),
            bottom: Space::Pixels(if stacked { 136.0 } else { 0.0 }),
        },
    }
    /// Floating clickable `Exit X-Ray (Esc)` pill anchored above `InspectOverlay`.
    xray_cancel_btn(theme: WorkbenchTheme, top_pixels: f32, right_pixels: f32) {
        height: Length::Pixels(24.0),
        padding: Edges {
            left: Space::Pixels(10.0),
            right: Space::Pixels(10.0),
            top: Space::Pixels(0.0),
            bottom: Space::Pixels(0.0),
        },
        margin: Edges {
            left: Length::Pixels(0.0),
            right: Length::Pixels(right_pixels),
            top: Length::Pixels(top_pixels),
            bottom: Length::Pixels(0.0),
        },
        radius: 5.0,
        align_self: SelfAlign::Own(Alignment::Start),
        justify_self: SelfAlign::Own(Alignment::End),
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        background: chrome(theme).header_bg,
        hover_background: chrome(theme).btn_bg,
        press_background: chrome(theme).card_bg,
        border: Border { width: 1.0, colour: INKS[2] },
        shrink: 0.0,
    }
    /// Monospace label inside `xray_cancel_btn`.
    xray_cancel_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.0,
        colour: chrome(theme).ink_primary,
        text_flow: Flow::Unbroken,
    }
}

aethereal_ui::view! { Desk, ui,
    Stack { style: whole,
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
            subview stage::AppStage { show: self.show_app_stage_header() }
            subview stage::FileStage { show: self.show_file_stage_surface() }
            child {
                show: self.history_panel_slot_called() as panel,
                actor: panel,
                area: CallArea::Inherit,
                style: agent_stage_shell(
                    self.theme,
                    self.stage_well_left_pixels(),
                    self.stage_well_width_pixels(),
                    self.stage_well_overlay_height_pixels(),
                ),
            }
            subview stage::InboxStage { show: self.show_inbox_stage_surface() }
            child {
                show: self.colony_panel_slot_called() as panel,
                actor: panel,
                area: CallArea::Inherit,
                style: agent_stage_shell(
                    self.theme,
                    self.stage_well_left_pixels(),
                    self.stage_well_width_pixels(),
                    self.stage_well_overlay_height_pixels(),
                ),
            }
            subview right_panel::RightPanel { show: self.right_panel_visible() }
            subview projects_sidebar::ProjectsSidebar { show: self.projects_sidebar_visible() }
                }
                Column {
            show: self.show_projects_edge_handle(),
            style: projects_edge_dock(self.projects_edge_handle_stacked()),
            Tooltip { side: Side::Above, delay: self.tip_delay(),
                Button {
                    name: projects_edge_btn,
                    style: edge_handle_btn(self.theme),
                    click => self.toggle_projects_sidebar(),
                    Column { style: edge_handle_content,
                        Svg { ..,
                            style: compact_glyph_slot(self.chevron_colour()),
                            source: self.projects_edge_handle_chevron(),
                            fit: PictureFit::Contain,
                        }
                    }
                }
                Column { style: tip_box(self.theme),
                    Text { style: tip_text(self.theme), "Show Projects sidebar" }
                }
            }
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
                    Text { style: tip_text(self.theme), "Show Right panel (F1 restores all)" }
                }
            }
        }
            }
        }
        Modal {
            name: settings_modal_layer,
            palette: self.lattice_palette(),
            open: self.settings_modal_open(),
            dismiss => self.close_settings_modal(),
            subview settings_modal::SettingsModal { show: self.settings_modal_open() }
        }
        Modal {
            name: delete_project_modal_layer,
            palette: self.lattice_palette(),
            open: self.delete_project_modal_open(),
            dismiss => self.close_delete_project_modal(),
            Column {
                name: delete_project_modal,
                show: self.delete_project_modal_open(),
                style: delete_project_modal_card(self.theme),
                Text { style: delete_project_title(self.theme), "{self.delete_project_modal_title()}" }
                Text {
                    style: delete_project_body(self.theme),
                    "Keep stages and agents by moving them into General, or delete everything inside this project."
                }
                Row { style: delete_project_actions,
                    Button {
                        name: delete_project_cancel_btn,
                        style: delete_project_action_btn(self.theme, false),
                        click => self.close_delete_project_modal(),
                        Text { style: delete_project_action_text(self.theme, false), "Cancel" }
                    }
                    Button {
                        name: delete_project_with_contents_btn,
                        style: delete_project_danger_btn(self.theme),
                        click => self.confirm_delete_project_with_contents(),
                        Text { style: delete_project_danger_text(self.theme), "Delete with contents" }
                    }
                    Button {
                        name: delete_project_folder_only_btn,
                        style: delete_project_action_btn(self.theme, true),
                        click => self.confirm_delete_project_folder_only(),
                        Text { style: delete_project_action_text(self.theme, true), "Delete folder only" }
                    }
                }
            }
        }
        TargetHighlight { name: target_highlight, style: whole, targets: self.pin_highlights() }
        InspectOverlay {
            name: inspect_overlay,
            style: whole,
            active: self.is_inspect(),
            stage_id: self.inspect_stage_id(),
            left_inset: self.projects_sidebar_width_pixels(),
            top_inset: self.xray_stage_top_pixels(),
            hovered: self.hovered_inspect(),
            drag_pos: self.dock_drag_pos(),
            drag_target: self.dock_drag_target(),
            action => self.on_inspect(),
        }
        Button {
            name: xray_cancel_btn,
            show: self.is_inspect(),
            style: xray_cancel_btn(self.theme, self.xray_cancel_top_pixels(), self.xray_cancel_right_pixels()),
            click => self.cancel_xray(),
            Text { style: xray_cancel_text(self.theme), "Exit X-Ray (Esc)" }
        }
        Button {
            name: play_mode_exit_btn,
            show: self.is_play_mode_active(),
            style: play_mode_exit_btn(self.theme, self.play_mode_exit_top_pixels()),
            click => self.toggle_app_play_mode(),
            Text { style: play_mode_exit_text(self.theme), "Exit Play · Esc / F1" }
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

    /// Constructs a [`DeskNode`] inside the contextual 42px runnable `AppStage` header bar.
    #[must_use]
    pub const fn app_stage(node: AppStageNode) -> Self {
        Self::AppStage(node)
    }

    /// Constructs a [`DeskNode`] inside the Right Panel's Inbox pane.
    #[must_use]
    pub const fn inbox(node: InboxPaneNode) -> Self {
        Self::RightPanel(RightPanelNode::InboxPane(node))
    }

    /// Constructs a [`DeskNode`] inside the Right Panel's Files pane.
    #[must_use]
    pub const fn files(node: FilesPaneNode) -> Self {
        Self::RightPanel(RightPanelNode::FilesPane(node))
    }

    /// Constructs a [`DeskNode`] inside the centered Settings modal.
    #[must_use]
    pub const fn settings(node: SettingsModalNode) -> Self {
        Self::SettingsModal(node)
    }

    #[must_use]
    pub const fn settings_storage(node: SettingsStoragePaneNode) -> Self {
        Self::SettingsModal(SettingsModalNode::SettingsStoragePane(node))
    }

    #[must_use]
    pub const fn settings_viewers(node: SettingsViewersPaneNode) -> Self {
        Self::SettingsModal(SettingsModalNode::SettingsViewersPane(node))
    }

    #[must_use]
    pub const fn settings_daemons(node: SettingsDaemonsPaneNode) -> Self {
        Self::SettingsModal(SettingsModalNode::SettingsDaemonsPane(node))
    }

    #[must_use]
    pub const fn settings_audio(node: SettingsAudioPaneNode) -> Self {
        Self::SettingsModal(SettingsModalNode::SettingsAudioPane(node))
    }
}
