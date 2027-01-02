//! What a viewer has its stage do, and the mail that says so.

use aethereal_actor::{ActorRef, Answer, Fault, Receives, Turn, Within};
use aethereal_data::{Decode, Encode, Kind, Plain, Str, text, to_bytes};
use aethereal_ichor_render::{
    Direct, Grounded, Look, Material, Medium, Output, Resize, SetGround, SetMood, SetSuspended, SetTimeScale, SetWind,
    Stage, StepStage,
};
use aethereal_ichor_sdf::{MaterialId, Paint, Terrain};
use aethereal_math::Vec3;
use aethereal_render::frame::Size;
use alloc::vec;

/// How far the ground reaches each way from the origin.
const FLOOR_REACH_METERS: f32 = 1024.0;

/// Where the ground is laid when none is shown: a square of a metre that no camera about the origin sees, and nobody
/// comes to.
const AWAY_METERS: Vec3 = Vec3::new(4000.0, -4000.0, 4000.0);

/// One thing for the stage to do, which [`send`] mails it.
#[derive(Debug, Clone, PartialEq)]
pub enum StageCommand {
    /// See the scene from here.
    Look(Look),
    /// Have time go on at this pace.
    TimeScale(SetTimeScale),
    /// Rest while nobody sees the picture, and draw nothing, or wake.
    SetSuspended(bool),
    /// Have a while pass, though time stands.
    Step(StepStage),
    /// Take on this mood.
    Mood(SetMood),
    /// Have this wind blow.
    Wind(SetWind),
    /// Have the character do this.
    Direct(Direct),
    /// Draw a picture of this size.
    Resize(Resize),
    /// Lay level ground beneath the character, or take it away.
    Ground {
        /// Whether there is to be any.
        is_shown: bool,
    },
}

/// Kept with the ask for a picture of another size: the size asked for. Its answer is handed to `ViewerState::fitted`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.viewer.fitting")]
pub struct Fitting {
    pub size: Size,
}

/// Kept with the ask for the ground: whether any was to be shown. Its answer is handed to `ViewerState::grounded`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.viewer.laying")]
pub struct Laying {
    pub is_shown: bool,
}

/// The fault of a turn whose engine took no blob of the ground.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "ichor.viewer.ground_not_put")]
pub struct GroundNotPut {
    /// What the engine said.
    pub why: Str,
}

/// Mails `stage` what `command` says: a program's root, as its bootstrap handed it over, or a stage that the sender or
/// its parent spawned.
///
/// The sender handles what two of the commands are answered with: an `Output` with its
/// [`Fitting`], and a `Grounded` with its [`Laying`].
pub fn send<A>(stage: ActorRef<Stage>, command: &StageCommand, turn: &mut Turn<'_, A>) -> Result<(), Fault>
where
    A: Receives<Answer<Output, Fitting>> + Receives<Answer<Grounded, Laying>>,
{
    send_with_ground(stage, command, |laying| laying, turn)
}

/// Like [`send`], but wraps [`Laying`] in a caller-defined ask context `G` so an actor that also lays authored
/// terrains can handle both synthetic floor toggles and authored `SetGround` answers in one `#[answer]` handler.
pub fn send_with_ground<A, G>(
    stage: ActorRef<Stage>,
    command: &StageCommand,
    ground_context: impl FnOnce(Laying) -> G,
    turn: &mut Turn<'_, A>,
) -> Result<(), Fault>
where
    G: Kind + Encode<Within> + Decode<Within> + 'static,
    A: Receives<Answer<Output, Fitting>> + Receives<Answer<Grounded, G>>,
{
    // The ground's document is put as a blob before the turn is borrowed to write to the stage.
    if let StageCommand::Ground { is_shown } = *command {
        let ground = floor(turn, is_shown)?;
        let context = ground_context(Laying { is_shown });
        turn.to(stage).ask(&ground, &context)?;

        return Ok(());
    }

    let mut stage = turn.to(stage);
    match command {
        StageCommand::Look(look) => stage.send(look)?,
        StageCommand::TimeScale(scale) => stage.send(scale)?,
        StageCommand::SetSuspended(suspended) => stage.send(&SetSuspended { suspended: *suspended })?,
        StageCommand::Step(step) => stage.send(step)?,
        StageCommand::Mood(mood) => stage.send(mood)?,
        StageCommand::Wind(wind) => stage.send(wind)?,
        StageCommand::Direct(direct) => stage.send(direct)?,
        StageCommand::Resize(resize) => stage.ask(resize, &Fitting { size: resize.size })?,
        StageCommand::Ground { .. } => &mut stage,
    };

    Ok(())
}

/// Level ground of one cell. The stage takes no ground away, so for none a cell is laid where nobody sees it.
fn floor<A>(turn: &mut Turn<'_, A>, is_shown: bool) -> Result<SetGround, Fault> {
    let terrain = terrain(is_shown);
    let material = Material {
        medium: Medium::Stone,
        roughness: 0.9,
        cover: 0.0,
        base: Vec3::new(0.52, 0.49, 0.44),
        granulation: 0.6,
        emission: Vec3::ZERO,
        rim: 0.0,
        sway_meters: 0.0,
    };

    match turn.put(to_bytes(&terrain)?) {
        Ok(terrain) => Ok(SetGround { terrain, materials: vec![material] }),
        Err(refused) => Err(Fault::new(&GroundNotPut { why: text!("{refused}") })?),
    }
}

fn terrain(is_shown: bool) -> Terrain {
    let (corner, cell_meters) = if is_shown {
        (Vec3::new(-FLOOR_REACH_METERS, 0.0, -FLOOR_REACH_METERS), FLOOR_REACH_METERS * 2.0)
    } else {
        (AWAY_METERS, 1.0)
    };

    Terrain {
        corner,
        cell_meters,
        columns: 2,
        heights_meters: vec![0.0; 4],
        materials: 1,
        paints: vec![Paint { material: MaterialId(0), pigment: [0; 4], ink: 0.0 }],
    }
}

#[cfg(test)]
mod tests {
    use super::terrain;
    use aethereal_ichor_sdf::{Facet, Heights};
    use aethereal_math::Vec3;

    #[test]
    fn both_grounds_are_taken_and_only_the_one_shown_is_stood_on() {
        // Catches a terrain the stage refuses for its size or its distance, one whose edge a run soon comes to, and a
        // ground taken away that feet still stand on.
        let shown = Heights::new(&terrain(true));
        let hidden = Heights::new(&terrain(false));
        let (Ok(shown), Ok(hidden)) = (shown, hidden) else {
            panic!("a ground is refused");
        };

        for at in [Vec3::ZERO, Vec3::Z * 1000.0] {
            assert!(
                matches!(shown.facet(at), Facet::On { corners, .. } if corners.iter().all(|corner| corner.y == 0.0))
            );
            assert_eq!(hidden.facet(at), Facet::Outside);
        }
    }
}
