//! Host-side frame validation and topological ordering (ADR-0021).

#[cfg(test)]
mod tests;

pub use super::frame_order::{ordered, reaches};
use crate::effect::Read;
use crate::frame::{
    Attachment, CreateFrame, DepthUse, Does, Ends, FrameRefused, Load, PassRefused, PassSpec, Scale, Size, Target,
    TargetKind, TargetSize,
};
use crate::host::check::placement::{self, Finds};
use crate::pass::Interface;
use crate::placement::Bind;
use crate::program::{Binding, ProgramId};
use crate::shape::{ColourFormat, Colours, DepthFormat, MAX_COLOUR_TARGETS, Samples, Shape};
use aethereal_data::ActorId;
use aethereal_window::WindowId;

/// The pass the renderer adds after the last of every frame that ends on a window: [`Interface`], onto the window
/// with no depth, beginning from what the frame drew there (ADR-0055).
fn interface() -> PassSpec {
    PassSpec::of::<Interface>(Does::Draw {
        into: vec![Attachment::keep(Target::End)],
        depth: DepthUse::Off,
        reads: Vec::new(),
    })
}

/// The format of a drawn frame's end: a colour target (window, colour texture, or window-following texture) or a
/// depth texture (`Ends::Depth`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndFormat {
    Colour(ColourFormat),
    Depth(DepthFormat),
}

/// What an effect pass is checked against of the effect it draws: what it reads, what it binds besides, and the shape
/// it was made for.
pub struct EffectReads<'a> {
    pub reads: &'a [Read],
    pub bindings: &'a [Binding],
    pub shape: Shape,
}

/// What the renderer keeps, as a frame's check looks it up, beside what a placement's check does.
pub trait Holds: Finds {
    /// The format of the surface of `window`: none when the renderer does not draw to it.
    fn window(&self, window: WindowId) -> Option<ColourFormat>;

    /// The longest side of a texture the GPU makes.
    fn longest(&self) -> u32;

    /// The most colour attachments one draw pass may target (at most [`MAX_COLOUR_TARGETS`]).
    fn max_colour_targets(&self) -> u32 {
        // MAX_COLOUR_TARGETS is 4, always fits in u32.
        u32::try_from(MAX_COLOUR_TARGETS).unwrap_or(4)
    }

    /// The effect kept under `id`: none when there is no program under it, or it is not an effect.
    fn effect(&self, id: ProgramId) -> Option<EffectReads<'_>>;
}

/// Checks that `by` may make a frame on a window whose main frame is owned by `owner`, or by none: the first to make one
/// owns it, and only it may replace it, until it releases it or ends (ADR-0025).
pub fn may_replace(owner: Option<ActorId>, by: ActorId) -> Result<(), FrameRefused> {
    match owner {
        Some(owner) if owner != by => Err(FrameRefused::Owned { owner }),
        Some(_) | None => Ok(()),
    }
}

/// Checks a frame before it is made, whole, as the builder would have built it and more: that it ends on a window
/// drawn to or on a texture of a size the GPU makes, that it has passes, each of a name of its own and, on a window,
/// none of the pass the renderer adds there, each reading and testing only what an earlier pass wrote, or a compute
/// pass what any pass of the frame writes, never what it writes or tests, and never a depth of four samples, each
/// writing colour into 1..=4 unique colour targets of one scale and one sample count and depth into depth of the same
/// scale and samples, each depth-only pass writing or testing a depth target, each effect drawing one sample a pixel,
/// reading and binding what it was made to and made for the shape it writes, no target of whole numbers holding four
/// samples, and that its last pass writes its end.
pub fn check(create: &CreateFrame, kept: &impl Holds) -> Result<(), FrameRefused> {
    let end = match create.ends {
        Ends::Window(window) => Some(EndFormat::Colour(kept.window(window).ok_or(FrameRefused::Window)?)),
        Ends::Texture { size: Size { width, height }, format } => {
            let most = kept.longest();
            let fits = (1..=most).contains(&width) && (1..=most).contains(&height);
            if !fits {
                return Err(FrameRefused::Size { width, height, most });
            }
            Some(EndFormat::Colour(format.colour()))
        }
        Ends::Depth { size: Size { width, height }, format } => {
            if format == DepthFormat::None {
                return Err(FrameRefused::Format);
            }
            let most = kept.longest();
            let fits = (1..=most).contains(&width) && (1..=most).contains(&height);
            if !fits {
                return Err(FrameRefused::Size { width, height, most });
            }
            Some(EndFormat::Depth(format))
        }
        Ends::Follows { window, format, .. } => {
            kept.window(window).ok_or(FrameRefused::Window)?;
            Some(EndFormat::Colour(format.colour()))
        }
        Ends::Compute => None,
    };
    if create.passes.is_empty() {
        return Err(FrameRefused::Empty);
    }
    if end.is_none() && !create.targets.is_empty() {
        return Err(FrameRefused::Targets);
    }
    let most = kept.longest();
    for spec in &create.targets {
        if let TargetSize::Fixed(Size { width, height }) = spec.size {
            let fits = (1..=most).contains(&width) && (1..=most).contains(&height);
            if !fits {
                return Err(FrameRefused::Size { width, height, most });
            }
        }
    }

    // The pass the renderer adds after the last of a frame on a window, which no pass of the frame may repeat.
    let added = match create.ends {
        Ends::Window(_) => vec![interface()],
        Ends::Texture { .. } | Ends::Depth { .. } | Ends::Follows { .. } | Ends::Compute => Vec::new(),
    };
    let mut written = Written { end: false, targets: vec![false; create.targets.len()] };
    let left = left(create);
    for (pass, at) in create.passes.iter().zip(0..) {
        let repeated = create.passes[..at as usize].iter().chain(&added).any(|before| before.repeats(pass));
        if repeated {
            return Err(FrameRefused::Repeated { pass: at });
        }
        end.map_or_else(
            || check_compute(create, &pass.does, &left),
            |end| check_pass(create, &pass.does, end, (&mut written, &left), kept),
        )
        .map_err(|why| FrameRefused::Pass { pass: at, why })?;
    }
    if end.is_none() {
        return Ok(());
    }
    // One no pass named, as each pass that names one was refused it.
    let unsampled = create.targets.iter().any(|spec| spec.kind == TargetKind::Uint && spec.samples != Samples::One);
    if unsampled {
        return Err(FrameRefused::Pass { pass: 0, why: PassRefused::Samples });
    }
    let ends = create.passes.last().is_some_and(|last| last.does.writes_end());
    if !ends {
        return Err(FrameRefused::Unended);
    }

    Ok(())
}

/// What passes wrote, those checked so far or all of the frame's: the end, and each target.
struct Written {
    end: bool,
    targets: Vec<bool>,
}

impl Written {
    /// Whether an earlier pass wrote `target`, which the check found in the frame.
    fn wrote(&self, target: Target) -> bool {
        match target {
            Target::End => self.end,
            Target::Texture(at) => self.targets[at as usize],
        }
    }

    /// Notes that a pass wrote `target`.
    fn write(&mut self, target: Target) {
        match target {
            Target::End => self.end = true,
            Target::Texture(at) => self.targets[at as usize] = true,
        }
    }
}

/// What every pass of `create` writes, its colour and its depth: what each target it names holds as the frame begins,
/// left by the last `Render` that drew it, which a compute pass may read before a pass writes it again (ADR-0026).
fn left(create: &CreateFrame) -> Written {
    let writes = |at: u32| create.passes.iter().any(|pass| pass.does.writes_texture(at));

    Written { end: false, targets: (0..).zip(&create.targets).map(|(at, _)| writes(at)).collect() }
}

impl Does {
    /// Every colour target this pass writes.
    #[must_use]
    pub fn written_targets(&self) -> Vec<Target> {
        match self {
            Self::Draw { into, .. } => into.iter().map(|attachment| attachment.target).collect(),
            Self::Effect { into, .. } => vec![*into],
            Self::Depth { .. } | Self::Compute { .. } => Vec::new(),
        }
    }

    /// What the pass binds: an effect's bindings, and nothing for a draw, depth-only, or compute pass, whose placements
    /// and dispatches bind their own.
    #[must_use]
    pub fn bindings(&self) -> &[Bind] {
        match self {
            Self::Effect { bindings, .. } => bindings,
            Self::Draw { .. } | Self::Depth { .. } | Self::Compute { .. } => &[],
        }
    }
}

/// Checks one pass of `create`, whose end is of `end`, after the passes that wrote what `written` says, in a frame whose
/// passes write what `left` says, and notes what it writes.
fn check_pass(
    create: &CreateFrame,
    does: &Does,
    end: EndFormat,
    (written, left): (&mut Written, &Written),
    kept: &impl Holds,
) -> Result<(), PassRefused> {
    match does {
        Does::Draw { into, depth, reads } => check_draw(create, (into, *depth, reads), end, written, kept),
        Does::Depth { depth, reads } => check_depth_pass(create, *depth, reads, end, written),
        Does::Effect { program, reads, into, bindings } => {
            check_effect(create, (*program, reads, *into, bindings), end, written, kept)
        }
        // A compute pass writes no target, and one it reads that no earlier pass wrote holds what the last `Render`
        // left. What it reads is checked against each compute program that joins it.
        Does::Compute { .. } => check_compute(create, does, left),
    }
}

/// Checks a [`Does::Draw`] pass with 1..=N colour attachments, depth usage, and target reads.
fn check_draw(
    create: &CreateFrame,
    (into, depth, reads): (&[Attachment], DepthUse, &[Target]),
    end: EndFormat,
    written: &mut Written,
    kept: &impl Holds,
) -> Result<(), PassRefused> {
    let limit = (kept.max_colour_targets() as usize).min(MAX_COLOUR_TARGETS);
    if into.is_empty() || into.len() > limit {
        return Err(PassRefused::Targets);
    }
    for (at, attachment) in into.iter().enumerate() {
        let duplicate = into[..at].iter().any(|before| before.target == attachment.target);
        if duplicate {
            return Err(PassRefused::DuplicateTarget);
        }
    }

    let first_colour = colour_of(create, into[0].target, end)?;
    let drawn = size_of(create, into[0].target);
    let samples = create.samples(into[0].target);
    if samples != Samples::One && first_colour.is_whole() {
        return Err(PassRefused::Samples);
    }
    for attachment in into {
        let colour = colour_of(create, attachment.target, end)?;
        let target_samples = create.samples(attachment.target);
        let target_scale = size_of(create, attachment.target);
        if target_samples != Samples::One && colour.is_whole() {
            return Err(PassRefused::Samples);
        }
        if target_samples != samples {
            return Err(PassRefused::Samples);
        }
        if target_scale != drawn {
            return Err(PassRefused::TargetScale);
        }
        let keeps = attachment.load == Load::Keep;
        if keeps && !written.wrote(attachment.target) {
            return Err(PassRefused::Unwritten);
        }
    }

    let mut own: Vec<Target> = into.iter().map(|attachment| attachment.target).collect();
    match depth {
        DepthUse::Off => {}
        DepthUse::Write(target) | DepthUse::Test(target) => {
            depth_of(create, target, drawn, samples, end)?;
            own.push(target);
        }
    }
    // What a draw reads is checked against each program that joins it, as the program is made to read it.
    reads_of(create, reads, &own, written)?;
    match depth {
        DepthUse::Off => {}
        DepthUse::Write(target) => written.write(target),
        DepthUse::Test(target) => {
            if !written.wrote(target) {
                return Err(PassRefused::Unwritten);
            }
        }
    }
    for attachment in into {
        written.write(attachment.target);
    }

    Ok(())
}

/// Checks a depth-only draw pass of `create`: it must name a depth target (never [`DepthUse::Off`] or a colour target),
/// cannot read the depth target it writes or tests, and on [`DepthUse::Test`] requires an earlier pass to have written
/// that depth target.
fn check_depth_pass(
    create: &CreateFrame,
    depth: DepthUse,
    reads: &[Target],
    end: EndFormat,
    written: &mut Written,
) -> Result<(), PassRefused> {
    let target = match depth {
        DepthUse::Off => return Err(PassRefused::Depth),
        DepthUse::Write(target) | DepthUse::Test(target) => target,
    };
    let _ = depth_target_of(create, target, end)?;
    let own = [target];
    reads_of(create, reads, &own, written)?;
    match depth {
        DepthUse::Off => {}
        DepthUse::Write(target) => written.write(target),
        DepthUse::Test(target) => {
            if !written.wrote(target) {
                return Err(PassRefused::Unwritten);
            }
        }
    }

    Ok(())
}

/// Checks a [`Does::Effect`] pass drawing into a single colour target.
fn check_effect(
    create: &CreateFrame,
    (program, reads, into, bindings): (ProgramId, &[Target], Target, &[Bind]),
    end: EndFormat,
    written: &mut Written,
    kept: &impl Holds,
) -> Result<(), PassRefused> {
    let colour = colour_of(create, into, end)?;
    let samples = create.samples(into);
    if samples != Samples::One {
        return Err(PassRefused::Samples);
    }
    let effect = kept.effect(program).ok_or(PassRefused::Effect)?;
    let read = reads_of(create, reads, &[into], written)?;
    if read != effect.reads {
        return Err(PassRefused::Reads);
    }
    if effect.shape != Shape::flat(colour) {
        return Err(PassRefused::Shape);
    }
    placement::check_bindings(bindings, effect.bindings, kept).map_err(|why| PassRefused::Bindings { why })?;
    written.write(into);

    Ok(())
}

/// Checks that a pass of `create`, whose passes write what `left` says, is a compute pass, as every pass of a frame of
/// compute passes alone is, that reads each target once, and only what the frame's passes write.
fn check_compute(create: &CreateFrame, does: &Does, left: &Written) -> Result<(), PassRefused> {
    let Does::Compute { reads } = does else {
        return Err(PassRefused::ComputeOnly);
    };
    if does.computes_twice() {
        return Err(PassRefused::ReadsTwice);
    }

    reads_of(create, reads, &[], left).map(drop)
}

/// How a pass reads each target of `reads`, in order: refused when one is the end, past the last target, one of `own`,
/// the pass's own targets, one `written` does not hold, what earlier passes wrote, or for a compute pass what any pass of
/// the frame does, or a depth of four samples.
fn reads_of(
    create: &CreateFrame,
    reads: &[Target],
    own: &[Target],
    written: &Written,
) -> Result<Vec<Read>, PassRefused> {
    let mut read = Vec::with_capacity(reads.len());
    for target in reads {
        let Target::Texture(at) = *target else {
            return Err(PassRefused::End);
        };
        let spec = *create.targets.get(at as usize).ok_or(PassRefused::Target)?;
        if own.contains(target) {
            return Err(PassRefused::Itself);
        }
        if !written.wrote(*target) {
            return Err(PassRefused::Unwritten);
        }
        let resolves = !spec.is_depth() || spec.samples == Samples::One;
        if !resolves {
            return Err(PassRefused::ReadsSamples);
        }
        read.push(spec.read());
    }

    Ok(read)
}

/// The colour format `target` is drawn in, the end being of `end`: refused when it is past the last target or a depth
/// target (including the end of an [`Ends::Depth`] frame).
fn colour_of(create: &CreateFrame, target: Target, end: EndFormat) -> Result<ColourFormat, PassRefused> {
    match target {
        Target::End => match end {
            EndFormat::Colour(colour) => Ok(colour),
            EndFormat::Depth(_) => Err(PassRefused::Colour),
        },
        Target::Texture(at) => {
            create.targets.get(at as usize).ok_or(PassRefused::Target)?.colour().ok_or(PassRefused::Colour)
        }
    }
}

/// The size of `target`, which the check found in the frame: the end is its own full size.
fn size_of(create: &CreateFrame, target: Target) -> TargetSize {
    match target {
        Target::End => TargetSize::Scaled(Scale::Full),
        Target::Texture(at) => create.targets[at as usize].size,
    }
}

/// Checks that `target` is a depth target (either a depth target in `targets` or the end of an [`Ends::Depth`] frame),
/// returning its target size and sample count.
fn depth_target_of(create: &CreateFrame, target: Target, end: EndFormat) -> Result<(TargetSize, Samples), PassRefused> {
    match target {
        Target::End => match end {
            EndFormat::Depth(_) => Ok((TargetSize::Scaled(Scale::Full), Samples::One)),
            EndFormat::Colour(_) => Err(PassRefused::Depth),
        },
        Target::Texture(at) => {
            let spec = create.targets.get(at as usize).ok_or(PassRefused::Target)?;
            if !spec.is_depth() {
                return Err(PassRefused::Depth);
            }
            Ok((spec.size, spec.samples))
        }
    }
}

/// Checks that `target` is one of depth, of the target size `drawn` and the samples `samples` of the targets its pass
/// draws into: a pass's targets are all of one size and one count of samples, as WebGPU draws it.
fn depth_of(
    create: &CreateFrame,
    target: Target,
    drawn: TargetSize,
    samples: Samples,
    end: EndFormat,
) -> Result<(), PassRefused> {
    let (target_size, target_samples) = depth_target_of(create, target, end)?;
    if target_size != drawn {
        return Err(PassRefused::DepthScale);
    }
    if target_samples != samples {
        return Err(PassRefused::Samples);
    }

    Ok(())
}

impl CreateFrame {
    /// It with the pass [`Interface`] after its last, as the renderer draws a frame that ends on a window (ADR-0055).
    pub(crate) fn interfaced(mut self) -> Self {
        self.passes.push(interface());

        self
    }

    /// The shape of a single-target pass that draws into `into`, using depth as `depth` says, in a frame whose end is
    /// of `end`, as its check let through: of the samples its colour holds, as its depth holds the same. An effect uses
    /// no depth.
    pub(crate) fn shape(&self, into: Target, depth: DepthUse, end: EndFormat) -> Shape {
        let colour = self.colour(into, end).unwrap_or(ColourFormat::Rgba8);

        Shape { colours: Colours::One(colour), samples: self.samples(into), depth: self.depth_format(depth, end) }
    }

    /// The shape of a draw pass writing `into` colour attachments, using depth as `depth` says, in a frame whose end is
    /// of `end`, as its check let through.
    #[must_use]
    pub fn draw_shape(&self, into: &[Attachment], depth: DepthUse, end: EndFormat) -> Shape {
        let formats: Vec<ColourFormat> =
            into.iter().filter_map(|attachment| self.colour(attachment.target, end)).collect();
        let colours = Colours::from_slice(&formats).unwrap_or(Colours::None);
        let samples = into.first().map_or(Samples::One, |attachment| self.samples(attachment.target));

        Shape { colours, samples, depth: self.depth_format(depth, end) }
    }

    /// The shape of a depth-only pass writing or testing `depth` with no colour target.
    #[must_use]
    pub fn depth_only_shape(&self, depth: DepthUse, end: EndFormat) -> Shape {
        let samples = depth.target().map_or(Samples::One, |target| self.samples(target));

        Shape { colours: Colours::None, samples, depth: self.depth_format(depth, end) }
    }

    /// The depth format of `depth`: [`DepthFormat::None`] when off, or the target's depth format.
    fn depth_format(&self, depth: DepthUse, end: EndFormat) -> DepthFormat {
        match depth.target() {
            None => DepthFormat::None,
            Some(Target::End) => match end {
                EndFormat::Depth(format) => format,
                EndFormat::Colour(_) => DepthFormat::None,
            },
            Some(Target::Texture(at)) => {
                self.targets.get(at as usize).and_then(|spec| spec.depth()).unwrap_or(DepthFormat::None)
            }
        }
    }

    /// How many samples `target` holds of each pixel: the end holds one.
    fn samples(&self, target: Target) -> Samples {
        match target {
            Target::End => Samples::One,
            Target::Texture(at) => self.targets.get(at as usize).map_or(Samples::One, |spec| spec.samples),
        }
    }

    /// The colour format `target` is drawn in, the end being of `end`: none for a depth target, or one past the last.
    fn colour(&self, target: Target, end: EndFormat) -> Option<ColourFormat> {
        match target {
            Target::End => match end {
                EndFormat::Colour(colour) => Some(colour),
                EndFormat::Depth(_) => None,
            },
            Target::Texture(at) => self.targets.get(at as usize)?.colour(),
        }
    }
}
