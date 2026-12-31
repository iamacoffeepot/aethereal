//! Precomputed physical target aliasing and per-pass store operations for a checked frame (ADR-0025, ADR-0048).

use crate::frame::{
    Attachment, CreateFrame, DepthUse, Does, Load, PassSpec, Target, TargetKind, TargetSize, TargetSpec,
};
use crate::shape::Samples;

/// Index into a frame's deduplicated physical texture slots.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlotIndex(pub usize);

/// Physical GPU texture allocation specification for one deduplicated slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlotSpec {
    pub kind: TargetKind,
    pub size: TargetSize,
    pub samples: Samples,
    /// True when every render pass touching this 4x attachment clears on load and discards on store, making it safe
    /// for `wgpu::TextureUsages::TRANSIENT_ATTACHMENT` (memoryless tile storage on Apple Silicon and mobile Vulkan).
    pub transient: bool,
    /// True when this slot carries cross-frame state (`reads_last`), starts with `Load::Keep`/`DepthUse::Test`, or is
    /// untouched by any pass and must remain privately owned by its frame rather than borrowed from the global scratch
    /// pool.
    pub pinned: bool,
}

/// Mapping from one logical target in `CreateFrame::targets` to its physical slot(s) and readback capture state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TargetBinding {
    /// Physical slot drawn into (or written/tested as depth).
    pub drawn_slot: SlotIndex,
    /// Physical 1x slot resolved into at pass end (`Some` for 4x colour targets, `None` otherwise).
    pub resolved_slot: Option<SlotIndex>,
    /// Physical 1x slot read by later passes and copied by `ReadFrameTarget` (`None` for 4x depth targets).
    pub read_slot: Option<SlotIndex>,
    /// Last pass index that writes or depth-tests this logical target (`None` when no pass touches it).
    pub capture_pass: Option<usize>,
    /// Whether `read_slot` still holds this target's exact final pixels after all passes of the frame finish.
    pub preserved_after_render: bool,
}

/// Precomputed `wgpu::StoreOp` decisions for one pass in a frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PassOps {
    /// Store op for each colour attachment in `Does::Draw::into` (empty for `Depth`, `Effect`, and `Compute`).
    pub colour_stores: Vec<wgpu::StoreOp>,
    /// Store op for `depth_ops` in `Does::Draw` or `Does::Depth` (`Store` when `DepthUse::Off`).
    pub depth_store: wgpu::StoreOp,
}

/// Precomputed physical slot assignment and per-pass store operations for a checked [`CreateFrame`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FramePlan {
    pub slots: Vec<SlotSpec>,
    pub targets: Vec<TargetBinding>,
    pub passes: Vec<PassOps>,
}

/// Inclusive pass-index interval `[first, last]` during which a logical target resource is live.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Interval {
    first: usize,
    last: usize,
}

impl Interval {
    /// Extends an optional interval to include `pass`.
    fn extend(slot: &mut Option<Self>, pass: usize) {
        match slot {
            Some(interval) => {
                interval.first = interval.first.min(pass);
                interval.last = interval.last.max(pass);
            }
            None => *slot = Some(Self { first: pass, last: pass }),
        }
    }
}

/// Which physical resource role of a logical target an allocation entry represents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Single,
    Multisample,
}

/// One physical texture allocation request fed into the greedy interval-graph allocator.
#[derive(Debug, Clone, Copy)]
struct Allocation {
    target: usize,
    role: Role,
    spec: SlotSpec,
    interval: Option<Interval>,
    pinned: bool,
}

impl FramePlan {
    /// Computes physical target slot aliasing and per-pass store operations for `create`.
    pub fn of(create: &CreateFrame) -> Self {
        let target_count = create.targets.len();
        let cross_frame = cross_frame_targets(&create.passes, target_count);
        let passes = plan_pass_ops(&create.targets, &create.passes, &cross_frame);

        let mut single_intervals: Vec<Option<Interval>> = vec![None; target_count];
        let mut multisample_intervals: Vec<Option<Interval>> = vec![None; target_count];
        let mut capture_passes: Vec<Option<usize>> = vec![None; target_count];
        let mut starts_with_keep_single = vec![false; target_count];
        let mut starts_with_keep_multi = vec![false; target_count];
        let mut multisample_transient = vec![true; target_count];

        for (pass_index, pass) in create.passes.iter().enumerate() {
            record_pass_liveness(
                pass_index,
                pass,
                &passes[pass_index],
                &create.targets,
                &mut single_intervals,
                &mut multisample_intervals,
                &mut capture_passes,
                &mut starts_with_keep_single,
                &mut starts_with_keep_multi,
                &mut multisample_transient,
            );
        }

        let mut requests = Vec::with_capacity(target_count * 2);
        for (target, spec) in create.targets.iter().enumerate() {
            let has_single = spec.samples == Samples::One || !spec.is_depth();
            if has_single {
                let interval = single_intervals[target];
                let pinned = cross_frame[target] || starts_with_keep_single[target] || interval.is_none();
                requests.push(Allocation {
                    target,
                    role: Role::Single,
                    spec: SlotSpec {
                        kind: spec.kind,
                        size: spec.size,
                        samples: Samples::One,
                        transient: false,
                        pinned,
                    },
                    interval,
                    pinned,
                });
            }
            if spec.samples == Samples::Four {
                let interval = multisample_intervals[target];
                let transient = interval.is_some() && multisample_transient[target];
                let pinned = starts_with_keep_multi[target] || interval.is_none();
                requests.push(Allocation {
                    target,
                    role: Role::Multisample,
                    spec: SlotSpec { kind: spec.kind, size: spec.size, samples: Samples::Four, transient, pinned },
                    interval,
                    pinned,
                });
            }
        }

        let (slots, assigned) = allocate_slots(&requests);
        let mut single_slot: Vec<Option<SlotIndex>> = vec![None; target_count];
        let mut multi_slot: Vec<Option<SlotIndex>> = vec![None; target_count];
        for (request, slot) in requests.iter().zip(assigned) {
            match request.role {
                Role::Single => single_slot[request.target] = Some(slot),
                Role::Multisample => multi_slot[request.target] = Some(slot),
            }
        }

        let mut targets = Vec::with_capacity(target_count);
        for (target, spec) in create.targets.iter().enumerate() {
            let (drawn_slot, resolved_slot, read_slot) = match (spec.is_depth(), spec.samples) {
                (_, Samples::One) => {
                    let slot = single_slot[target].expect("single-sample target has a 1x slot");
                    (slot, None, Some(slot))
                }
                (false, Samples::Four) => {
                    let samples_slot = multi_slot[target].expect("4x colour target has a 4x slot");
                    let resolved = single_slot[target].expect("4x colour target has a 1x resolved slot");
                    (samples_slot, Some(resolved), Some(resolved))
                }
                (true, Samples::Four) => {
                    let samples_slot = multi_slot[target].expect("4x depth target has a 4x slot");
                    (samples_slot, None, None)
                }
            };
            targets.push(TargetBinding {
                drawn_slot,
                resolved_slot,
                read_slot,
                capture_pass: capture_passes[target],
                preserved_after_render: false,
            });
        }

        for target in 0..target_count {
            let binding = targets[target];
            let Some(read_slot) = binding.read_slot else {
                continue;
            };
            let Some(capture_pass) = binding.capture_pass else {
                targets[target].preserved_after_render = true;
                continue;
            };
            let overwritten = targets.iter().enumerate().any(|(other, other_binding)| {
                other != target
                    && other_binding.read_slot == Some(read_slot)
                    && other_binding.capture_pass.is_some_and(|other_pass| other_pass > capture_pass)
            });
            let discarded =
                create.targets[target].is_depth() && passes[capture_pass].depth_store == wgpu::StoreOp::Discard;
            targets[target].preserved_after_render = !overwritten && !discarded;
        }

        Self { slots, targets, passes }
    }
}

/// Identifies logical targets read by a compute pass before any earlier pass in the frame wrote them (`reads_last`),
/// which therefore carry state across `Render` cycles and must never be aliased or discarded.
fn cross_frame_targets(passes: &[PassSpec], target_count: usize) -> Vec<bool> {
    let mut written = vec![false; target_count];
    let mut cross_frame = vec![false; target_count];
    for pass in passes {
        match &pass.does {
            Does::Compute { reads } => {
                for target in reads {
                    if let Target::Texture(at) = *target {
                        let index = at as usize;
                        if index < target_count && !written[index] {
                            cross_frame[index] = true;
                        }
                    }
                }
            }
            Does::Draw { into, depth, .. } => {
                for attachment in into {
                    if let Target::Texture(at) = attachment.target {
                        if let Some(flag) = written.get_mut(at as usize) {
                            *flag = true;
                        }
                    }
                }
                if let DepthUse::Write(Target::Texture(at)) = *depth {
                    if let Some(flag) = written.get_mut(at as usize) {
                        *flag = true;
                    }
                }
            }
            Does::Depth { depth: DepthUse::Write(Target::Texture(at)), .. } => {
                if let Some(flag) = written.get_mut(*at as usize) {
                    *flag = true;
                }
            }
            Does::Effect { into: Target::Texture(at), .. } => {
                if let Some(flag) = written.get_mut(*at as usize) {
                    *flag = true;
                }
            }
            Does::Depth { .. } | Does::Effect { into: Target::End, .. } => {}
        }
    }

    cross_frame
}

/// Precomputes `StoreOp::Store` vs `StoreOp::Discard` for every pass's colour and depth attachments.
fn plan_pass_ops(targets: &[TargetSpec], passes: &[PassSpec], cross_frame: &[bool]) -> Vec<PassOps> {
    passes
        .iter()
        .enumerate()
        .map(|(pass_index, pass)| {
            let later = &passes[pass_index + 1..];
            match &pass.does {
                Does::Draw { into, depth, .. } => {
                    let colour_stores =
                        into.iter().map(|attachment| colour_store_op(attachment, targets, later)).collect();
                    let depth_store = depth_store_op(*depth, later, cross_frame);
                    PassOps { colour_stores, depth_store }
                }
                Does::Depth { depth, .. } => {
                    PassOps { colour_stores: Vec::new(), depth_store: depth_store_op(*depth, later, cross_frame) }
                }
                Does::Effect { .. } | Does::Compute { .. } => {
                    PassOps { colour_stores: Vec::new(), depth_store: wgpu::StoreOp::Store }
                }
            }
        })
        .collect()
}

/// Store operation for one colour attachment: 4x MSAA sample views discard when no later pass keeps them before a
/// fresh clear (resolved 1x pixels are always written to `resolve_target` regardless of `StoreOp::Discard`).
fn colour_store_op(attachment: &Attachment, targets: &[TargetSpec], later: &[PassSpec]) -> wgpu::StoreOp {
    let Target::Texture(target) = attachment.target else {
        return wgpu::StoreOp::Store;
    };
    let Some(spec) = targets.get(target as usize) else {
        return wgpu::StoreOp::Store;
    };
    if spec.samples != Samples::Four {
        return wgpu::StoreOp::Store;
    }

    for next in later {
        let Does::Draw { into, .. } = &next.does else {
            continue;
        };
        for next_attachment in into {
            if next_attachment.target == Target::Texture(target) {
                return match next_attachment.load {
                    Load::Keep => wgpu::StoreOp::Store,
                    Load::Clear | Load::ClearZero => wgpu::StoreOp::Discard,
                };
            }
        }
    }

    wgpu::StoreOp::Discard
}

/// Store operation for one depth attachment: discards when no later pass reads or tests the depth target before a
/// fresh `DepthUse::Write` and the target is not read across frames via `reads_last`.
fn depth_store_op(depth: DepthUse, later: &[PassSpec], cross_frame: &[bool]) -> wgpu::StoreOp {
    let target = match depth {
        DepthUse::Off | DepthUse::Write(Target::End) | DepthUse::Test(Target::End) => return wgpu::StoreOp::Store,
        DepthUse::Write(Target::Texture(target)) | DepthUse::Test(Target::Texture(target)) => target,
    };

    for next in later {
        if pass_reads_texture(&next.does, target) {
            return wgpu::StoreOp::Store;
        }
        match pass_depth(&next.does) {
            DepthUse::Test(Target::Texture(next_target)) if next_target == target => return wgpu::StoreOp::Store,
            DepthUse::Write(Target::Texture(next_target)) if next_target == target => return wgpu::StoreOp::Discard,
            DepthUse::Off | DepthUse::Test(_) | DepthUse::Write(_) => {}
        }
    }

    if cross_frame.get(target as usize).copied().unwrap_or(false) {
        wgpu::StoreOp::Store
    } else {
        wgpu::StoreOp::Discard
    }
}

/// Whether `does` binds `Target::Texture(target)` in its shader `reads`.
fn pass_reads_texture(does: &Does, target: u32) -> bool {
    let reads = match does {
        Does::Draw { reads, .. } | Does::Depth { reads, .. } | Does::Effect { reads, .. } | Does::Compute { reads } => {
            reads.as_slice()
        }
    };

    reads.contains(&Target::Texture(target))
}

/// Depth usage of `does`, or `DepthUse::Off` for effect and compute passes.
const fn pass_depth(does: &Does) -> DepthUse {
    match does {
        Does::Draw { depth, .. } | Does::Depth { depth, .. } => *depth,
        Does::Effect { .. } | Does::Compute { .. } => DepthUse::Off,
    }
}

/// Updates per-target 1x and 4x liveness intervals, capture pass indices, and transient eligibility from one pass.
#[allow(clippy::too_many_arguments)]
fn record_pass_liveness(
    pass_index: usize,
    pass: &PassSpec,
    ops: &PassOps,
    targets: &[TargetSpec],
    single_intervals: &mut [Option<Interval>],
    multisample_intervals: &mut [Option<Interval>],
    capture_passes: &mut [Option<usize>],
    starts_with_keep_single: &mut [bool],
    starts_with_keep_multi: &mut [bool],
    multisample_transient: &mut [bool],
) {
    let record_reads = |reads: &[Target], single: &mut [Option<Interval>]| {
        for read in reads {
            if let Target::Texture(at) = *read {
                let index = at as usize;
                if index < single.len() {
                    Interval::extend(&mut single[index], pass_index);
                }
            }
        }
    };

    match &pass.does {
        Does::Draw { into, depth, reads } => {
            record_reads(reads, single_intervals);
            for (attachment_index, attachment) in into.iter().enumerate() {
                let Target::Texture(at) = attachment.target else {
                    continue;
                };
                let index = at as usize;
                let Some(spec) = targets.get(index) else {
                    continue;
                };
                if single_intervals[index].is_none() && attachment.load == Load::Keep {
                    starts_with_keep_single[index] = true;
                }
                Interval::extend(&mut single_intervals[index], pass_index);
                capture_passes[index] = Some(pass_index);

                if spec.samples == Samples::Four {
                    if multisample_intervals[index].is_none() && attachment.load == Load::Keep {
                        starts_with_keep_multi[index] = true;
                    }
                    Interval::extend(&mut multisample_intervals[index], pass_index);
                    let store = ops.colour_stores.get(attachment_index).copied().unwrap_or(wgpu::StoreOp::Store);
                    if attachment.load == Load::Keep || store != wgpu::StoreOp::Discard {
                        multisample_transient[index] = false;
                    }
                }
            }
            record_depth_liveness(
                pass_index,
                *depth,
                ops.depth_store,
                targets,
                single_intervals,
                multisample_intervals,
                capture_passes,
                starts_with_keep_single,
                starts_with_keep_multi,
                multisample_transient,
            );
        }
        Does::Depth { depth, reads } => {
            record_reads(reads, single_intervals);
            record_depth_liveness(
                pass_index,
                *depth,
                ops.depth_store,
                targets,
                single_intervals,
                multisample_intervals,
                capture_passes,
                starts_with_keep_single,
                starts_with_keep_multi,
                multisample_transient,
            );
        }
        Does::Effect { reads, into, .. } => {
            record_reads(reads, single_intervals);
            if let Target::Texture(at) = *into {
                let index = at as usize;
                if index < targets.len() {
                    Interval::extend(&mut single_intervals[index], pass_index);
                    capture_passes[index] = Some(pass_index);
                }
            }
        }
        Does::Compute { reads } => {
            record_reads(reads, single_intervals);
        }
    }
}

/// Updates liveness and transient eligibility for a pass's depth attachment.
#[allow(clippy::too_many_arguments)]
fn record_depth_liveness(
    pass_index: usize,
    depth: DepthUse,
    depth_store: wgpu::StoreOp,
    targets: &[TargetSpec],
    single_intervals: &mut [Option<Interval>],
    multisample_intervals: &mut [Option<Interval>],
    capture_passes: &mut [Option<usize>],
    starts_with_keep_single: &mut [bool],
    starts_with_keep_multi: &mut [bool],
    multisample_transient: &mut [bool],
) {
    let (at, is_test) = match depth {
        DepthUse::Off | DepthUse::Write(Target::End) | DepthUse::Test(Target::End) => return,
        DepthUse::Write(Target::Texture(at)) => (at, false),
        DepthUse::Test(Target::Texture(at)) => (at, true),
    };
    let index = at as usize;
    let Some(spec) = targets.get(index) else {
        return;
    };
    capture_passes[index] = Some(pass_index);
    match spec.samples {
        Samples::One => {
            if single_intervals[index].is_none() && is_test {
                starts_with_keep_single[index] = true;
            }
            Interval::extend(&mut single_intervals[index], pass_index);
        }
        Samples::Four => {
            if multisample_intervals[index].is_none() && is_test {
                starts_with_keep_multi[index] = true;
            }
            Interval::extend(&mut multisample_intervals[index], pass_index);
            if is_test || depth_store != wgpu::StoreOp::Discard {
                multisample_transient[index] = false;
            }
        }
    }
}

/// Optimal left-edge interval-graph slot allocator: assigns strictly disjoint intervals (`prev.last < next.first`)
/// of identical [`SlotSpec`] to the same physical slot while keeping pinned requests on dedicated slots.
fn allocate_slots(requests: &[Allocation]) -> (Vec<SlotSpec>, Vec<SlotIndex>) {
    let mut slots: Vec<SlotSpec> = Vec::new();
    let mut slot_last_pass: Vec<Option<usize>> = Vec::new();
    let mut assigned = vec![SlotIndex(0); requests.len()];

    let mut poolable: Vec<usize> = Vec::new();
    for (index, request) in requests.iter().enumerate() {
        if request.pinned || request.interval.is_none() {
            let slot = SlotIndex(slots.len());
            slots.push(request.spec);
            slot_last_pass.push(None);
            assigned[index] = slot;
        } else {
            poolable.push(index);
        }
    }

    poolable.sort_by_key(|&index| {
        let interval = requests[index].interval.expect("poolable request has an interval");
        (interval.first, interval.last, requests[index].target)
    });

    for index in poolable {
        let request = requests[index];
        let interval = request.interval.expect("poolable request has an interval");
        let reused = slots
            .iter()
            .zip(&slot_last_pass)
            .position(|(spec, last)| *spec == request.spec && last.is_some_and(|end| end < interval.first));
        let slot = match reused {
            Some(existing) => {
                slot_last_pass[existing] = Some(interval.last);
                SlotIndex(existing)
            }
            None => {
                let fresh = slots.len();
                slots.push(request.spec);
                slot_last_pass.push(Some(interval.last));
                SlotIndex(fresh)
            }
        };
        assigned[index] = slot;
    }

    (slots, assigned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::{Ends, Scale, Size};
    use crate::pass::PassName;
    use crate::program::ProgramId;
    use crate::texture::TextureFormat;

    fn target(kind: TargetKind, scale: Scale, samples: Samples) -> TargetSpec {
        TargetSpec { kind, size: TargetSize::Scaled(scale), samples }
    }

    fn effect_pass(id: u32, reads: Vec<Target>, into: Target) -> PassSpec {
        PassSpec {
            name: PassName::of::<crate::pass::Main>(),
            label: aethereal_data::Str::from_static("effect"),
            picking: crate::frame::PassPicking::Skipped,
            does: Does::Effect { program: ProgramId { id: u64::from(id) }, reads, into, bindings: Vec::new() },
        }
    }

    fn draw_pass(into: Vec<Attachment>, depth: DepthUse, reads: Vec<Target>) -> PassSpec {
        PassSpec {
            name: PassName::of::<crate::pass::Main>(),
            label: aethereal_data::Str::from_static("draw"),
            picking: crate::frame::PassPicking::Skipped,
            does: Does::Draw { into, depth, reads },
        }
    }

    fn compute_pass(reads: Vec<Target>) -> PassSpec {
        PassSpec {
            name: PassName::of::<crate::pass::Compute>(),
            label: aethereal_data::Str::from_static("compute"),
            picking: crate::frame::PassPicking::Skipped,
            does: Does::Compute { reads },
        }
    }

    fn frame(targets: Vec<TargetSpec>, passes: Vec<PassSpec>) -> CreateFrame {
        CreateFrame {
            ends: Ends::Texture { size: Size { width: 16, height: 16 }, format: TextureFormat::Rgba8 },
            targets,
            passes,
        }
    }

    #[test]
    fn ping_pong_chain_aliases_four_targets_into_two_slots_without_same_pass_hazard() {
        // Catches greedy aliasing either failing to reuse dead slots or aliasing two targets alive in the same pass.
        let targets = vec![target(TargetKind::Float, Scale::Full, Samples::One); 4];
        let passes = vec![
            draw_pass(vec![Attachment::clear(Target::Texture(0))], DepthUse::Off, Vec::new()),
            effect_pass(1, vec![Target::Texture(0)], Target::Texture(1)),
            effect_pass(2, vec![Target::Texture(1)], Target::Texture(2)),
            effect_pass(3, vec![Target::Texture(2)], Target::Texture(3)),
            effect_pass(4, vec![Target::Texture(3)], Target::End),
        ];

        let plan = FramePlan::of(&frame(targets, passes));

        assert_eq!(plan.slots.len(), 2, "chain of 4 same-spec targets needs only 2 ping-pong slots");
        assert_ne!(plan.targets[0].drawn_slot, plan.targets[1].drawn_slot, "pass 1 reads t0 and writes t1");
        assert_ne!(plan.targets[1].drawn_slot, plan.targets[2].drawn_slot, "pass 2 reads t1 and writes t2");
        assert_ne!(plan.targets[2].drawn_slot, plan.targets[3].drawn_slot, "pass 3 reads t2 and writes t3");
        assert_eq!(plan.targets[0].drawn_slot, plan.targets[2].drawn_slot, "t2 reuses dead t0 slot");
        assert_eq!(plan.targets[1].drawn_slot, plan.targets[3].drawn_slot, "t3 reuses dead t1 slot");
        assert!(!plan.targets[0].preserved_after_render, "t0 is overwritten by t2");
        assert!(!plan.targets[1].preserved_after_render, "t1 is overwritten by t3");
        assert!(plan.targets[2].preserved_after_render, "t2 is last writer to its slot");
        assert!(plan.targets[3].preserved_after_render, "t3 is last writer to its slot");
        assert_eq!(plan.targets[0].capture_pass, Some(0));
        assert_eq!(plan.targets[1].capture_pass, Some(1));
    }

    #[test]
    fn reads_last_pins_target_and_keeps_depth_store() {
        // Catches cross-frame compute reads (`reads_last`) being aliased with another target or having depth discarded.
        let targets = vec![
            target(TargetKind::Depth, Scale::Full, Samples::One),
            target(TargetKind::Depth, Scale::Full, Samples::One),
        ];
        let passes = vec![
            compute_pass(vec![Target::Texture(0)]),
            draw_pass(vec![Attachment::clear(Target::End)], DepthUse::Write(Target::Texture(1)), Vec::new()),
            draw_pass(vec![Attachment::keep(Target::End)], DepthUse::Write(Target::Texture(0)), Vec::new()),
        ];

        let plan = FramePlan::of(&frame(targets, passes));

        assert_eq!(plan.slots.len(), 2, "reads_last target 0 must not alias with target 1");
        assert_ne!(plan.targets[0].drawn_slot, plan.targets[1].drawn_slot);
        assert_eq!(plan.passes[1].depth_store, wgpu::StoreOp::Discard, "unread depth target 1 discards store");
        assert_eq!(plan.passes[2].depth_store, wgpu::StoreOp::Store, "reads_last depth target 0 stores across frames");
        assert!(plan.targets[0].preserved_after_render);
        assert!(!plan.targets[1].preserved_after_render);
    }

    #[test]
    fn msaa_colour_and_depth_discard_and_mark_transient_unless_kept_or_tested() {
        // Catches MSAA sample views failing to discard/transient on single-pass draws, or wrongly discarding when a
        // later pass uses `Load::Keep` or `DepthUse::Test`.
        let targets = vec![
            target(TargetKind::Float, Scale::Full, Samples::Four),
            target(TargetKind::Depth, Scale::Full, Samples::Four),
            target(TargetKind::Float, Scale::Full, Samples::Four),
            target(TargetKind::Depth, Scale::Full, Samples::Four),
        ];
        let passes = vec![
            draw_pass(vec![Attachment::clear(Target::Texture(0))], DepthUse::Write(Target::Texture(1)), Vec::new()),
            draw_pass(vec![Attachment::clear(Target::Texture(2))], DepthUse::Write(Target::Texture(3)), Vec::new()),
            draw_pass(vec![Attachment::keep(Target::Texture(2))], DepthUse::Test(Target::Texture(3)), Vec::new()),
            effect_pass(1, vec![Target::Texture(0), Target::Texture(2)], Target::End),
        ];

        let plan = FramePlan::of(&frame(targets, passes));

        assert_eq!(plan.passes[0].colour_stores, vec![wgpu::StoreOp::Discard]);
        assert_eq!(plan.passes[0].depth_store, wgpu::StoreOp::Discard);
        assert!(plan.slots[plan.targets[0].drawn_slot.0].transient, "single-pass 4x colour samples are transient");
        assert!(plan.slots[plan.targets[1].drawn_slot.0].transient, "single-pass 4x depth is transient");

        assert_eq!(plan.passes[1].colour_stores, vec![wgpu::StoreOp::Store], "pass 2 keeps target 2");
        assert_eq!(plan.passes[1].depth_store, wgpu::StoreOp::Store, "pass 2 tests target 3");
        assert_eq!(plan.passes[2].colour_stores, vec![wgpu::StoreOp::Discard], "last keep pass discards 4x samples");
        assert_eq!(plan.passes[2].depth_store, wgpu::StoreOp::Discard, "last test pass discards 4x depth");
        assert!(!plan.slots[plan.targets[2].drawn_slot.0].transient, "kept 4x colour cannot be TRANSIENT_ATTACHMENT");
        assert!(!plan.slots[plan.targets[3].drawn_slot.0].transient, "tested 4x depth cannot be TRANSIENT_ATTACHMENT");
    }

    #[test]
    fn resolved_msaa_colour_slot_aliases_with_disjoint_single_sample_colour_target() {
        // Catches failing to pool a 4x colour target's 1x resolved texture with disjoint 1x colour targets of the same
        // kind and scale, or marking the 4x sample texture incorrectly.
        let targets = vec![
            target(TargetKind::Float, Scale::Full, Samples::Four),
            target(TargetKind::Float, Scale::Full, Samples::One),
            target(TargetKind::Float, Scale::Full, Samples::One),
        ];
        let passes = vec![
            draw_pass(vec![Attachment::clear(Target::Texture(0))], DepthUse::Off, Vec::new()),
            effect_pass(1, vec![Target::Texture(0)], Target::Texture(1)),
            draw_pass(vec![Attachment::clear(Target::Texture(2))], DepthUse::Off, vec![Target::Texture(1)]),
            effect_pass(2, vec![Target::Texture(1), Target::Texture(2)], Target::End),
        ];

        let plan = FramePlan::of(&frame(targets, passes));

        assert_eq!(plan.targets[0].resolved_slot, Some(plan.targets[2].drawn_slot));
        assert_ne!(plan.targets[0].resolved_slot, Some(plan.targets[1].drawn_slot));
        assert!(!plan.targets[0].preserved_after_render, "t0 resolved slot is overwritten by t2 in pass 2");
        assert!(plan.targets[2].preserved_after_render);
        assert!(plan.slots[plan.targets[0].drawn_slot.0].transient);
    }

    #[test]
    fn multi_pass_bloom_graph_reduces_fifteen_textures_to_twelve_with_two_transient_msaa_slots() {
        // Tripwire: models the 14-target / 13-pass MSAA + bloom frame shape (15 raw textures) and verifies optimal
        // aliasing down to 12 physical slots (2 memoryless transient 4x slots + 10 1x slots).
        let targets = vec![
            target(TargetKind::Uint, Scale::Full, Samples::One),
            target(TargetKind::Depth, Scale::Full, Samples::One),
            target(TargetKind::Float, Scale::Full, Samples::Four),
            target(TargetKind::Depth, Scale::Full, Samples::Four),
            target(TargetKind::Float, Scale::Full, Samples::One),
            target(TargetKind::Float, Scale::Full, Samples::One),
            target(TargetKind::Float, Scale::Half, Samples::One),
            target(TargetKind::Float, Scale::Quarter, Samples::One),
            target(TargetKind::Float, Scale::Quarter, Samples::One),
            target(TargetKind::Float, Scale::Quarter, Samples::One),
            target(TargetKind::Float, Scale::Eighth, Samples::One),
            target(TargetKind::Float, Scale::Eighth, Samples::One),
            target(TargetKind::Float, Scale::Eighth, Samples::One),
            target(TargetKind::Float, Scale::Quarter, Samples::One),
        ];
        let passes = vec![
            draw_pass(vec![Attachment::clear(Target::Texture(0))], DepthUse::Write(Target::Texture(1)), Vec::new()),
            draw_pass(
                vec![Attachment::clear(Target::Texture(2))],
                DepthUse::Write(Target::Texture(3)),
                vec![Target::Texture(0), Target::Texture(1)],
            ),
            effect_pass(1, vec![Target::Texture(2), Target::Texture(0), Target::Texture(1)], Target::Texture(4)),
            draw_pass(
                vec![Attachment::clear(Target::Texture(5))],
                DepthUse::Test(Target::Texture(1)),
                vec![Target::Texture(4), Target::Texture(0)],
            ),
            effect_pass(2, vec![Target::Texture(4), Target::Texture(5)], Target::Texture(6)),
            effect_pass(3, vec![Target::Texture(6)], Target::Texture(7)),
            effect_pass(4, vec![Target::Texture(7)], Target::Texture(8)),
            effect_pass(5, vec![Target::Texture(4), Target::Texture(0)], Target::Texture(9)),
            effect_pass(6, vec![Target::Texture(9)], Target::Texture(10)),
            effect_pass(7, vec![Target::Texture(10)], Target::Texture(11)),
            effect_pass(8, vec![Target::Texture(11)], Target::Texture(12)),
            effect_pass(9, vec![Target::Texture(9), Target::Texture(11), Target::Texture(12)], Target::Texture(13)),
            effect_pass(
                10,
                vec![Target::Texture(4), Target::Texture(5), Target::Texture(8), Target::Texture(13)],
                Target::End,
            ),
        ];

        let plan = FramePlan::of(&frame(targets, passes));

        assert_eq!(plan.slots.len(), 12);
        assert_eq!(plan.slots.iter().filter(|slot| slot.transient).count(), 2);
        assert_eq!(plan.targets[2].resolved_slot, Some(plan.targets[5].drawn_slot));
        assert_eq!(plan.targets[7].drawn_slot, plan.targets[9].drawn_slot);
        assert_eq!(plan.targets[10].drawn_slot, plan.targets[12].drawn_slot);
        assert_eq!(plan.passes[0].depth_store, wgpu::StoreOp::Store);
        assert_eq!(plan.passes[1].colour_stores, vec![wgpu::StoreOp::Discard]);
        assert_eq!(plan.passes[1].depth_store, wgpu::StoreOp::Discard);
        assert_eq!(plan.passes[3].depth_store, wgpu::StoreOp::Discard);
    }

    #[test]
    fn depth_end_target_always_stores_and_allocates_no_intermediate_slot() {
        // Catches an `Ends::Depth` shadow frame discarding its depth end output or treating `Target::End` as an
        // intermediate slot in `create.targets`.
        let depth_pass = PassSpec {
            name: PassName::of::<crate::pass::Main>(),
            label: aethereal_data::Str::from_static("casts"),
            picking: crate::frame::PassPicking::Skipped,
            does: Does::Depth { depth: DepthUse::Write(Target::End), reads: Vec::new() },
        };
        let create = CreateFrame {
            ends: Ends::Depth { size: Size { width: 64, height: 64 }, format: crate::shape::DepthFormat::Depth32Float },
            targets: Vec::new(),
            passes: vec![depth_pass],
        };

        let plan = FramePlan::of(&create);

        assert!(plan.slots.is_empty(), "Ends::Depth frame allocates no intermediate target slots");
        assert!(plan.targets.is_empty());
        assert_eq!(plan.passes[0].depth_store, wgpu::StoreOp::Store, "depth end output must always store");
    }
}
