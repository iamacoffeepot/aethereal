//! What a frame is lit and seen by, and the bytes the shaders read it as.

use super::Block;
use crate::light::{MOST_LIGHTS, MOST_SOLES};
use crate::mood::Palette;
use crate::performer::{Footprint, Vantage};
use crate::stage::state::{Scene, Trail, Turning};
use crate::{EntityId, EntityLights, LocalLight, Look, Mount, SetMood, StorybookMood};
use aethereal_ichor_rig::{Air, Contact, GUST_WAVES, MOST_WAKES, WAKE_REACH_METERS, Wake, Wind};
use aethereal_math::{Aabb, Mat4, Quat, Vec3};

/// How many bytes `Scene` takes in the shader.
pub const SCENE_BYTES: usize = 544;

/// How many bytes `Lights` takes in the shader: its counts, its glows, and its soles, 32 each.
pub const LIGHTS_BYTES: usize = 16 + 32 * (MOST_LIGHTS + MOST_SOLES);

/// How many bytes `Air` takes in the shader: its wind, its waves, how many wakes there are, and those, 48 each.
pub const AIR_BYTES: usize = 16 + 16 * GUST_WAVES + 16 + 48 * MOST_WAKES;

/// The pixels along each side of the key light's shadow.
pub const CASTS_SIDE: u16 = 2048;

/// The least and the most of the world the shadow covers, from its middle, in metres: a bust sharply, and no more
/// than leaves a texel under 15 millimetres.
const LEAST_REACH_METERS: f32 = 0.5;
const MOST_REACH_METERS: f32 = 15.0;

/// What the shadow covers of a portrait, in her canvas's metres: how far below the middle of her head its own middle is,
/// and how far it reaches from there. All beyond is paper.
const BUST_BELOW_HEAD: f32 = -0.34;
const BUST_REACH: f32 = 1.15;

/// How far beyond what is covered a thing may stand and still cast into it, and how far beyond
/// it a shadow still falls on what is behind.
const CASTER_METERS: f32 = 40.0;

/// How much a box of a pose is grown by: joins that nest reach a little past it (ICDR-0001).
const BOUNDS_MARGIN_METERS: f32 = 0.05;

impl Turning {
    /// Whether the mood is still turning toward `to`.
    pub const fn is_turning(&self) -> bool {
        self.since_nanos < self.over_nanos
    }

    #[expect(clippy::cast_precision_loss, reason = "a part of a time, which is drawn and not summed")]
    fn palette(&self) -> Palette {
        if self.since_nanos >= self.over_nanos {
            return self.to.palette();
        }
        let part = self.since_nanos as f32 / self.over_nanos as f32;
        self.from.toward(self.to.palette(), part * part * 2.0_f32.mul_add(-part, 3.0))
    }
}

impl Scene {
    pub fn new(mood: StorybookMood, look: Look) -> Self {
        let mood = Turning { from: mood.palette(), to: mood, since_nanos: 0, over_nanos: 0 };
        Self {
            mood,
            mount: Mount::Open,
            look,
            width: 1,
            height: 1,
            lights: Vec::new(),
            footprints: Vec::new(),
            air: Air::STILL,
            wind: Wind::STILL,
            wakes: Vec::new(),
        }
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        self.width = width.max(1);
        self.height = height.max(1);
    }

    /// Turns the mood on by `nanos` of the engine's time, whatever the stage's own does.
    pub const fn dim(&mut self, nanos: u64) {
        self.mood.since_nanos = self.mood.since_nanos.saturating_add(nanos);
    }

    /// Moves the air on by `nanos` of the stage's time.
    pub fn pass(&mut self, nanos: u64) {
        // Easing over no time still rounds, and a paused stage would do it at every frame.
        if nanos == 0 {
            return;
        }

        self.air.pass(nanos, self.wind);
        // Where each went is what it told as the last frame was made ready: a wake is a frame late, and trails by far
        // more.
        for Trail { entity, wake } in &mut self.wakes {
            if let Some(told) = self.footprints.iter().find(|told| told.entity == *entity) {
                wake.follow(nanos, told.bounds.center());
            }
        }
    }

    pub fn turn_to(&mut self, set: SetMood) {
        self.mood = Turning { from: self.mood.palette(), to: set.mood, since_nanos: 0, over_nanos: set.over_nanos };
    }

    pub fn see(&mut self, look: Look) {
        self.look = look;
    }

    /// Takes all the lights an entity carries, in place of those it told before.
    pub fn light(&mut self, lights: EntityLights) {
        self.lights.retain(|told| told.entity != lights.entity);
        if !lights.lights.is_empty() {
            self.lights.push(lights);
        }
    }

    pub fn stand(&mut self, footprint: Footprint) {
        if !self.wakes.iter().any(|trail| trail.entity == footprint.entity) {
            let wake = Wake::new(footprint.bounds.center());
            self.wakes.push(Trail { entity: footprint.entity, wake });
        }
        self.footprints.retain(|told| told.entity != footprint.entity);
        self.footprints.push(footprint);
    }

    pub fn forget(&mut self, entity: EntityId) {
        self.lights.retain(|told| told.entity != entity);
        self.footprints.retain(|told| told.entity != entity);
        self.wakes.retain(|trail| trail.entity != entity);
    }

    /// Where it is seen from, and how fine that is.
    pub fn vantage(&self) -> Vantage {
        let (_, height) = self.sides();
        let pixel_ratio = 2.0 * (self.look.vertical_radians * 0.5).tan() / height;
        Vantage { eye: self.look.eye.translation, pixel_ratio }
    }

    /// The glows the frame is lit by: those of the most reach for how far they are from the eye.
    fn nearest_lights(&self) -> Vec<LocalLight> {
        let eye = self.look.eye.translation;
        let pull = |light: &LocalLight| light.reach_meters / (light.at - eye).length().max(0.01);
        let mut lights: Vec<_> = self.lights.iter().flat_map(|told| &told.lights).copied().collect();
        lights.sort_by(|a, b| pull(b).total_cmp(&pull(a)));
        lights.truncate(MOST_LIGHTS);
        lights
    }

    fn nearest_soles(&self) -> Vec<Contact> {
        let eye = self.look.eye.translation;
        let mut soles: Vec<_> = self.footprints.iter().flat_map(|told| &told.soles).copied().collect();
        soles.sort_by(|a, b| (a.toe - eye).length_squared().total_cmp(&(b.toe - eye).length_squared()));
        soles.truncate(MOST_SOLES);
        soles
    }

    /// The ball the key light's shadow covers: what stands nearest the eye, as much of it as fits.
    fn covered(&self) -> (Vec3, f32) {
        let eye = self.look.eye.translation;
        let mut boxes: Vec<_> = self.footprints.iter().map(|told| told.bounds).collect();
        boxes.sort_by(|a, b| (a.center() - eye).length_squared().total_cmp(&(b.center() - eye).length_squared()));
        let reach = |bounds: Aabb| bounds.size().length().mul_add(0.5, BOUNDS_MARGIN_METERS);
        let Some((first, others)) = boxes.split_first() else {
            return (eye + self.look.eye.rotation.normalize() * (Vec3::Z * -4.0), 3.0);
        };
        let grown = |held: Aabb, next: &Aabb| {
            let both = held.union(*next);
            if reach(both) <= MOST_REACH_METERS {
                both
            } else {
                held
            }
        };
        let held = others.iter().fold(*first, grown);
        (held.center(), reach(held).clamp(LEAST_REACH_METERS, MOST_REACH_METERS))
    }

    /// Toward where shadows are cast from. One shadow is drawn for all that stands in a scene, by the world's key, but a
    /// portrait's is its sitter's alone, and is cast by the light she is painted in.
    fn casts_from(&self, mood: &Palette) -> Vec3 {
        match self.mount {
            Mount::Open => mood.key_toward.normalize(),
            Mount::Portrait { .. } => mood.hand.casts_from(),
        }
    }

    /// The key light's view of what its shadow covers, and how many metres a texel is.
    fn casting(&self, toward: Vec3) -> (Mat4, f32) {
        let (center, reach) = match self.mount {
            Mount::Open => {
                let (center, reach) = self.covered();
                // A reach in steps, and a middle on whole texels, keep a shadow's edge still as a figure moves.
                (center, (reach * 4.0).ceil() / 4.0)
            }
            Mount::Portrait { head, canvas_meters, .. } => {
                (head + Vec3::Y * (BUST_BELOW_HEAD * canvas_meters), BUST_REACH * canvas_meters)
            }
        };
        let texel = 2.0 * reach / f32::from(CASTS_SIDE);
        let up = if toward.y.abs() > 0.99 {
            Vec3::Z
        } else {
            Vec3::Y
        };
        let turned = Mat4::look_at(Vec3::ZERO, toward * -1.0, up);
        let middle = turned.project_point(center).unwrap_or(Vec3::ZERO);
        let snapped = |at: f32| (at / texel).round() * texel;
        let (x, y) = (snapped(middle.x), snapped(middle.y));
        let (near, far) = (-middle.z - reach - CASTER_METERS, -middle.z + reach + CASTER_METERS);
        let flat = Mat4::orthographic(x - reach, x + reach, y - reach, y + reach, near, far);
        (flat.unwrap_or(Mat4::IDENTITY) * turned, texel)
    }

    #[expect(clippy::cast_precision_loss, reason = "a window's sides are far below what an f32 counts")]
    fn sides(&self) -> (f32, f32) {
        (self.width as f32, self.height as f32)
    }

    pub fn clip_from_world(&self) -> Mat4 {
        let (width, height) = self.sides();
        let Look { eye, vertical_radians, near_meters, far_meters } = self.look;
        let seen = Mat4::perspective(vertical_radians, width / height, near_meters, far_meters);
        let turned: Quat = eye.rotation.normalize().conjugate();
        let view = Mat4::from_rotation_translation(turned, turned * (eye.translation * -1.0));
        seen.unwrap_or(Mat4::IDENTITY) * view
    }

    /// What the shaders' `Scene` holds, for a picture that is still to be encoded as sRGB when `encodes`.
    pub fn block(&self, encodes: bool) -> Vec<u8> {
        let mood = self.mood.palette();
        let toward = self.casts_from(&mood);
        let (casts, texel) = self.casting(toward);
        let (width, height) = self.sides();

        let mut block = Block::default();
        block.matrix(self.clip_from_world());
        block.matrix(casts);
        block.vector(self.look.eye.translation, 1.0);
        block.vector(toward, texel);
        block.vector(mood.key, 0.0);
        // Sky above and the ground's bounce below are the first band's mean and its lean along `y`.
        let mean = (mood.sky + mood.bounce) * 0.5;
        let lean = (mood.sky - mood.bounce) * 0.5;
        for (mean, lean) in mean.to_array().into_iter().zip(lean.to_array()) {
            block.floats(&[0.0, lean, 0.0, mean]);
        }
        block.vector(mood.rim, mood.rim_sharpness);
        block.vector(mood.floor, 0.0);
        block.vector(mood.ink, mood.ink_strength);
        let Look { near_meters, far_meters, .. } = self.look;
        block.floats(&[width, height, f32::from(u8::from(encodes)), far_meters / (far_meters - near_meters)]);
        block.floats(mood.hand.rows().as_flattened());
        let (head, foot, canvas, [one, other]) = match self.mount {
            Mount::Open => (Vec3::ZERO, 0.0, 0.0, [0.0; 2]),
            Mount::Portrait { head, foot_meters, canvas_meters, chinks } => {
                (head, foot_meters, canvas_meters, chinks.census())
            }
        };
        block.vector(head, canvas);
        block.floats(&[foot, one, other, 0.0]);
        block.into_bytes()
    }

    /// The wakes that stir the air: those of whoever goes, the fastest first.
    fn strongest_wakes(&self) -> Vec<Wake> {
        let speed = |wake: &Wake| wake.velocity().length();
        let mut wakes: Vec<_> = self.wakes.iter().map(|trail| trail.wake).filter(|wake| speed(wake) > 0.0).collect();
        wakes.sort_by(|a, b| speed(b).total_cmp(&speed(a)));
        wakes.truncate(MOST_WAKES);
        wakes
    }

    /// What the shaders' `Air` holds.
    pub fn air_block(&self) -> Vec<u8> {
        air_block(&self.air, &self.strongest_wakes())
    }

    /// What the shaders' `Lights` holds.
    pub fn lights_block(&self) -> Vec<u8> {
        let (lights, soles) = (self.nearest_lights(), self.nearest_soles());
        let count = |held: usize| u32::try_from(held).unwrap_or(0);
        let mut block = Block::default();
        block.whole(count(lights.len()));
        block.whole(count(soles.len()));
        block.floats(&[0.0, 0.0]);
        for light in &lights {
            block.vector(light.at, light.reach_meters);
            block.vector(light.colour, 0.0);
        }
        block.fill(16 + 32 * MOST_LIGHTS);
        for sole in &soles {
            block.vector(sole.heel, sole.load);
            block.vector(sole.toe, 0.0);
        }
        block.fill(LIGHTS_BYTES);
        block.into_bytes()
    }
}

pub fn air_block(air: &Air, wakes: &[Wake]) -> Vec<u8> {
    let mut block = Block::default();
    let Wind { velocity, gusts } = air.wind();
    block.vector(velocity, gusts);
    for wave in air.waves() {
        block.floats(&wave.turns);
        block.floats(&[wave.phase, wave.share]);
    }
    block.whole(u32::try_from(wakes.len()).unwrap_or(0));
    block.floats(&[0.0; 3]);
    for wake in wakes {
        block.vector(wake.head, WAKE_REACH_METERS);
        block.vector(wake.tail, 0.0);
        block.vector(wake.velocity(), 0.0);
    }
    block.fill(AIR_BYTES);
    block.into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Chinks;

    #[test]
    fn a_portraits_shadow_is_her_own_lights_and_as_fine_whatever_stands_by() {
        // Catches a sitter lit from one side and shadowed from another, and a shadow spread over all of a figure whose bust
        // alone is seen: its texels are then so large that shade is lost beneath a nose.
        let mut scene = Scene::new(StorybookMood::CandlelitEmber, Look::default());
        let mood = StorybookMood::CandlelitEmber.palette();
        assert_eq!(scene.casts_from(&mood), mood.key_toward.normalize());

        let mount =
            Mount::Portrait { head: Vec3::Y * 1.5, foot_meters: 1.1, canvas_meters: 0.38, chinks: Chinks::Painted };
        scene.mount = mount;
        let bounds = Aabb { min: Vec3::splat(-4.0), max: Vec3::splat(4.0) };
        scene.stand(Footprint { entity: EntityId(1), bounds, soles: Vec::new() });
        assert_eq!(scene.casts_from(&mood), mood.hand.casts_from());
        let (casts, texel) = scene.casting(mood.hand.casts_from());
        assert!(texel < 0.000_43, "a texel of {texel} metres");
        let is_covered = |at: Vec3| {
            casts.project_point(at).is_some_and(|clip| clip.x.abs() < 1.0 && clip.y.abs() < 1.0 && clip.z > 0.0)
        };
        assert!(is_covered(Vec3::Y * 1.7) && is_covered(Vec3::Y * 1.1), "from her crown to where her paint runs out");
    }

    #[test]
    fn the_fastest_stir_the_air_and_who_takes_anothers_number_leaves_no_storm() {
        // Catches wakes chosen by who entered first or by who is slowest, one dragged across the scene from where the
        // last of that number stood, and one that blows on after its entity has left.
        let mut scene = Scene::new(StorybookMood::default(), Look::default());
        let at = |entity: u16, forth: f32| {
            let middle = Vec3::new(f32::from(entity) * 3.0, 1.0, forth);
            let bounds = Aabb { min: middle - Vec3::ONE, max: middle + Vec3::ONE };
            Footprint { entity: EntityId(entity), bounds, soles: Vec::new() }
        };
        for frame in 0_u8..60 {
            for entity in 1..=10 {
                scene.stand(at(entity, f32::from(frame) * 0.01 * f32::from(entity)));
            }
            scene.pass(16_666_667);
        }
        let wakes = scene.strongest_wakes();
        let who: Vec<_> = wakes.iter().map(|wake| wake.head.x / 3.0).collect();
        assert_eq!(who, [10.0, 9.0, 8.0, 7.0, 6.0, 5.0, 4.0, 3.0]);

        scene.forget(EntityId(10));
        scene.stand(at(10, 90.0));
        scene.pass(16_666_667);
        assert_eq!(scene.strongest_wakes()[0].head.x, 27.0, "who has just come stirs nothing");
    }
}
