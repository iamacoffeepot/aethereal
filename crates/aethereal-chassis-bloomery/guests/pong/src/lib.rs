//! Hot-reloadable multi-screen Pong game guest for Bloomery studio workbench.
//!
//! Renders natively into whatever viewport `CorkBoard` assigns via `Area::inherit` (zero custom inset math), freezes
//! ticks and ignores keys when parked in the background, and advertises optional screen-jump actions to [`StageBus`].

#![forbid(unsafe_code)]
#![allow(clippy::suboptimal_flops, reason = "readable 2D arcade physics math")]

use aethereal_actor::{
    Anywhere, Beginning, Fault, Portability, Portable, TakeOverError, Tick, Turn, Upgrade, Upgrades, actor, path,
};
use aethereal_bloomery_stage::{StageAction, StageBus, StageControl, StageState, SubscribeStage};
use aethereal_data::{Bound, Plain};
use aethereal_render::pass::Interface;
use aethereal_render::text::{Align, Colour, Font};
use aethereal_ui::prelude::*;

#[cfg(aethereal_guest)]
aethereal_actor::guest!(Pong);

const COURT_WIDTH: f32 = 800.0;
const COURT_HEIGHT: f32 = 450.0;
const PADDLE_WIDTH: f32 = 14.0;
const PADDLE_HEIGHT: f32 = 84.0;
const PADDLE_MARGIN: f32 = 28.0;
const BALL_SIZE: f32 = 14.0;
const WIN_SCORE: u32 = 5;
const FIXED_STEP_SECONDS: f32 = 1.0 / 60.0;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.pong.screen_kind")]
pub enum PongScreen {
    #[default]
    Title,
    Playing,
    Paused,
    GameOver,
}

impl PongScreen {
    const fn id(self) -> &'static str {
        match self {
            Self::Title => "title",
            Self::Playing => "playing",
            Self::Paused => "paused",
            Self::GameOver => "game_over",
        }
    }

    fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "title" => Some(Self::Title),
            "playing" => Some(Self::Playing),
            "paused" => Some(Self::Paused),
            "game_over" | "game over" | "gameover" => Some(Self::GameOver),
            _ => None,
        }
    }
}

/// Interactive multi-screen Pong guest actor pinned on Bloomery `Board` layer.
#[derive(Bound, Portability)]
#[kind(name = "bloomery.pong")]
pub struct Pong {
    ui: Screen,
    screen: PongScreen,
    vs_ai: bool,
    left_y: f32,
    left_vy: f32,
    right_y: f32,
    right_vy: f32,
    ball_x: f32,
    ball_y: f32,
    ball_vx: f32,
    ball_vy: f32,
    left_score: u32,
    right_score: u32,
    rally: u32,
    stage_active: bool,
    stage_paused: bool,
    sim_tick: u64,
}

impl Pong {
    fn court_box(&self) -> (f32, f32, f32, f32) {
        let size = self.ui.logical_size();
        let avail_w = (size.x - 28.0).max(240.0);
        let avail_h = (size.y - 28.0).max(160.0);
        let scale = (avail_w / COURT_WIDTH).min(avail_h / COURT_HEIGHT).max(0.25);
        let w = (COURT_WIDTH * scale).floor();
        let h = (COURT_HEIGHT * scale).floor();
        let x = ((size.x - w) * 0.5).floor().max(0.0);
        let y = ((size.y - h) * 0.5).floor().max(0.0);
        (x, y, w, h)
    }

    fn court_style(&self) -> Style {
        let (x, y, w, h) = self.court_box();
        Style {
            margin: Edges {
                left: Length::Pixels(x),
                top: Length::Pixels(y),
                right: Length::Pixels(0.0),
                bottom: Length::Pixels(0.0),
            },
            width: Length::Pixels(w),
            height: Length::Pixels(h),
            background: rgb(15, 21, 35),
            border: Border { width: 2.0, colour: rgb(56, 74, 114) },
            radius: 12.0,
            ..Style::default()
        }
    }

    fn sprite_style(&self, vx: f32, vy: f32, vw: f32, vh: f32, colour: Colour, radius: f32) -> Style {
        let (cx, cy, cw, ch) = self.court_box();
        let sx = cw / COURT_WIDTH;
        let sy = ch / COURT_HEIGHT;
        Style {
            margin: Edges {
                left: Length::Pixels((cx + vx * sx).floor()),
                top: Length::Pixels((cy + vy * sy).floor()),
                right: Length::Pixels(0.0),
                bottom: Length::Pixels(0.0),
            },
            width: Length::Pixels((vw * sx).max(4.0)),
            height: Length::Pixels((vh * sy).max(4.0)),
            background: colour,
            radius,
            ..Style::default()
        }
    }

    fn net_style(&self) -> Style {
        self.sprite_style(COURT_WIDTH * 0.5 - 1.5, 16.0, 3.0, COURT_HEIGHT - 32.0, rgb(44, 58, 88), 2.0)
    }

    fn left_paddle_style(&self) -> Style {
        self.sprite_style(PADDLE_MARGIN, self.left_y, PADDLE_WIDTH, PADDLE_HEIGHT, rgb(86, 212, 245), 6.0)
    }

    fn right_paddle_style(&self) -> Style {
        let x = COURT_WIDTH - PADDLE_MARGIN - PADDLE_WIDTH;
        self.sprite_style(x, self.right_y, PADDLE_WIDTH, PADDLE_HEIGHT, rgb(245, 118, 126), 6.0)
    }

    fn ball_style(&self) -> Style {
        self.sprite_style(self.ball_x, self.ball_y, BALL_SIZE, BALL_SIZE, rgb(252, 244, 214), 7.0)
    }

    fn hud_style(&self) -> Style {
        let (cx, cy, cw, _) = self.court_box();
        let width = (cw * 0.46).clamp(210.0, 320.0);
        Style {
            margin: Edges {
                left: Length::Pixels((cx + (cw - width) * 0.5).floor()),
                top: Length::Pixels((cy + 14.0).floor()),
                right: Length::Pixels(0.0),
                bottom: Length::Pixels(0.0),
            },
            width: Length::Pixels(width),
            height: Length::Pixels(42.0),
            padding: Edges {
                left: Space::Pixels(16.0),
                right: Space::Pixels(16.0),
                top: Space::Pixels(6.0),
                bottom: Space::Pixels(6.0),
            },
            radius: 10.0,
            background: rgba(10, 14, 24, 224),
            border: Border { width: 1.0, colour: rgb(46, 62, 96) },
            justify_content: Distribute::SpaceBetween,
            align_items: Alignment::Center,
            ..Style::default()
        }
    }

    fn overlay_box_style(&self) -> Style {
        let (cx, cy, cw, ch) = self.court_box();
        Style {
            margin: Edges {
                left: Length::Pixels(cx),
                top: Length::Pixels(cy),
                right: Length::Pixels(0.0),
                bottom: Length::Pixels(0.0),
            },
            width: Length::Pixels(cw),
            height: Length::Pixels(ch),
            justify_content: Distribute::Center,
            align_items: Alignment::Center,
            ..Style::default()
        }
    }

    fn mode_label(&self) -> &'static str {
        if self.vs_ai {
            "Mode: 1P vs AI"
        } else {
            "Mode: 2P Local"
        }
    }

    fn winner_label(&self) -> &'static str {
        if self.left_score >= self.right_score {
            "Player 1 Wins!"
        } else if self.vs_ai {
            "AI Wins!"
        } else {
            "Player 2 Wins!"
        }
    }

    fn stage_state(&self) -> StageState {
        let current = self.screen.id();
        StageState {
            id: Str::from_static("pong"),
            title: Str::from_static("Pong"),
            summary: text!("{} - {} · Rally {}", self.left_score, self.right_score, self.rally),
            actions: vec![
                StageAction {
                    id: Str::from_static("title"),
                    label: Str::from_static("Title"),
                    active: current == "title",
                },
                StageAction {
                    id: Str::from_static("playing"),
                    label: Str::from_static("Playing"),
                    active: current == "playing",
                },
                StageAction {
                    id: Str::from_static("paused"),
                    label: Str::from_static("Paused"),
                    active: current == "paused",
                },
                StageAction {
                    id: Str::from_static("game_over"),
                    label: Str::from_static("Game Over"),
                    active: current == "game_over",
                },
            ],
            paused: self.stage_paused,
            active: self.stage_active,
            tick: self.sim_tick,
            is_blank: false,
        }
    }

    fn publish_state(&self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(path::<StageBus>(())).send(&self.stage_state())?;
        Ok(())
    }

    fn reset_ball(&mut self, serve_right: bool) {
        self.ball_x = (COURT_WIDTH - BALL_SIZE) * 0.5;
        self.ball_y = (COURT_HEIGHT - BALL_SIZE) * 0.5;
        self.ball_vx = if serve_right {
            310.0
        } else {
            -310.0
        };
        self.ball_vy = if self.sim_tick.is_multiple_of(2) {
            145.0
        } else {
            -145.0
        };
        self.rally = 0;
    }

    fn start_match(&mut self) {
        self.left_score = 0;
        self.right_score = 0;
        self.left_y = (COURT_HEIGHT - PADDLE_HEIGHT) * 0.5;
        self.right_y = (COURT_HEIGHT - PADDLE_HEIGHT) * 0.5;
        self.left_vy = 0.0;
        self.right_vy = 0.0;
        self.reset_ball(true);
        self.screen = PongScreen::Playing;
    }

    fn step_physics(&mut self, dt_seconds: f32) -> bool {
        if self.screen != PongScreen::Playing {
            return false;
        }
        self.sim_tick = self.sim_tick.saturating_add(1);

        self.left_y = (self.left_y + self.left_vy * dt_seconds).clamp(12.0, COURT_HEIGHT - PADDLE_HEIGHT - 12.0);
        self.left_vy *= 0.86;

        if self.vs_ai {
            let target = self.ball_y + BALL_SIZE * 0.5 - PADDLE_HEIGHT * 0.5;
            let diff = target - self.right_y;
            let speed = 265.0;
            self.right_y = (self.right_y + diff.clamp(-speed * dt_seconds, speed * dt_seconds))
                .clamp(12.0, COURT_HEIGHT - PADDLE_HEIGHT - 12.0);
        } else {
            self.right_y = (self.right_y + self.right_vy * dt_seconds).clamp(12.0, COURT_HEIGHT - PADDLE_HEIGHT - 12.0);
            self.right_vy *= 0.86;
        }

        self.ball_x += self.ball_vx * dt_seconds;
        self.ball_y += self.ball_vy * dt_seconds;

        if self.ball_y <= 8.0 {
            self.ball_y = 8.0;
            self.ball_vy = self.ball_vy.abs();
        } else if self.ball_y + BALL_SIZE >= COURT_HEIGHT - 8.0 {
            self.ball_y = COURT_HEIGHT - 8.0 - BALL_SIZE;
            self.ball_vy = -self.ball_vy.abs();
        }

        let left_front = PADDLE_MARGIN + PADDLE_WIDTH;
        if self.ball_vx < 0.0
            && self.ball_x <= left_front
            && self.ball_x + BALL_SIZE >= PADDLE_MARGIN
            && self.ball_y + BALL_SIZE >= self.left_y
            && self.ball_y <= self.left_y + PADDLE_HEIGHT
        {
            self.ball_x = left_front;
            let hit = ((self.ball_y + BALL_SIZE * 0.5) - (self.left_y + PADDLE_HEIGHT * 0.5)) / (PADDLE_HEIGHT * 0.5);
            let next_speed = (self.ball_vx.abs() * 1.06).min(640.0);
            self.ball_vx = next_speed;
            self.ball_vy = (hit * 340.0).clamp(-420.0, 420.0);
            self.rally = self.rally.saturating_add(1);
            return true;
        }

        let right_front = COURT_WIDTH - PADDLE_MARGIN - PADDLE_WIDTH;
        if self.ball_vx > 0.0
            && self.ball_x + BALL_SIZE >= right_front
            && self.ball_x <= COURT_WIDTH - PADDLE_MARGIN
            && self.ball_y + BALL_SIZE >= self.right_y
            && self.ball_y <= self.right_y + PADDLE_HEIGHT
        {
            self.ball_x = right_front - BALL_SIZE;
            let hit = ((self.ball_y + BALL_SIZE * 0.5) - (self.right_y + PADDLE_HEIGHT * 0.5)) / (PADDLE_HEIGHT * 0.5);
            let next_speed = (self.ball_vx.abs() * 1.06).min(640.0);
            self.ball_vx = -next_speed;
            self.ball_vy = (hit * 340.0).clamp(-420.0, 420.0);
            self.rally = self.rally.saturating_add(1);
            return true;
        }

        if self.ball_x + BALL_SIZE < 0.0 {
            self.right_score = self.right_score.saturating_add(1);
            if self.right_score >= WIN_SCORE {
                self.screen = PongScreen::GameOver;
            } else {
                self.reset_ball(false);
            }
            return true;
        }
        if self.ball_x > COURT_WIDTH {
            self.left_score = self.left_score.saturating_add(1);
            if self.left_score >= WIN_SCORE {
                self.screen = PongScreen::GameOver;
            } else {
                self.reset_ball(true);
            }
            return true;
        }

        false
    }
}

aethereal_ui::style! {
    pub root {
        width: Length::Share(1.0),
        height: Length::Share(1.0),
        background: rgb(9, 12, 20),
    }
    pub modal {
        width: Length::Pixels(312.0),
        padding: 22,
        gap: 11,
        radius: 14.0,
        background: rgb(22, 30, 48),
        border: Border { width: 1.5, colour: rgb(74, 102, 158) },
        align_items: Alignment::Center,
    }
    pub title_text { font: Font::Mono, font_size: 32, colour: "#f8fafc", text_align: Align::Centre }
    pub subtitle_text { font_size: 13, colour: "#94a3b8", text_align: Align::Centre }
    pub score_left { font: Font::Mono, font_size: 22, colour: "#56d4f5" }
    pub score_right { font: Font::Mono, font_size: 22, colour: "#f5767e" }
    pub rally_badge { font: Font::Mono, font_size: 12, colour: "#cbd5e1", text_align: Align::Centre }
    pub primary_btn {
        width: Length::Share(1.0),
        padding: 10,
        radius: 8.0,
        background: rgb(56, 189, 248),
        justify_content: Distribute::Center,
        align_items: Alignment::Center,
    }
    pub primary_btn_text { font: Font::Mono, font_size: 14, colour: "#0b1120", text_align: Align::Centre }
    pub secondary_btn {
        width: Length::Share(1.0),
        padding: 9,
        radius: 8.0,
        background: rgb(36, 48, 74),
        border: Border { width: 1.0, colour: rgb(72, 92, 134) },
        justify_content: Distribute::Center,
        align_items: Alignment::Center,
    }
    pub secondary_btn_text { font: Font::Mono, font_size: 13, colour: "#e2e8f0", text_align: Align::Centre }
}

fn court_style(pong: &Pong) -> Style {
    pong.court_style()
}

fn net_style(pong: &Pong) -> Style {
    pong.net_style()
}

fn left_paddle_style(pong: &Pong) -> Style {
    pong.left_paddle_style()
}

fn right_paddle_style(pong: &Pong) -> Style {
    pong.right_paddle_style()
}

fn ball_style(pong: &Pong) -> Style {
    pong.ball_style()
}

fn hud_style(pong: &Pong) -> Style {
    pong.hud_style()
}

fn overlay_box_style(pong: &Pong) -> Style {
    pong.overlay_box_style()
}

aethereal_ui::view! { Pong, ui,
    Stack { style: root,
        Column { style: court_style(self) }
        Column { style: net_style(self) }
        Column { style: left_paddle_style(self) }
        Column { style: right_paddle_style(self) }
        Column { style: ball_style(self) }
        Row { style: hud_style(self),
            Text { style: score_left, "{self.left_score}" }
            Text { style: rally_badge, "RALLY {self.rally}" }
            Text { style: score_right, "{self.right_score}" }
        }
        Column { show: self.screen == PongScreen::Title, style: overlay_box_style(self),
            Column { style: modal,
                Text { style: title_text, "PONG" }
                Text { style: subtitle_text, "W/S: Left · Up/Down: Right · Esc: Pause" }
                Button { style: primary_btn, click => self.on_play(),
                    Text { style: primary_btn_text, "Start Match (Space)" }
                }
                Button { style: secondary_btn, click => self.on_toggle_mode(),
                    Text { style: secondary_btn_text, "{self.mode_label()}" }
                }
            }
        }
        Column { show: self.screen == PongScreen::Paused, style: overlay_box_style(self),
            Column { style: modal,
                Text { style: title_text, "PAUSED" }
                Text { style: subtitle_text, "Score {self.left_score} - {self.right_score} · First to 5" }
                Button { style: primary_btn, click => self.on_resume(),
                    Text { style: primary_btn_text, "Resume (Esc)" }
                }
                Button { style: secondary_btn, click => self.on_play(),
                    Text { style: secondary_btn_text, "Restart Match" }
                }
                Button { style: secondary_btn, click => self.on_title(),
                    Text { style: secondary_btn_text, "Back to Title" }
                }
            }
        }
        Column { show: self.screen == PongScreen::GameOver, style: overlay_box_style(self),
            Column { style: modal,
                Text { style: title_text, "{self.winner_label()}" }
                Text { style: subtitle_text, "Final Score {self.left_score} - {self.right_score}" }
                Button { style: primary_btn, click => self.on_play(),
                    Text { style: primary_btn_text, "Play Again (Space)" }
                }
                Button { style: secondary_btn, click => self.on_title(),
                    Text { style: secondary_btn_text, "Back to Title" }
                }
            }
        }
    }
}

impl Controls for Pong {
    const HOTKEYS: &'static [&'static str] = &[
        KeyCode::KeyW.as_str(),
        KeyCode::KeyS.as_str(),
        KeyCode::ArrowUp.as_str(),
        KeyCode::ArrowDown.as_str(),
        KeyCode::Space.as_str(),
        KeyCode::Escape.as_str(),
    ];

    fn key(&mut self, turn: &mut Turn<'_, Self>, key: Key) -> Result<(), Fault> {
        if !self.stage_active || self.stage_paused {
            return Ok(());
        }
        match key.key_code() {
            Some(KeyCode::KeyW) => self.left_vy = -440.0,
            Some(KeyCode::KeyS) => self.left_vy = 440.0,
            Some(KeyCode::ArrowUp) if !self.vs_ai => self.right_vy = -440.0,
            Some(KeyCode::ArrowDown) if !self.vs_ai => self.right_vy = 440.0,
            Some(KeyCode::Space) if matches!(self.screen, PongScreen::Title | PongScreen::GameOver) => {
                self.start_match();
                self.publish_state(turn)?;
            }
            Some(KeyCode::Escape) => match self.screen {
                PongScreen::Playing => {
                    self.screen = PongScreen::Paused;
                    self.publish_state(turn)?;
                }
                PongScreen::Paused => {
                    self.screen = PongScreen::Playing;
                    self.publish_state(turn)?;
                }
                PongScreen::Title | PongScreen::GameOver => {}
            },
            _ => {}
        }
        Ok(())
    }

    fn resized(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.publish_state(turn)
    }
}

#[aethereal_ui::events]
impl Pong {
    fn on_play(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.start_match();
        self.publish_state(turn)
    }

    fn on_resume(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.screen = PongScreen::Playing;
        self.publish_state(turn)
    }

    fn on_title(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.screen = PongScreen::Title;
        self.publish_state(turn)
    }

    fn on_toggle_mode(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.vs_ai = !self.vs_ai;
        self.publish_state(turn)
    }
}

#[cfg(all(feature = "bundled", not(target_arch = "wasm32")))]
impl aethereal_ui::DefaultPin for Pong {
    const PIN: PinName = PinName::new("pong");
    const LAYER: aethereal_ui::PinLayer = aethereal_ui::PinLayer::Board;
    const WASM: &'static [u8] = include_bytes!(env!("AETHEREAL_BLOOMERY_PONG_WASM"));
}

#[actor(parent = Anywhere, key = u64, depends(StageBus), with(aethereal_ui::screen))]
impl Pong {
    fn begin(config: PinConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.subscribe::<Tick>();
        turn.to(path::<StageBus>(())).send(&SubscribeStage)?;
        let ui = Screen::begin(Target::of::<Interface>(config.frame), config.viewport, turn)?;
        let pong = Self {
            ui,
            screen: PongScreen::Title,
            vs_ai: true,
            left_y: (COURT_HEIGHT - PADDLE_HEIGHT) * 0.5,
            left_vy: 0.0,
            right_y: (COURT_HEIGHT - PADDLE_HEIGHT) * 0.5,
            right_vy: 0.0,
            ball_x: (COURT_WIDTH - BALL_SIZE) * 0.5,
            ball_y: (COURT_HEIGHT - BALL_SIZE) * 0.5,
            ball_vx: 310.0,
            ball_vy: 145.0,
            left_score: 0,
            right_score: 0,
            rally: 0,
            stage_active: true,
            stage_paused: false,
            sim_tick: 0,
        };
        turn.to(path::<StageBus>(())).send(&pong.stage_state())?;
        Ok(pong)
    }

    #[on]
    fn tick(&mut self, tick: Tick, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !self.stage_active || self.stage_paused || self.screen != PongScreen::Playing {
            return Ok(());
        }
        #[allow(clippy::cast_precision_loss)]
        let dt_seconds = ((tick.delta_nanos as f32) * 1e-9).clamp(0.0, 0.05);
        if self.step_physics(dt_seconds) || self.sim_tick.is_multiple_of(15) {
            self.publish_state(turn)?;
        }
        Ok(())
    }

    #[tell]
    fn stage_control(&mut self, control: StageControl, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match control {
            StageControl::SetActiveStage(target) => {
                let active = target.as_str() == "pong";
                if self.stage_active != active {
                    self.stage_active = active;
                    self.publish_state(turn)?;
                }
            }
            StageControl::SetPaused { stage, paused } if stage.as_str() == "pong" => {
                self.stage_paused = paused;
                self.publish_state(turn)?;
            }
            StageControl::StepFrames { stage, count } if stage.as_str() == "pong" => {
                if self.screen == PongScreen::Title {
                    self.start_match();
                }
                let steps = count.clamp(1, 300);
                for _ in 0..steps {
                    let _ = self.step_physics(FIXED_STEP_SECONDS);
                }
                self.publish_state(turn)?;
            }
            StageControl::TriggerAction { stage, action } if stage.as_str() == "pong" => {
                if let Some(target) = PongScreen::parse(action.as_str()) {
                    if matches!(target, PongScreen::Playing | PongScreen::Paused) && self.screen == PongScreen::Title {
                        self.left_score = 2;
                        self.right_score = 1;
                        self.rally = 4;
                        self.ball_x = COURT_WIDTH * 0.42;
                        self.ball_y = COURT_HEIGHT * 0.36;
                    } else if target == PongScreen::GameOver
                        && self.left_score < WIN_SCORE
                        && self.right_score < WIN_SCORE
                    {
                        self.left_score = WIN_SCORE;
                        self.right_score = 3;
                    }
                    self.screen = target;
                    self.publish_state(turn)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    #[tell]
    fn unpin(&mut self, _: Unpin, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.close();
        Ok(())
    }
}

impl Upgrades for Pong {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }

    fn take_over(old: Portable<Self>) -> Result<Self, TakeOverError> {
        Ok(Self {
            ui: old.form.ui?.ok_or_else(|| TakeOverError::missing("ui"))?,
            screen: old.form.screen.ok().flatten().unwrap_or_default(),
            vs_ai: old.form.vs_ai.ok().flatten().unwrap_or(true),
            left_y: old.form.left_y.ok().flatten().unwrap_or((COURT_HEIGHT - PADDLE_HEIGHT) * 0.5),
            left_vy: old.form.left_vy.ok().flatten().unwrap_or(0.0),
            right_y: old.form.right_y.ok().flatten().unwrap_or((COURT_HEIGHT - PADDLE_HEIGHT) * 0.5),
            right_vy: old.form.right_vy.ok().flatten().unwrap_or(0.0),
            ball_x: old.form.ball_x.ok().flatten().unwrap_or((COURT_WIDTH - BALL_SIZE) * 0.5),
            ball_y: old.form.ball_y.ok().flatten().unwrap_or((COURT_HEIGHT - BALL_SIZE) * 0.5),
            ball_vx: old.form.ball_vx.ok().flatten().unwrap_or(310.0),
            ball_vy: old.form.ball_vy.ok().flatten().unwrap_or(145.0),
            left_score: old.form.left_score.ok().flatten().unwrap_or(0),
            right_score: old.form.right_score.ok().flatten().unwrap_or(0),
            rally: old.form.rally.ok().flatten().unwrap_or(0),
            stage_active: old.form.stage_active.ok().flatten().unwrap_or(true),
            stage_paused: old.form.stage_paused.ok().flatten().unwrap_or(false),
            sim_tick: old.form.sim_tick.ok().flatten().unwrap_or(0),
        })
    }
}
