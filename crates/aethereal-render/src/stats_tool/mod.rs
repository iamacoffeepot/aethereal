//! The renderer's tool `render_stats` (ADR-0053): the next frame's statistics, the GPU's time over its passes, and the
//! adapter, so an agent reads the overlay's meters without a screenshot.
//!
//! It subscribes only while a call waits, and lets go once every call is answered, so a program that lists it spends
//! nothing on frame statistics until it is called.

#[cfg(test)]
mod tests;

use crate::Renderer;
use crate::spec::{PassTimes, ReadRenderStats, RenderStats};
use crate::stats::{
    DescribeGpu, FrameDrawing, FrameStats, GpuDescribed, GpuTimes, SubscribeFrameStats, SubscribeGpuTimes,
    UnsubscribeFrameStats, UnsubscribeGpuTimes,
};
use aethereal_actor::{Answered, Anywhere, Beginning, Fault, Held, Reply, Turn, actor, path};
use aethereal_data::{Bound, Plain, Str, text, to_bytes};
use aethereal_tools::{Called, tools};

/// The most bytes reading an input may take: one switch.
const INPUT_BYTES: usize = 8;

/// What the tool keeps for its ask of the adapter: nothing, as it asks once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.describing")]
pub struct Describing;

/// What the tool is made from: nothing.
#[derive(Debug, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.stats_tool_config")]
pub struct StatsToolConfig;

/// The tool `render_stats`: asks the [`Renderer`] for its adapter once, as it begins; at a call, subscribes to the
/// renderer's frame statistics and pass times, and answers each call waiting with the first of each heard after it,
/// a cycle that drew nothing answered at once, with no pass times. Under a held clock no cycle runs, and a call waits
/// until the next does.
#[derive(Bound)]
#[kind(name = "aether.render.stats_tool")]
pub struct StatsTool {
    adapter: Adapter,
    reading: Reading,
}

/// What the tool knows of the adapter.
#[derive(Bound)]
enum Adapter {
    /// Asked, as the tool began, and not yet answered.
    Asked,
    /// Answered.
    Told(GpuDescribed),
    /// The renderer did not answer, for this reason.
    Unanswered(Str),
}

/// Whether calls wait on the next frame.
#[derive(Bound)]
enum Reading {
    /// None does, and the tool is subscribed to nothing.
    Idle,
    /// These do, and the tool is subscribed to the renderer's frame statistics and pass times: what it has heard of
    /// each since the first call.
    Waiting { calls: Vec<Waiting>, frame: FrameHeard, times: TimesHeard },
}

/// A call waiting: its answer held, and whether it waits on the pass times.
#[derive(Bound)]
struct Waiting {
    held: Held<Called>,
    times: bool,
}

/// A frame's statistics, heard since the first call waiting, or not yet.
#[derive(Bound)]
enum FrameHeard {
    Awaited,
    Heard(FrameStats),
}

/// A frame's pass times, heard since the first call waiting, or not yet.
#[derive(Bound)]
enum TimesHeard {
    Awaited,
    Heard(GpuTimes),
}

#[tools(host, flagged, async)]
#[actor(parent = Anywhere, depends(Renderer))]
impl StatsTool {
    fn begin(_: StatsToolConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.to(path::<Renderer>(())).ask(&DescribeGpu, &Describing)?;

        Ok(Self { adapter: Adapter::Asked, reading: Reading::Idle })
    }

    /// Keeps the first frame's statistics heard while calls wait, and answers what it can.
    #[tell]
    fn frame_stats(&mut self, stats: FrameStats, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Reading::Waiting { frame: frame @ FrameHeard::Awaited, .. } = &mut self.reading {
            *frame = FrameHeard::Heard(stats);
        }

        self.answer(turn)
    }

    /// Keeps the first pass times heard while calls wait, and answers what it can.
    #[tell]
    fn gpu_times(&mut self, heard: GpuTimes, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Reading::Waiting { times: times @ TimesHeard::Awaited, .. } = &mut self.reading {
            *times = TimesHeard::Heard(heard);
        }

        self.answer(turn)
    }

    /// Keeps the adapter, or why it was not told, and answers what it can.
    #[answer]
    fn gpu_described(
        &mut self,
        (answered, Describing): (Answered<GpuDescribed>, Describing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.adapter = match answered {
            Answered::Yes(described) => Adapter::Told(described),
            Answered::No(why) => Adapter::Unanswered(text!("the renderer did not say its adapter: {why:?}")),
        };

        self.answer(turn)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn render_stats(&mut self, asked: ReadRenderStats, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let (held, later) = turn.hold();
        let waiting = Waiting { held, times: asked.gpu_times.unwrap_or(true) };
        match &mut self.reading {
            Reading::Waiting { calls, .. } => calls.push(waiting),
            Reading::Idle => {
                turn.to(path::<Renderer>(())).send(&SubscribeFrameStats)?;
                turn.to(path::<Renderer>(())).send(&SubscribeGpuTimes)?;
                self.reading =
                    Reading::Waiting { calls: vec![waiting], frame: FrameHeard::Awaited, times: TimesHeard::Awaited };
            }
        }

        Ok(Reply::Later(later))
    }
}

impl StatsTool {
    /// Answers each call waiting that what is heard answers, and once none waits, lets go of the renderer.
    fn answer(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Reading::Waiting { calls, frame: FrameHeard::Heard(stats), times } = &mut self.reading else {
            return Ok(());
        };
        let adapter = match &self.adapter {
            Adapter::Asked => return Ok(()),
            Adapter::Told(described) => Ok(described),
            Adapter::Unanswered(why) => Err(why),
        };
        let mut still = Vec::new();
        for waiting in calls.drain(..) {
            let Some(gpu_times) = answered(waiting.times, stats.drawn, times) else {
                still.push(waiting);
                continue;
            };
            let called = match adapter {
                Ok(described) => {
                    let read = RenderStats { frame: *stats, adapter: described.clone(), gpu_times };
                    Called::output(turn, to_bytes(&read)?)
                }
                Err(why) => Called::Refused(why.clone()),
            };
            turn.answer(waiting.held, &called)?;
        }
        *calls = still;

        if calls.is_empty() {
            turn.to(path::<Renderer>(())).send(&UnsubscribeFrameStats)?;
            turn.to(path::<Renderer>(())).send(&UnsubscribeGpuTimes)?;
            self.reading = Reading::Idle;
        }

        Ok(())
    }
}

/// The pass times a call that `asked` for them or not is answered with, by what the frame read drew, `drawn`, and what
/// is heard of them: none yet, when it asked, the frame drew, and they are not heard, and it waits on; and none to wait
/// on when the frame drew nothing, as no pass ran.
fn answered(asked: bool, drawn: FrameDrawing, times: &TimesHeard) -> Option<PassTimes> {
    if !asked {
        return Some(PassTimes::Unasked);
    }
    match times {
        TimesHeard::Heard(GpuTimes::Took { elapsed_nanos, passes }) => {
            Some(PassTimes::Took { elapsed_nanos: *elapsed_nanos, passes: passes.clone() })
        }
        TimesHeard::Heard(GpuTimes::Unsupported) => Some(PassTimes::Unsupported),
        TimesHeard::Awaited => match drawn {
            FrameDrawing::Undrawn => Some(PassTimes::Undrawn),
            FrameDrawing::Drawn(_) => None,
        },
    }
}
