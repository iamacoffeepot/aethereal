//! The renderer's side of picking and GPU pixel inspection (ADR-0055): each window's pointer probes and pending
//! [`InspectPixel`](crate::inspect::InspectPixel) requests written for the GPU as a frame is drawn; each draw's call
//! numbered in the order the frame issues them, keyed by its pass, and holding the shift that moves it to its list's
//! origin; and what the GPU wrote at the probes, read back and delivered as pointer [`Picked`] stacks and universal
//! [`InspectHit`] stacks.

use crate::frame::Frame;
use crate::host::check::draw_list::{self, ActorMeta, Picks};
use crate::host::picking::{self, CALL_BYTES, MOST_CALLS, MOST_PROBES, PROBES_BYTES, ProbeMode, STACKS_BYTES};
use crate::inspect::{InspectHit, InspectHitKind};
use crate::pass::PassName;
use aethereal_data::{ActorPath, Str};
use aethereal_math::{Rect2, Vec2};
use aethereal_window::{Picked, Pinned, Probed, Reach, WindowId};

/// What every frame's picking draws with: the layout of the step's group, the buffer each draw's call is bound from,
/// at its own offset, `stride` bytes after the last, with its room, at most `most` calls, and a buffer of no probes,
/// which the step is bound to in a frame that ends on a texture or a window probed nowhere.
pub(super) struct Picker {
    layout: wgpu::BindGroupLayout,
    stride: usize,
    most: usize,
    calls: Calls,
    unprobed: wgpu::Buffer,
}

/// The buffer of the calls, with room for `room` of them.
pub(super) struct Calls {
    buffer: wgpu::Buffer,
    room: usize,
}

impl Picker {
    /// What picking draws with on `device`, room for one call, and at most as many as the device's largest buffer
    /// holds, each at an offset a `u32` counts, as a draw binds it.
    pub fn new(device: &wgpu::Device) -> Self {
        // The alignment is a few hundred bytes.
        let stride =
            usize::try_from(device.limits().min_uniform_buffer_offset_alignment).unwrap_or(256).max(CALL_BYTES);
        let largest = device.limits().max_buffer_size.min(u64::from(u32::MAX));
        // At most a `u32`'s count of bytes, which a `usize` holds on every target.
        let most = usize::try_from(largest).unwrap_or(usize::MAX) / stride;
        let calls = Calls { buffer: calls_buffer(device, stride, 1), room: 1 };
        let unprobed = probes_buffer(device);

        Self { layout: picking::layout(device), stride, most, calls, unprobed }
    }

    /// The layout of the step's group, which a pipeline binds after its own groups.
    pub const fn layout(&self) -> &wgpu::BindGroupLayout {
        &self.layout
    }

    /// The picking of a `Render` that probes `probed`, each window's probes beside its buffer: no call recorded yet
    /// but the first, which is none.
    pub fn picking(&self, probed: Vec<(Probes, &wgpu::Buffer)>) -> Picking {
        let frames = probed
            .into_iter()
            .map(|(probes, buffer)| Framed { probes, buffer: buffer.clone(), calls: Vec::new(), hits: Vec::new() })
            .collect();

        Picking {
            stride: self.stride,
            most: self.most,
            records: vec![0; self.stride],
            frames,
            at: At::Unprobed,
            past: 0,
        }
    }

    /// Binds what `picking` recorded, on `gpu`, once the walk has recorded every call of its `Render`, before any draw
    /// is recorded: the calls' buffer fitted to every record, made again, larger, when it has less, the records
    /// written into it, and the step's group of each frame probed, and of one probed nowhere, made binding it. So no
    /// draw binds an offset past the buffer.
    pub fn bound(&self, (device, queue): (&wgpu::Device, &wgpu::Queue), picking: Picking) -> Recorded {
        let Picking { records, frames, past, .. } = picking;
        let needed = records.len() / self.stride;
        let calls = if needed <= self.calls.room {
            Calls { buffer: self.calls.buffer.clone(), room: self.calls.room }
        } else {
            let room = needed.next_power_of_two().min(self.most);
            Calls { buffer: calls_buffer(device, self.stride, room), room }
        };
        queue.write_buffer(&calls.buffer, 0, &records);
        let unprobed = self.group(device, &self.unprobed, &calls.buffer);
        let frames = frames
            .into_iter()
            .map(|framed| {
                let group = self.group(device, &framed.buffer, &calls.buffer);
                (framed, group)
            })
            .collect();

        Recorded { calls, unprobed, frames, past }
    }

    /// Keeps `calls`, fitted to a `Render`'s records, for the next `Render` to fit from, once the draws that bind it
    /// are recorded.
    pub fn keep(&mut self, calls: Calls) {
        self.calls = calls;
    }

    /// The step's group binding the probes of `probes`, a window's buffer, or none, and the calls of `calls`.
    fn group(&self, device: &wgpu::Device, probes: &wgpu::Buffer, calls: &wgpu::Buffer) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: probes.as_entire_binding() },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: calls,
                        offset: 0,
                        size: wgpu::BufferSize::new(CALL_BYTES as u64),
                    }),
                },
            ],
        })
    }
}

/// A buffer of the calls, `room` of them each `stride` bytes after the last.
fn calls_buffer(device: &wgpu::Device, stride: usize, room: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: (stride * room) as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// A buffer of a window's probes, as the step reads and writes it: none, as it is made.
fn probes_buffer(device: &wgpu::Device) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: PROBES_BYTES as u64,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    })
}

/// A pending pixel inspection request queued on a window until the next rendered frame probes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct QueuedInspect {
    serial: u64,
    pixel: [u32; 2],
}

/// One deduplicated GPU inspection probe carrying every request serial sharing that pixel in this frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct InspectProbe {
    pub serials: Vec<u64>,
    pub pixel: [u32; 2],
}

/// A window's probes, as the renderer keeps them: the buffer the step reads them from and writes their stacks into,
/// where the pointer was last, the places pinned since the last frame drawn, pending pixel inspection requests, and
/// the number of the last pointer event heard.
pub(super) struct Probing {
    buffer: wgpu::Buffer,
    pointer: Pointer,
    pinned: Vec<Probe>,
    inspects: Vec<QueuedInspect>,
    through: u64,
}

/// Where a window's pointer is, as its probes say.
#[derive(Clone, Copy)]
enum Pointer {
    /// No pointer event has been heard: nothing is probed for pointer delivery.
    Unheard,
    At(Probe),
}

/// One pointer probe: the pointer event it is, by its number, and its pixel of the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Probe {
    pub at: u64,
    pub pixel: [u32; 2],
}

/// The probes of a window as one frame draws them: the pointer probe (if heard), each pinned press/release probe, and
/// each deduplicated inspection probe, together with the last pointer event number heard before it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Probes {
    pub window: WindowId,
    pub pointer: Option<Probe>,
    pub pinned: Vec<Probe>,
    pub inspects: Vec<InspectProbe>,
    pub through: u64,
}

impl Probes {
    /// Whether this frame has any pixel inspection probes active.
    pub fn has_inspects(&self) -> bool {
        !self.inspects.is_empty()
    }

    /// Number of GPU probe slots written for this frame.
    fn count(&self) -> usize {
        usize::from(self.pointer.is_some()) + self.pinned.len() + self.inspects.len()
    }

    /// Returns `(pixel, mode)` for probe index `probe`.
    fn slot(&self, probe: usize) -> Option<([u32; 2], ProbeMode)> {
        let mut cursor = probe;
        if let Some(pointer) = self.pointer {
            if cursor == 0 {
                return Some((pointer.pixel, ProbeMode::Pointer));
            }
            cursor -= 1;
        }
        if let Some(pin) = self.pinned.get(cursor) {
            return Some((pin.pixel, ProbeMode::Pointer));
        }
        cursor -= self.pinned.len();
        self.inspects.get(cursor).map(|inspect| (inspect.pixel, ProbeMode::Inspect))
    }
}

impl Probing {
    /// No probe heard, on `device`.
    pub fn new(device: &wgpu::Device) -> Self {
        Self {
            buffer: probes_buffer(device),
            pointer: Pointer::Unheard,
            pinned: Vec::new(),
            inspects: Vec::new(),
            through: 0,
        }
    }

    /// Takes in a pointer event the window heard: the pointer is there now, and a place pinned, a press's or a
    /// release's, is probed whatever it does next, as many as fit beside the pointer.
    pub fn heard(&mut self, probed: &Probed) {
        // A pixel's place is whole and not negative: `as` floors it, and saturates what is past the window.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let pixel = [probed.x as u32, probed.y as u32];
        let probe = Probe { at: probed.at, pixel };
        self.pointer = Pointer::At(probe);
        self.through = self.through.max(probed.at);
        let has_room = self.pinned.len() < MOST_PROBES - 1;
        if probed.pinned && has_room {
            self.pinned.push(probe);
        }
    }

    /// Queues one universal pixel inspection probe (`serial`, `pixel`) for the next rendered frame.
    pub fn inspect(&mut self, serial: u64, pixel: [u32; 2]) {
        self.inspects.push(QueuedInspect { serial, pixel });
    }

    /// Clears queued pixel inspection requests (for example when a window hides or closes).
    pub fn clear_inspects(&mut self) {
        self.inspects.clear();
    }

    /// Whether pinned press/release probes or pixel inspection requests are waiting to be sampled on the next frame.
    pub fn has_pending(&self) -> bool {
        !self.pinned.is_empty() || !self.inspects.is_empty()
    }

    /// The probes of `window` the next frame draws, written for the GPU on `queue`, with the places pinned and
    /// fitting inspection pixels taken: none while neither pointer nor inspection probe is pending.
    pub fn take(&mut self, queue: &wgpu::Queue, window: WindowId) -> Option<(Probes, &wgpu::Buffer)> {
        let pointer = match self.pointer {
            Pointer::Unheard => None,
            Pointer::At(probe) => Some(probe),
        };
        if pointer.is_none() && self.inspects.is_empty() {
            return None;
        }
        let mut gpu_points: Vec<([u32; 2], ProbeMode)> = Vec::new();
        if let Some(pointer) = pointer {
            gpu_points.push((pointer.pixel, ProbeMode::Pointer));
        }
        // Leave at least one slot for inspection probes when any are pending and pinned fills the buffer.
        let pinned_budget = if self.inspects.is_empty() {
            MOST_PROBES.saturating_sub(gpu_points.len())
        } else {
            MOST_PROBES.saturating_sub(gpu_points.len() + 1)
        };
        let take_pinned = self.pinned.len().min(pinned_budget);
        let pinned: Vec<Probe> = self.pinned.drain(..take_pinned).collect();
        for pin in &pinned {
            gpu_points.push((pin.pixel, ProbeMode::Pointer));
        }

        let mut inspects: Vec<InspectProbe> = Vec::new();
        let mut remaining: Vec<QueuedInspect> = Vec::new();
        for queued in self.inspects.drain(..) {
            if let Some(existing) = inspects.iter_mut().find(|probe| probe.pixel == queued.pixel) {
                existing.serials.push(queued.serial);
            } else if gpu_points.len() < MOST_PROBES {
                gpu_points.push((queued.pixel, ProbeMode::Inspect));
                inspects.push(InspectProbe { serials: vec![queued.serial], pixel: queued.pixel });
            } else {
                remaining.push(queued);
            }
        }
        self.inspects = remaining;

        queue.write_buffer(&self.buffer, 0, &picking::probes_bytes(&gpu_points));

        Some((Probes { window, pointer, pinned, inspects, through: self.through }, &self.buffer))
    }
}

/// What a `Render`'s walk records for picking, before any draw is recorded: each call's record, `stride` bytes after
/// the last, the first no call, at most `most` of them; each frame of a window it probes; which of them the calls now
/// recorded are in; and how many draws were refused, past the most.
pub(super) struct Picking {
    stride: usize,
    most: usize,
    records: Vec<u8>,
    frames: Vec<Framed>,
    at: At,
    past: usize,
}

/// A draw refused its call, past the most calls a `Render`'s buffer holds: not drawn, rather than drawn where its list
/// is not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PastRoom;

/// The frame the draws now recorded are in: one probed nowhere, or the frame at its place among those probed.
#[derive(Clone, Copy)]
enum At {
    Unprobed,
    Probed(usize),
}

/// A draw pass of a frame as picking keys what it draws and its calls place it.
#[derive(Clone)]
pub(super) struct InPass {
    pub at: u32,
    pub pass: PassName,
    pub pass_label: Str,
    pub picked: bool,
    pub tests_depth: bool,
    pub scale: [f32; 2],
    pub size: [u32; 2],
    pub per_pixel: [f32; 2],
}

impl InPass {
    /// The shift in clip space that moves a draw of the pass to `origin`, in the window's pixels.
    fn shift(&self, origin: Vec2) -> [f32; 2] {
        [origin.x * self.per_pixel[0], origin.y * self.per_pixel[1]]
    }
}

/// Metadata recorded for each numbered call in a probed window frame.
pub(super) struct PickedCall {
    reach: Option<Reach>,
    inspect: Option<InspectHit>,
}

/// A window's main frame as a `Render` picks it: its probes and their buffer, each numbered call's reach and optional
/// inspection hit, and each CPU hit rect alongside its key and interactivity.
pub(super) struct Framed {
    probes: Probes,
    buffer: wgpu::Buffer,
    calls: Vec<PickedCall>,
    hits: Vec<(u32, Rect2, bool)>,
}

/// What a `Render`'s walk recorded for picking, bound for its draws.
pub(super) struct Recorded {
    calls: Calls,
    unprobed: wgpu::BindGroup,
    frames: Vec<(Framed, wgpu::BindGroup)>,
    past: usize,
}

impl Recorded {
    /// The step's group the draws of `frame` bind: a window's main frame's it probes, or that of one probed nowhere.
    pub fn group(&self, frame: Frame) -> &wgpu::BindGroup {
        let probed = match frame {
            Frame::Main(window) => self.frames.iter().find(|(framed, _)| framed.probes.window == window),
            Frame::Texture(_) | Frame::Compute(_) => None,
        };

        probed.map_or(&self.unprobed, |(_, group)| group)
    }

    /// How many draws were refused, past the most calls a buffer holds, and not drawn.
    pub const fn past(&self) -> usize {
        self.past
    }

    /// The calls' buffer, for the picker to keep, and each frame probed, with what it picked.
    pub fn finish(self) -> (Calls, Vec<Framed>) {
        (self.calls, self.frames.into_iter().map(|(framed, _)| framed).collect())
    }
}

/// Identity of the draw-list entry being issued, used only when universal pixel inspection is active on the frame.
#[derive(Clone, Copy)]
pub(super) struct EntrySource<'a> {
    pub meta: Option<&'a ActorMeta>,
    pub entry: u32,
    pub actor_origin: Vec2,
}

impl Picking {
    /// Records the calls from now as `frame`'s: a window's main frame it probes, or one probed nowhere.
    pub fn enter(&mut self, frame: Frame) {
        let probed = match frame {
            Frame::Main(window) => self.frames.iter().position(|framed| framed.probes.window == window),
            Frame::Texture(_) | Frame::Compute(_) => None,
        };
        self.at = probed.map_or(At::Unprobed, At::Probed);
    }

    /// The offset of the next draw's call, which reaches what `picks` says, drawn in `pass` with its list's origin at
    /// `origin`, in the window's pixels. When `pass.picked` is false (e.g. an auxiliary FX pass marked
    /// `PassPicking::Skipped`), the call gets key `0` (skipped by picking) while still receiving its vertex `shift`.
    pub fn call(
        &mut self,
        picks: &Picks,
        source: EntrySource<'_>,
        origin: Vec2,
        pass: &InPass,
    ) -> Result<u32, PastRoom> {
        let key = self.number(picks, source, origin, pass, InspectHitKind::Draw);
        let shift = pass.shift(origin);
        let unmoved = shift == [0.0, 0.0];
        let plain = key == 0 && unmoved;
        if plain {
            return Ok(0);
        }
        let slot = self.records.len() / self.stride;
        let has_room = slot < self.most;
        // Below the most, every record starts at an offset a `u32` counts.
        let offset = u32::try_from(slot * self.stride);
        let (true, Ok(offset)) = (has_room, offset) else {
            self.past += 1;
            return Err(PastRoom);
        };
        let ignores_pointer = matches!(picks, Picks::Ignores);
        let mut record = picking::call_bytes(key, pass.tests_depth, ignores_pointer, pass.scale, shift).to_vec();
        record.resize(self.stride, 0);
        self.records.extend(record);

        Ok(offset)
    }

    /// The key of the next call: `0` when the frame is unprobed, the pass is unpicked, the call is past `MOST_CALLS`,
    /// or the draw ignores the pointer while no inspection probes are active on this frame.
    fn number(
        &mut self,
        picks: &Picks,
        source: EntrySource<'_>,
        origin: Vec2,
        pass: &InPass,
        kind: InspectHitKind,
    ) -> u32 {
        if !pass.picked {
            return 0;
        }
        let At::Probed(at) = self.at else {
            return 0;
        };
        let framed = &mut self.frames[at];
        let inspecting = framed.probes.has_inspects();
        let reach = match picks {
            Picks::Reaches(reaching) => Some(reaching.at(origin)),
            Picks::Ignores => None,
        };
        if reach.is_none() && !inspecting {
            return 0;
        }
        let inspect = inspecting.then(|| {
            let (actor, describer) = source
                .meta
                .map_or_else(|| (ActorPath::new("aether.unknown"), None), |meta| (meta.path.clone(), meta.describer));
            InspectHit {
                actor,
                describer,
                entry: source.entry,
                pass: pass.pass,
                pass_label: pass.pass_label.clone(),
                origin: source.actor_origin,
                kind,
                interactive: reach.is_some(),
            }
        });
        framed.numbered(PickedCall { reach, inspect }).map_or(0, |call| picking::key(pass.at, call))
    }

    /// Takes in a hit, which reaches what `picks` says within `rect`, in the window's pixels, its list's origin at
    /// `origin`, numbered as the next call, in `pass`: keyed at the farthest, as it has no depth.
    pub fn hit(&mut self, rect: Rect2, picks: &Picks, source: EntrySource<'_>, origin: Vec2, pass: &InPass) {
        if !pass.picked {
            return;
        }
        let key = self.number(picks, source, origin, pass, InspectHitKind::Hit);
        if key == 0 {
            return;
        }
        let At::Probed(at) = self.at else {
            return;
        };
        let interactive = matches!(picks, Picks::Reaches(_));
        self.frames[at].hits.push((key, rect, interactive));
    }
}

impl Framed {
    /// Numbers the next call: none past the calls a frame numbers.
    fn numbered(&mut self, call: PickedCall) -> Option<u32> {
        if self.calls.len() >= MOST_CALLS {
            return None;
        }
        self.calls.push(call);

        // At most `MOST_CALLS`.
        u32::try_from(self.calls.len()).ok()
    }

    /// Copies its stacks, as the GPU left them, on `encoder` into a buffer to read back once it is mapped.
    pub fn copied(self, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder) -> Stacks {
        let read = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: STACKS_BYTES as u64,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        encoder.copy_buffer_to_buffer(&self.buffer, 0, &read, 0, STACKS_BYTES as u64);

        Stacks { buffer: read, probes: self.probes, calls: self.calls, hits: self.hits }
    }
}

/// Decoded results of a probed frame: pointer cascade stacks (when pointer was probed) and per-request inspection hits.
pub(super) struct ResolvedPicks {
    pub pointer: Option<(WindowId, Picked)>,
    pub inspects: Vec<(u64, Vec<InspectHit>)>,
}

/// A frame's stacks, copied into `buffer` to read back, with its probes, each call's data, and each hit rect.
pub(super) struct Stacks {
    pub buffer: wgpu::Buffer,
    probes: Probes,
    calls: Vec<PickedCall>,
    hits: Vec<(u32, Rect2, bool)>,
}

impl Stacks {
    /// Every inspection request serial carried in this readback (used to answer `Unshown` if mapping fails).
    pub fn inspect_serials(&self) -> impl Iterator<Item = u64> + '_ {
        self.probes.inspects.iter().flat_map(|probe| probe.serials.iter().copied())
    }

    /// Decodes pointer cascade stacks (compatible with existing tests) when a pointer probe was present.
    #[cfg(test)]
    pub fn picked(&self, bytes: &[u8]) -> (WindowId, Picked) {
        let resolved = self.resolve(bytes);
        resolved.pointer.unwrap_or_else(|| {
            (self.probes.window, Picked { through: self.probes.through, pointer: Vec::new(), pinned: Vec::new() })
        })
    }

    /// Decodes both pointer cascade stacks and universal pixel inspection stacks from the GPU readback `bytes`.
    pub fn resolve(&self, bytes: &[u8]) -> ResolvedPicks {
        let hits = |probe: usize| {
            let Some((pixel, mode)) = self.probes.slot(probe) else {
                return Vec::new();
            };
            self.hits
                .iter()
                .filter(|(_, rect, interactive)| {
                    (mode == ProbeMode::Inspect || *interactive) && draw_list::holds(*rect, pixel)
                })
                .map(|(key, _, _)| *key)
                .collect()
        };
        let mut stacks = picking::stacks(bytes, self.probes.count(), hits).into_iter();

        let reaches = |calls: Vec<u32>| -> Vec<Reach> {
            calls.into_iter().filter_map(|call| self.calls.get(call.checked_sub(1)? as usize)?.reach.clone()).collect()
        };
        let pointer = if self.probes.pointer.is_some() {
            let ptr_stack = stacks.next().map(reaches).unwrap_or_default();
            let mut pinned = Vec::with_capacity(self.probes.pinned.len());
            for place in &self.probes.pinned {
                let stack = stacks.next().map(reaches).unwrap_or_default();
                pinned.push(Pinned { at: place.at, stack });
            }
            Some((self.probes.window, Picked { through: self.probes.through, pointer: ptr_stack, pinned }))
        } else {
            for _ in &self.probes.pinned {
                let _ = stacks.next();
            }
            None
        };

        let mut inspects = Vec::new();
        for probe in &self.probes.inspects {
            let call_ids = stacks.next().unwrap_or_default();
            let resolved_hits: Vec<InspectHit> = call_ids
                .into_iter()
                .filter_map(|call| self.calls.get(call.checked_sub(1)? as usize)?.inspect.clone())
                .collect();
            for serial in &probe.serials {
                inspects.push((*serial, resolved_hits.clone()));
            }
        }

        ResolvedPicks { pointer, inspects }
    }
}
