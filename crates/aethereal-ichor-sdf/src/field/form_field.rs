use super::mixture::Mixture;
use super::range::Range;
use super::{Field, Influences, Sample};
use crate::blend::{Blend, Nearer};
use crate::stroke::Relief;
use crate::volume::{Volume, grown};
use crate::{BoneId, ExpressionId, Form, FormRefused, NodeId, Paint, SdfNode};
use aethereal_math::{Aabb, Vec3};
use alloc::vec;
use alloc::vec::Vec;

/// How much of a box's size its faces are moved out by, for what rounding may have taken off it.
const BOUNDS_SLACK: f32 = 1.0 / 1_048_576.0;

/// One solid of a form, checked and ready to evaluate: the only way from a [`Form`] to a [`Field`].
///
/// It holds only the nodes the solid is made from. A distance is one pass forward over them. A sample then passes
/// back over them once, handing each node's weight on to what it was made from in the shares its distance was, which
/// are its partial derivatives, so what reaches a shape is how much that shape's bone moves the surface.
#[derive(Debug, Clone, PartialEq)]
pub struct FormField {
    /// Each names only steps before it, and the last is the solid.
    steps: Vec<Step>,
    bounds: Aabb,
    steepness: f32,
}

/// What a [`FormField`] is evaluated in.
#[derive(Debug, Clone, Default)]
pub struct FormScratch {
    distances: Vec<f32>,
    weights: Vec<f32>,
    pulls: Vec<(BoneId, f32)>,
    ranges: Vec<Range>,
}

/// A node with its inputs as places among the steps.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Step {
    Shape { volume: Volume, paint: Paint, bone: BoneId },
    Join { left: usize, right: usize, blend: f32 },
    Carve { from: usize, cutter: usize, blend: f32 },
    Clay { base: usize, relief: Relief },
}

impl FormField {
    /// The solid at `solid`, as the form has it.
    pub fn new(form: &Form, solid: NodeId) -> Result<Self, FormRefused> {
        form.check()?;
        Self::build(&form.nodes, solid)
    }

    /// The solid at `solid`, as one of the form's expressions has it.
    pub fn expressing(form: &Form, solid: NodeId, expression: ExpressionId) -> Result<Self, FormRefused> {
        form.check()?;
        let expressed =
            form.expressions.get(usize::from(expression.0)).ok_or(FormRefused::Expression { expression })?;
        Self::build(&expressed.changed(&form.nodes), solid)
    }

    /// The solid at `solid` of `nodes`, which are checked.
    fn build(nodes: &[SdfNode], solid: NodeId) -> Result<Self, FormRefused> {
        if solid.index() >= nodes.len() {
            return Err(FormRefused::Node { node: solid });
        }

        let every: Vec<Step> = nodes.iter().map(Step::from).collect();
        let own: Vec<usize> = (0..every.len()).collect();
        let steps = needed(&every, &own, solid.index());
        let bounds = bounds(&steps);
        let extent = bounds.size().to_array().into_iter().fold(0.0, f32::max);
        // A node that is no solid of the form's may still be asked for, and its reach was not checked.
        if !extent.is_finite() {
            return Err(FormRefused::Unbounded { node: solid });
        }

        let farthest =
            bounds.min.to_array().into_iter().chain(bounds.max.to_array()).map(f32::abs).fold(extent, f32::max);
        let steepness = steepness(&steps);
        Ok(Self { steps, bounds: grown(bounds, farthest * BOUNDS_SLACK), steepness })
    }

    /// Which step each one is the same as wherever `region` reaches, itself where it is like no other.
    fn alike(&self, region: Aabb, ranges: &mut Vec<Range>) -> Vec<usize> {
        let middle = region.center();
        let reach = region.size().length() * 0.5;
        ranges.clear();
        let mut alike: Vec<usize> = Vec::with_capacity(self.steps.len());
        for (place, step) in self.steps.iter().enumerate() {
            let (range, same) = match step {
                Step::Shape { volume, .. } => {
                    let distance = volume.distance(middle);
                    // All the lengths a distance is worked out from, of which rounding takes a part.
                    let lengths = distance.abs() + middle.length() + reach + volume.remoteness();
                    (Range::about(distance, reach).rounded(lengths), place)
                }
                Step::Join { left, right, blend } => {
                    let (near, far) = (ranges[*left], ranges[*right]);
                    let same = if far.is_beyond(near, *blend) {
                        alike[*left]
                    } else if near.is_beyond(far, *blend) {
                        alike[*right]
                    } else {
                        place
                    };
                    (Range::joined(near, far, *blend), same)
                }
                Step::Carve { from, cutter, blend } => {
                    let (from_range, cutter_range) = (ranges[*from], ranges[*cutter]);
                    let same = if cutter_range.is_beyond(from_range.negated(), *blend) {
                        alike[*from]
                    } else {
                        place
                    };
                    (Range::carved(from_range, cutter_range, *blend), same)
                }
                Step::Clay { base, relief } => {
                    if relief.touched().intersects(region) {
                        (ranges[*base].worked(relief.least(), relief.greatest()), place)
                    } else {
                        (ranges[*base], alike[*base])
                    }
                }
            };
            ranges.push(range);
            alike.push(same);
        }
        alike
    }

    /// Works out every step's distance, and gives the solid's.
    fn measure(&self, at: Vec3, distances: &mut Vec<f32>) -> f32 {
        distances.clear();
        let mut distance = f32::INFINITY;
        for step in &self.steps {
            distance = step.distance(at, distances);
            distances.push(distance);
        }
        distance
    }

    /// The paint of the shape reached by taking the heavier side of each join.
    fn heaviest(&self, distances: &[f32]) -> Paint {
        let mut place = self.steps.len() - 1;
        loop {
            place = match self.steps[place] {
                Step::Shape { paint, .. } => return paint,
                Step::Join { left, right, blend } => match Blend::join(distances[left], distances[right], blend).nearer
                {
                    Nearer::Left => left,
                    Nearer::Right => right,
                },
                Step::Carve { from, .. } => from,
                Step::Clay { base, .. } => base,
            };
        }
    }
}

impl Field for FormField {
    type Scratch = FormScratch;

    fn distance(&self, at: Vec3, scratch: &mut FormScratch) -> f32 {
        self.measure(at, &mut scratch.distances)
    }

    fn sample(&self, at: Vec3, scratch: &mut FormScratch) -> Sample {
        let FormScratch { distances, weights, pulls, .. } = scratch;
        let distance = self.measure(at, distances);

        weights.clear();
        weights.resize(self.steps.len(), 0.0);
        weights[self.steps.len() - 1] = 1.0;
        pulls.clear();
        let mut mixture = Mixture::default();
        for (place, step) in self.steps.iter().enumerate().rev() {
            let weight = weights[place];
            // What does not reach the surface here has nothing to hand on.
            if weight <= 0.0 {
                continue;
            }

            match *step {
                Step::Shape { paint, bone, .. } => {
                    pulls.push((bone, weight));
                    mixture.add(paint, weight);
                }
                Step::Join { left, right, blend } => {
                    let blend = Blend::join(distances[left], distances[right], blend);
                    let (nearer, farther) = match blend.nearer {
                        Nearer::Left => (left, right),
                        Nearer::Right => (right, left),
                    };
                    let handed = weight * blend.farther_share;
                    weights[farther] += handed;
                    weights[nearer] += weight - handed;
                }
                Step::Carve { from, .. } => weights[from] += weight,
                Step::Clay { base, .. } => weights[base] += weight,
            }
        }

        let paint = mixture.paint(self.heaviest(distances));
        Sample { distance, influences: Influences::gather(pulls), paint }
    }

    fn within(&self, region: Aabb, scratch: &mut FormScratch) -> Self {
        let farthest = region.min.length().max(region.max.length());
        let region = grown(region, farthest * BOUNDS_SLACK);
        let alike = self.alike(region, &mut scratch.ranges);
        let steps = needed(&self.steps, &alike, self.steps.len() - 1);
        let steepness = steepness(&steps);
        Self { steps, bounds: self.bounds, steepness }
    }

    fn is_alike(&self, other: &Self) -> bool {
        // The bounds are the whole solid's, and say nothing of a distance.
        self.steps == other.steps
    }

    fn bounds(&self) -> Aabb {
        self.bounds
    }

    fn steepness(&self) -> f32 {
        self.steepness
    }
}

impl From<&SdfNode> for Step {
    /// The node, whose inputs are places among the nodes.
    fn from(node: &SdfNode) -> Self {
        match *node {
            SdfNode::Shape { shape, paint, bone } => Self::Shape { volume: shape.into(), paint, bone },
            SdfNode::Join { left, right, blend_meters } => {
                Self::Join { left: left.index(), right: right.index(), blend: blend_meters }
            }
            SdfNode::Carve { from, cutter, blend_meters } => {
                Self::Carve { from: from.index(), cutter: cutter.index(), blend: blend_meters }
            }
            SdfNode::Clay { base, stroke } => Self::Clay { base: base.index(), relief: stroke.into() },
        }
    }
}

impl Step {
    /// The places of the steps it is made from, two at the most.
    fn inputs(&self) -> [Option<usize>; 2] {
        match *self {
            Self::Shape { .. } => [None, None],
            Self::Join { left, right, .. } => [Some(left), Some(right)],
            Self::Carve { from, cutter, .. } => [Some(from), Some(cutter)],
            Self::Clay { base, .. } => [Some(base), None],
        }
    }

    /// The same step with each input at the place `moved` gives for it.
    fn with_inputs(&self, moved: impl Fn(usize) -> usize) -> Self {
        match *self {
            Self::Shape { .. } => *self,
            Self::Join { left, right, blend } => Self::Join { left: moved(left), right: moved(right), blend },
            Self::Carve { from, cutter, blend } => Self::Carve { from: moved(from), cutter: moved(cutter), blend },
            Self::Clay { base, relief } => Self::Clay { base: moved(base), relief },
        }
    }

    /// The distance to what this step makes, given those of the steps before it.
    fn distance(&self, at: Vec3, before: &[f32]) -> f32 {
        match self {
            Self::Shape { volume, .. } => volume.distance(at),
            Self::Join { left, right, blend } => Blend::join(before[*left], before[*right], *blend).distance,
            Self::Carve { from, cutter, blend } => Blend::carve(before[*from], before[*cutter], *blend),
            Self::Clay { base, relief } => before[*base] + relief.at(at),
        }
    }
}

/// The steps that make the one at `solid`, in their order, where each stands for the one `alike` has in its place.
fn needed(steps: &[Step], alike: &[usize], solid: usize) -> Vec<Step> {
    // A step names only steps before it, so one pass back finds all that the solid is made from.
    let mut needed = vec![false; steps.len()];
    needed[alike[solid]] = true;
    for place in (0..=alike[solid]).rev() {
        if needed[place] {
            for input in steps[place].inputs().into_iter().flatten() {
                needed[alike[input]] = true;
            }
        }
    }

    let mut places = vec![0; steps.len()];
    let mut kept = Vec::new();
    for (index, step) in steps.iter().enumerate().filter(|(index, _)| needed[*index]) {
        places[index] = kept.len();
        kept.push(step.with_inputs(|input| places[alike[input]]));
    }
    kept
}

/// A box that holds what is solid at the last of `steps`.
///
/// Each step's box, with its faces moved out by any length, also holds every point whose distance is below that
/// length. It is true of a shape, whose distance is exact, and each step below keeps it so.
///
/// A join is below a length only where both sides are within a blend's width of being so and the nearer within a sixth
/// of it, the most a blend lowers a distance. The first keeps the box of many joins near their surface: a sixth added
/// at each, all around, would grow it without end.
fn bounds(steps: &[Step]) -> Aabb {
    let mut boxes: Vec<Aabb> = Vec::with_capacity(steps.len());
    let mut bounds = Aabb::EMPTY;
    for step in steps {
        bounds = match step {
            Step::Shape { volume, .. } => volume.bounds(),
            Step::Join { left, right, blend } => {
                let (left, right) = (boxes[*left], boxes[*right]);
                let both = left.union(right);
                let shared = grown(left, *blend).intersection(grown(right, *blend));
                both.union(shared.intersection(grown(both, Blend::deepest(*blend))))
            }
            Step::Carve { from, .. } => boxes[*from],
            Step::Clay { base, relief } => relief.bounds(boxes[*base]),
        };
        boxes.push(bounds);
    }
    bounds
}

/// The most the distance of the last of `steps` changes over a metre. A join's is a mean of its sides' by its shares,
/// so no more than the greater, and a stroke adds its own.
fn steepness(steps: &[Step]) -> f32 {
    let mut slopes: Vec<f32> = Vec::with_capacity(steps.len());
    let mut steepness = 1.0;
    for step in steps {
        steepness = match step {
            Step::Shape { .. } => 1.0,
            Step::Join { left, right, .. } => slopes[*left].max(slopes[*right]),
            Step::Carve { from, cutter, .. } => slopes[*from].max(slopes[*cutter]),
            Step::Clay { base, relief } => slopes[*base] + relief.steepness(),
        };
        slopes.push(steepness);
    }
    steepness
}
