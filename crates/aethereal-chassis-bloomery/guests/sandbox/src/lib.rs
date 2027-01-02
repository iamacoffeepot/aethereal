//! Non-FSM interactive physics particle sandbox stage for Bloomery.
//!
//! Demonstrates that Bloomery stages do not require a finite state machine: Sandbox has no Title/Paused/Game Over
//! screens and instead advertises domain-specific actions (`Burst +12`, `Gravity`, `Reset`) while rendering cleanly
//! into whatever viewport `Screens` assigns via `Area::inherit`.

#![forbid(unsafe_code)]
#![allow(clippy::suboptimal_flops, reason = "readable 2D physics math")]

use aethereal_actor::{Anywhere, Beginning, Fault, Portability, Tick, Turn, Upgrades, actor};
use aethereal_bloomery_stage::{StageAction, StagePlayback, stage};
use aethereal_data::{Bound, Plain};
use aethereal_render::pass::Interface;
use aethereal_render::text::Font;
use aethereal_ui::prelude::*;
use core::f32::consts::TAU;

const MAX_PARTICLES: usize = 64;
const GRAVITY_ACCEL: f32 = 420.0;
const FIXED_STEP_SECONDS: f32 = 1.0 / 60.0;

#[derive(Debug, Clone, Plain)]
#[kind(name = "bloomery.sandbox.orb")]
struct Orb {
    id: u64,
    x: f32,
    y: f32,
    vx: f32,
    vy: f32,
    radius: f32,
    palette: u8,
}

#[derive(Debug, Clone)]
struct OrbView {
    id: u64,
    x: f32,
    y: f32,
    radius: f32,
    palette: u8,
}

/// Interactive non-FSM particle arena actor pinned on Bloomery `Board` layer.
#[derive(Bound, Portability, Upgrades)]
#[kind(name = "bloomery.sandbox")]
pub struct Sandbox {
    #[upgrade(required)]
    ui: Screen,
    orbs: Vec<Orb>,
    #[upgrade(default = 1)]
    next_id: u64,
    #[upgrade(default = 0x51a7_9f3c_d21b_04e9)]
    rng_state: u64,
    #[upgrade(default = true)]
    gravity_enabled: bool,
    stage_active: bool,
    stage_paused: bool,
    sim_tick: u64,
}

impl Sandbox {
    fn next_rand(&mut self) -> f32 {
        self.rng_state = self.rng_state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        let bits = (self.rng_state >> 40) as u32;
        #[allow(clippy::cast_precision_loss)]
        {
            (bits as f32) / 16_777_216.0
        }
    }

    fn spawn_burst(&mut self, count: usize) {
        let size = self.ui.logical_size();
        let w = size.x.max(320.0);
        let h = size.y.max(240.0);
        let cx = w * (0.28 + self.next_rand() * 0.44);
        let cy = h * (0.25 + self.next_rand() * 0.35);
        for _ in 0..count {
            if self.orbs.len() >= MAX_PARTICLES {
                self.orbs.remove(0);
            }
            let angle = self.next_rand() * TAU;
            let speed = 90.0 + self.next_rand() * 240.0;
            let radius = 8.0 + self.next_rand() * 11.0;
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let palette = ((self.next_rand() * 5.0) as u8) % 5;
            let id = self.next_id;
            self.next_id += 1;
            self.orbs.push(Orb {
                id,
                x: cx,
                y: cy,
                vx: angle.cos() * speed,
                vy: angle.sin() * speed - 60.0,
                radius,
                palette,
            });
        }
    }

    fn reset_arena(&mut self) {
        self.orbs.clear();
        self.spawn_burst(18);
    }

    fn step_physics(&mut self, dt_seconds: f32) {
        self.sim_tick = self.sim_tick.saturating_add(1);
        let size = self.ui.logical_size();
        let min_x = 16.0;
        let min_y = 64.0;
        let max_x = (size.x - 16.0).max(min_x + 120.0);
        let max_y = (size.y - 16.0).max(min_y + 120.0);

        for orb in &mut self.orbs {
            if self.gravity_enabled {
                orb.vy += GRAVITY_ACCEL * dt_seconds;
            }
            orb.x += orb.vx * dt_seconds;
            orb.y += orb.vy * dt_seconds;

            if orb.x - orb.radius < min_x {
                orb.x = min_x + orb.radius;
                orb.vx = orb.vx.abs() * 0.92;
            } else if orb.x + orb.radius > max_x {
                orb.x = max_x - orb.radius;
                orb.vx = -orb.vx.abs() * 0.92;
            }

            if orb.y - orb.radius < min_y {
                orb.y = min_y + orb.radius;
                orb.vy = orb.vy.abs() * 0.92;
            } else if orb.y + orb.radius > max_y {
                orb.y = max_y - orb.radius;
                orb.vy = -orb.vy.abs() * 0.88;
                if !self.gravity_enabled || orb.vy.abs() < 35.0 {
                    orb.vx *= 0.99;
                }
            }
        }
    }

    fn orb_views(&self) -> Vec<OrbView> {
        self.orbs
            .iter()
            .map(|orb| OrbView { id: orb.id, x: orb.x, y: orb.y, radius: orb.radius, palette: orb.palette })
            .collect()
    }

    fn gravity_label(&self) -> &'static str {
        if self.gravity_enabled {
            "Gravity: ON"
        } else {
            "Gravity: 0G"
        }
    }

    fn arena_style(&self) -> Style {
        let size = self.ui.logical_size();
        Style {
            margin: Edges {
                left: Length::Pixels(12.0),
                top: Length::Pixels(58.0),
                right: Length::Pixels(0.0),
                bottom: Length::Pixels(0.0),
            },
            width: Length::Pixels((size.x - 24.0).max(160.0)),
            height: Length::Pixels((size.y - 70.0).max(120.0)),
            radius: 12.0,
            background: rgb(14, 19, 31),
            border: Border { width: 1.5, colour: rgb(42, 58, 88) },
            ..Style::default()
        }
    }

    fn top_hud_style(&self) -> Style {
        let size = self.ui.logical_size();
        Style {
            margin: Edges {
                left: Length::Pixels(12.0),
                top: Length::Pixels(12.0),
                right: Length::Pixels(0.0),
                bottom: Length::Pixels(0.0),
            },
            width: Length::Pixels((size.x - 24.0).max(160.0)),
            height: Length::Pixels(36.0),
            padding: Edges {
                left: Space::Pixels(12.0),
                right: Space::Pixels(12.0),
                top: Space::Pixels(0.0),
                bottom: Space::Pixels(0.0),
            },
            gap: Gap { rows: Space::Pixels(12.0), columns: Space::Pixels(12.0) },
            radius: 9.0,
            background: rgba(16, 22, 36, 226),
            border: Border { width: 1.0, colour: rgb(44, 60, 92) },
            justify_content: Distribute::SpaceBetween,
            align_items: Alignment::Center,
            ..Style::default()
        }
    }

    /// Whether the orbs move by themselves: shown, and not held by the studio's playback.
    const fn is_running(&self) -> bool {
        self.stage_active && !self.stage_paused
    }

    /// Ticks while it runs, and not otherwise: each `Tick` it handles has its whole view built again.
    fn follow_ticks(&self, turn: &mut Turn<'_, Self>) {
        if self.is_running() {
            turn.subscribe::<Tick>();
        } else {
            turn.unsubscribe::<Tick>();
        }
    }

    /// Publishes what the stage shows of itself, as whatever changes it does last, and ticks as it now needs.
    fn publish_state(&self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.follow_ticks(turn);

        stage::publish(self, turn)
    }
}

aethereal_ui::style! {
    pub root {
        width: Length::Share(1.0),
        height: Length::Share(1.0),
        background: rgb(11, 15, 24),
    }
    pub orbs_layer {
        width: Length::Share(1.0),
        height: Length::Share(1.0),
    }
    pub hud_title { font: Font::Mono, font_size: 13, colour: "#f1f5f9" }
    pub hud_meta { font: Font::Mono, font_size: 11, colour: "#94a3b8" }
    pub hud_btn {
        padding: Edges {
            left: Space::Pixels(10.0),
            right: Space::Pixels(10.0),
            top: Space::Pixels(4.0),
            bottom: Space::Pixels(4.0),
        },
        radius: 6.0,
        background: rgb(32, 46, 74),
        border: Border { width: 1.0, colour: rgb(68, 96, 146) },
    }
    pub hud_btn_text { font: Font::Mono, font_size: 11, colour: "#e2e8f0" }
}

fn arena_style(sandbox: &Sandbox) -> Style {
    sandbox.arena_style()
}

fn top_hud_style(sandbox: &Sandbox) -> Style {
    sandbox.top_hud_style()
}

fn orb_style(orb: &OrbView) -> Style {
    let colour = match orb.palette {
        0 => rgb(86, 212, 245),
        1 => rgb(244, 114, 182),
        2 => rgb(250, 204, 21),
        3 => rgb(74, 222, 128),
        _ => rgb(167, 139, 250),
    };
    let d = orb.radius * 2.0;
    Style {
        margin: Edges {
            left: Length::Pixels((orb.x - orb.radius).max(0.0).floor()),
            top: Length::Pixels((orb.y - orb.radius).max(0.0).floor()),
            right: Length::Pixels(0.0),
            bottom: Length::Pixels(0.0),
        },
        width: Length::Pixels(d),
        height: Length::Pixels(d),
        radius: orb.radius,
        background: colour,
        border: Border { width: 1.5, colour: rgba(255, 255, 255, 110) },
        ..Style::default()
    }
}

aethereal_ui::view! { Sandbox, ui,
    Stack { style: root,
        Column { style: arena_style(self) }
        Stack { style: orbs_layer, items: self.orb_views() as orb key orb.id,
            Column { style: orb_style(&orb) }
        }
        Row { style: top_hud_style(self),
            Text { style: hud_title, "PARTICLE SANDBOX" }
            Text { style: hud_meta, "Space: Burst · G: Gravity · R: Reset · {self.orbs.len()} orbs" }
            Button { style: hud_btn, click => self.on_burst(),
                Text { style: hud_btn_text, "+ Burst" }
            }
        }
    }
}

impl Controls for Sandbox {
    const HOTKEYS: &'static [&'static str] = &[KeyCode::Space.as_str(), KeyCode::KeyG.as_str(), KeyCode::KeyR.as_str()];

    fn key(&mut self, turn: &mut Turn<'_, Self>, key: Key) -> Result<(), Fault> {
        if !self.stage_active || self.stage_paused {
            return Ok(());
        }
        match key.key_code() {
            Some(KeyCode::Space) => {
                self.spawn_burst(12);
                self.publish_state(turn)?;
            }
            Some(KeyCode::KeyG) => {
                self.gravity_enabled = !self.gravity_enabled;
                self.publish_state(turn)?;
            }
            Some(KeyCode::KeyR) => {
                self.reset_arena();
                self.publish_state(turn)?;
            }
            _ => {}
        }
        Ok(())
    }

    fn resized(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.publish_state(turn)
    }
}

#[aethereal_ui::events]
impl Sandbox {
    fn on_burst(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.spawn_burst(12);
        self.publish_state(turn)
    }
}

#[cfg(all(feature = "bundled", not(target_arch = "wasm32")))]
impl aethereal_ui::DefaultPin for Sandbox {
    const PIN: PinName = PinName::new("sandbox");
    const LAYER: aethereal_ui::PinLayer = aethereal_ui::PinLayer::Board;
    const WASM: &'static [u8] = include_bytes!(env!("AETHEREAL_BLOOMERY_SANDBOX_WASM"));
}

#[stage(label = "Particle Sandbox")]
#[actor(parent = Anywhere, key = u64, with(aethereal_ui::screen))]
impl Sandbox {
    fn begin(config: PinConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let ui = Screen::begin(Target::of::<Interface>(config.frame), config.viewport, turn)?;
        let mut sandbox = Self {
            ui,
            orbs: Vec::new(),
            next_id: 1,
            rng_state: 0x51a7_9f3c_d21b_04e9,
            gravity_enabled: true,
            stage_active: false,
            stage_paused: false,
            sim_tick: 0,
        };
        sandbox.spawn_burst(20);
        stage::begin(&sandbox, turn)?;
        Ok(sandbox)
    }

    #[on]
    fn on_tick(&mut self, tick: Tick, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !self.is_running() {
            turn.unsubscribe::<Tick>();
            return Ok(());
        }
        #[allow(clippy::cast_precision_loss)]
        let dt_seconds = ((tick.delta_nanos as f32) * 1e-9).clamp(0.0, 0.05);
        self.step_physics(dt_seconds);
        if self.sim_tick.is_multiple_of(15) {
            self.publish_state(turn)?;
        }
        Ok(())
    }

    #[stage]
    fn summary(&self) -> Str {
        text!(
            "{} orbs · {}",
            self.orbs.len(),
            if self.gravity_enabled {
                "Gravity ON"
            } else {
                "Zero-G"
            }
        )
    }

    #[stage]
    fn actions(&self) -> Vec<StageAction> {
        vec![
            StageAction { id: Str::from_static("burst"), label: Str::from_static("Burst +12"), active: false },
            StageAction {
                id: Str::from_static("gravity"),
                label: Str::from_static(self.gravity_label()),
                active: self.gravity_enabled,
            },
            StageAction { id: Str::from_static("reset"), label: Str::from_static("Reset"), active: false },
        ]
    }

    #[stage]
    fn paused(&self) -> bool {
        self.stage_paused
    }

    #[stage]
    fn active(&self) -> bool {
        self.stage_active
    }

    #[stage]
    fn tick(&self) -> u64 {
        self.sim_tick
    }

    #[stage]
    fn on_viewer_active(&mut self, active: bool, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.stage_active = active;
        self.follow_ticks(turn);

        Ok(())
    }

    #[tell]
    fn on_playback(&mut self, playback: StagePlayback, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match playback {
            StagePlayback::SetPaused(paused) => {
                self.stage_paused = paused;
            }
            StagePlayback::StepFrames(frames) => {
                let steps = frames.clamp(1, 300);
                for _ in 0..steps {
                    self.step_physics(FIXED_STEP_SECONDS);
                }
            }
        }
        self.publish_state(turn)
    }

    #[stage]
    fn on_action(&mut self, action: &str, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match action {
            "burst" => self.spawn_burst(12),
            "gravity" => self.gravity_enabled = !self.gravity_enabled,
            "reset" => self.reset_arena(),
            _ => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::Sandbox;
    use aethereal_actor::{Conforms, Declared, Listed};
    use aethereal_bloomery_stage::{PlaybackStage, StageActor, StageBus, StageGuest};
    use aethereal_data::Kind;
    use aethereal_ui::Pinned;

    #[test]
    fn sandbox_conforms_to_stage_actor_and_freezes_strictly_stage_guest() {
        // Catches Sandbox dropping StageActor/PlaybackStage/Pinned conformance or drifting to a concrete
        // `depends(StageBus)`.
        fn assert_stage_actor<T: Conforms<StageActor> + Conforms<PlaybackStage> + Conforms<Pinned>>() {}
        assert_stage_actor::<Sandbox>();

        let declared = Declared::of::<Sandbox>();
        let stage_dep = declared
            .depends()
            .find(|segment| segment.name == StageBus::NAME)
            .expect("Sandbox declares a dependency on StageBus");
        assert_eq!(stage_dep.relying.as_slice(), StageGuest::RELYING);
    }
}
