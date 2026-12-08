//! GPU readback and frame-timing requests, buffer copies, and mapped-buffer delivery.

use super::frames::{Last, Shown};
use super::picking::Stacks;
use super::{Kept, Renderer};
use crate::dispatch::DispatchRan;
use crate::frame::TargetKind;
use crate::host::check::readback::{self, Copied, Order};
use crate::mapping::{Mapped, Mapping};
use crate::readback::{
    Pixels, ReadBack, ReadFrameTarget, ReadRefused, ReadStorage, Readable, Region, StorageContents, TargetPixels,
};

use crate::host::check::stats::{self, Ran};
use crate::host::check::timing;
use crate::mark::Marked;
use crate::stats::GpuTimes;
use crate::text::{GlyphAtlasMade, TextMade};
use crate::texture::TextureFormat;
use crate::timing::{TimeFrame, Timed, TimingRefused};
use aethereal_actor::{Due, Fault, Held, Level, ProtocolRef, Reply, Time, Turn, path};
use aethereal_data::{ActorId, Bound};
use aethereal_window::{Window, WindowId};
use core::mem;

/// The reads, timings, texts, marks, and dispatches the renderer owes: those of the next frame, each read under the
/// window it reads, those copied and waiting on their buffer's map, each under the read the buffer is kept by: pixels,
/// storage's bytes, and timings; each new text whose glyphs are still to come, under its id; each mark whose field is
/// being made; and the maker to tell of each dispatch that runs once and has not, under its id.
/// Whether an owed frame read must be satisfied on the very next `Render` cycle or waits across undrawn cycles until
/// drawn or its ADR-0041 deadline expires.
#[derive(Bound, Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FrameWait {
    /// Refused `Unshown` on the first `Render` cycle that does not draw this window.
    ThisCycle,
    /// Buffered across undrawn cycles until the window draws, is hidden/closed, or `held.due()` passes.
    UntilDrawn,
}

/// A frame readback held by the renderer until a window draws or is refused.
#[derive(Bound)]
pub(super) struct OwedFrame {
    pub(super) held: Held<Pixels>,
    pub(super) wait: FrameWait,
}

/// Whether `held`'s ADR-0041 deadline has already passed at `now`.
pub(super) fn is_expired(held: &Held<Pixels>, now: Time) -> bool {
    matches!(held.due(), Due::Before(at) if at <= now)
}

/// Settles owed frame reads for windows that did not draw in a `Render` cycle at `now`: drops already-expired reads,
/// keeps unexpired `UntilDrawn` reads buffered for a later cycle, and returns `ThisCycle` reads to refuse `Unshown`.
pub(super) fn settle_undrawn_frames(owed: &mut Vec<(WindowId, OwedFrame)>, now: Time) -> Vec<Held<Pixels>> {
    let mut refused = Vec::new();
    let mut kept = Vec::new();
    for (window, entry) in mem::take(owed) {
        if is_expired(&entry.held, now) {
            continue;
        }
        match entry.wait {
            FrameWait::ThisCycle => refused.push(entry.held),
            FrameWait::UntilDrawn => kept.push((window, entry)),
        }
    }
    *owed = kept;

    refused
}

/// Takes every unexpired owed frame read for `window` at `now`, dropping any whose ADR-0041 deadline has passed.
pub(super) fn take_live_frames(
    owed: &mut Vec<(WindowId, OwedFrame)>,
    window: WindowId,
    now: Time,
) -> Vec<Held<Pixels>> {
    owed_by(owed, window)
        .into_iter()
        .filter_map(|entry| (!is_expired(&entry.held, now)).then_some(entry.held))
        .collect()
}

#[derive(Bound)]
pub(super) struct Owed {
    pub(super) texts: Vec<(u64, Held<TextMade>)>,
    /// Each mark whose field is being made, by the number its ask was given, with the actor that asked for it.
    pub(super) marks: Vec<(u64, ActorId, Held<Marked>)>,
    /// Each standalone glyph atlas whose glyphs are being generated off-turn, by serial and maker.
    pub(super) atlases: Vec<(u64, ActorId, Held<GlyphAtlasMade>)>,
    pub(super) frames: Vec<(WindowId, OwedFrame)>,
    pub(super) timings: Vec<Held<Timed>>,
    pub(super) reading: Vec<(u64, Held<Pixels>)>,
    pub(super) targets: Vec<(u64, Held<TargetPixels>)>,
    pub(super) storing: Vec<(u64, Held<StorageContents>)>,
    pub(super) timing: Vec<(u64, Held<Timed>)>,
    pub(super) dispatches: Vec<(u64, ProtocolRef<(DispatchRan,)>)>,
}

/// A buffer the GPU copied into, waiting for the chassis to map it, and how its bytes are read once mapped.
pub(super) enum Reading {
    /// Pixels, copied so, of `format`, their channels in `order`.
    Pixels { buffer: wgpu::Buffer, copied: Copied, format: TextureFormat, order: Order },
    /// A region of a frame's target, laid out as `kind` holds it, lying `within` what was copied so.
    Target { buffer: wgpu::Buffer, copied: Copied, within: Region, region: Region, kind: TargetKind },
    /// Storage's bytes, copied whole.
    Bytes { buffer: wgpu::Buffer },
    /// A frame's timestamps, the first `bytes` bytes of `buffer`, each tick `period` nanoseconds, and whether they are
    /// named for subscribers.
    Stamps { buffer: wgpu::Buffer, bytes: usize, period: f32, named: Named },
    /// A window's stacks at its probes, as a frame drew them (ADR-0055).
    Picks(Stacks),
}

/// Whose a frame's timestamps are: only those who asked [`TimeFrame`], or also the subscribers of [`GpuTimes`], told
/// them each beside its frame and its pass's name, of the cycle at `elapsed_nanos` (ADR-0053).
pub(super) enum Named {
    Unnamed,
    Named { elapsed_nanos: u64, passes: Vec<Ran> },
}

/// How one `Render` is timed: untimed, timed with no passes to record, or timed across `passes` passes.
pub(super) enum FrameTiming {
    Untimed,
    Empty,
    Timed { passes: u32, named: Named },
}

impl FrameTiming {
    pub(super) const fn passes(&self) -> Option<u32> {
        match self {
            Self::Timed { passes, .. } => Some(*passes),
            Self::Untimed | Self::Empty => None,
        }
    }
}

impl Renderer {
    pub(super) fn handle_read_back(
        &mut self,
        read: ReadBack,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Pixels>, Fault> {
        let now = turn.now();
        let gpu = turn.open(&mut self.state.gpu)?;
        let (device, queue) = (gpu.device().clone(), gpu.queue().clone());
        let kept = turn.open(&mut self.state.kept)?;
        let texture = match read.of {
            Readable::Texture(texture) => texture,
            Readable::Frame(window) | Readable::NextFrame(window) => {
                self.state.owed.frames.retain(|(_, entry)| !is_expired(&entry.held, now));
                let wait = match read.of {
                    Readable::Frame(_) => FrameWait::ThisCycle,
                    Readable::NextFrame(_) => FrameWait::UntilDrawn,
                    Readable::Texture(_) | Readable::Last(_) => unreachable!(),
                };
                match kept.windowed(window) {
                    None => return Ok(Reply::Now(Pixels::Refused(ReadRefused::Window))),
                    Some(windowed) if windowed.shown == Shown::Hidden => {
                        return Ok(Reply::Now(Pixels::Refused(ReadRefused::Unshown)));
                    }
                    Some(_) => {
                        let (held, later) = turn.hold();
                        self.state.owed.frames.push((window, OwedFrame { held, wait }));
                        return Ok(Reply::Later(later));
                    }
                }
            }
            Readable::Last(window) => {
                let last = match kept.windowed(window).map(|windowed| &windowed.last) {
                    None => Err(ReadRefused::Window),
                    Some(Last::Undrawn) => Err(ReadRefused::Undrawn),
                    Some(Last::Kept(last)) => Ok(last.clone()),
                };
                let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
                let reading = match last.and_then(|last| copy_frame(&device, &mut encoder, &last)) {
                    Ok(reading) => reading,
                    Err(why) => return Ok(Reply::Now(Pixels::Refused(why))),
                };
                queue.submit([encoder.finish()]);
                let (read, mapping) = kept.reading(reading);
                let (held, later) = turn.hold();
                self.state.owed.reading.push((read, held));
                turn.open(&mut self.state.mapping)?.push(mapping);
                return Ok(Reply::Later(later));
            }
        };
        let Some((made, format)) = kept.textures.get(texture.id).map(|kept| (kept.made.clone(), kept.format)) else {
            return Ok(Reply::Now(Pixels::Refused(ReadRefused::Texture)));
        };

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        let reading = copy_texture(&device, &mut encoder, &made, format, Order::Kept);
        queue.submit([encoder.finish()]);
        let (read, mapping) = kept.reading(reading);
        let (held, later) = turn.hold();
        self.state.owed.reading.push((read, held));
        turn.open(&mut self.state.mapping)?.push(mapping);

        Ok(Reply::Later(later))
    }

    /// Copies the region asked of the frame's target now, as the last `Render` left it, and answers it once the chassis
    /// has mapped the copy (ADR-0048).
    pub(super) fn handle_read_frame_target(
        &mut self,
        read: ReadFrameTarget,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<TargetPixels>, Fault> {
        let gpu = turn.open(&mut self.state.gpu)?;
        let (device, queue) = (gpu.device().clone(), gpu.queue().clone());
        let kept = turn.open(&mut self.state.kept)?;
        let ReadFrameTarget { frame, target, region } = read;
        let refused = kept.copyable(frame, target, region);
        let (kind, region, texture) = match refused {
            Ok(copied) => copied,
            Err(why) => return Ok(Reply::Now(TargetPixels::Refused(why))),
        };

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        let reading = copy_region(&device, &mut encoder, &texture, region, kind);
        queue.submit([encoder.finish()]);
        let (read, mapping) = kept.reading(reading);
        let (held, later) = turn.hold();
        self.state.owed.targets.push((read, held));
        turn.open(&mut self.state.mapping)?.push(mapping);

        Ok(Reply::Later(later))
    }

    pub(super) fn handle_read_storage(
        &mut self,
        read: ReadStorage,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<StorageContents>, Fault> {
        let gpu = turn.open(&mut self.state.gpu)?;
        let (device, queue) = (gpu.device().clone(), gpu.queue().clone());
        let kept = turn.open(&mut self.state.kept)?;
        let Some((stored, size)) = kept.storage.get(read.storage.id).map(|kept| (kept.buffer.clone(), kept.size))
        else {
            return Ok(Reply::Now(StorageContents::Refused(ReadRefused::Storage)));
        };

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        let reading = copy_storage(&device, &mut encoder, &stored, size);
        queue.submit([encoder.finish()]);
        let (read, mapping) = kept.reading(reading);
        let (held, later) = turn.hold();
        self.state.owed.storing.push((read, held));
        turn.open(&mut self.state.mapping)?.push(mapping);

        Ok(Reply::Later(later))
    }

    pub(super) fn handle_time_frame(&mut self, _: TimeFrame, turn: &mut Turn<'_, Self>) -> Result<Reply<Timed>, Fault> {
        let features = turn.open(&mut self.state.gpu)?.device().features();
        if !features.contains(wgpu::Features::TIMESTAMP_QUERY) {
            return Ok(Reply::Now(Timed::Refused(TimingRefused::Unsupported)));
        }
        // Timed when the next frame is drawn.
        let (held, later) = turn.hold();
        self.state.owed.timings.push(held);

        Ok(Reply::Later(later))
    }

    pub(super) fn handle_mapped(&mut self, mapped: Mapped, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        // What the source brings comes from this actor to itself; a buffer is read only once the chassis says it is
        // mapped, as reading one that is not stops the program.
        let brought = turn.sender().id() == turn.me().id();
        if !brought {
            turn.log(Level::Warn, format_args!("{mapped:?} was not read: only the chassis says what it mapped"));
            return Ok(());
        }
        let (read, ready) = match mapped {
            Mapped::Ready { read } => (read, true),
            Mapped::Failed { read } => (read, false),
        };
        let kept = turn.open(&mut self.state.kept)?;
        let Some(reading) = kept.reads.remove(&read) else {
            turn.log(Level::Warn, format_args!("{mapped:?} was not read: no such read"));
            return Ok(());
        };

        match reading {
            Reading::Pixels { buffer, copied, format, order } => {
                let pixels = ready.then(|| mapped_bytes(&buffer, |bytes| copied.unpad(bytes, order))).flatten();
                let answer = match pixels.map(|pixels| turn.put(pixels)) {
                    Some(Ok(pixels)) => Pixels::Read { width: copied.width, height: copied.height, format, pixels },
                    Some(Err(_)) => Pixels::Refused(ReadRefused::Unstored),
                    None => Pixels::Refused(ReadRefused::Unmapped),
                };
                for held in owed_by(&mut self.state.owed.reading, read) {
                    turn.answer(held, &answer)?;
                }
            }
            Reading::Target { buffer, copied, within, region, kind } => {
                let pixels = ready.then(|| mapped_bytes(&buffer, |bytes| copied.cut(bytes, within))).flatten();
                let answer = match pixels.map(|pixels| turn.put(pixels)) {
                    Some(Ok(pixels)) => TargetPixels::Read { region, kind, pixels },
                    Some(Err(_)) => TargetPixels::Refused(ReadRefused::Unstored),
                    None => TargetPixels::Refused(ReadRefused::Unmapped),
                };
                for held in owed_by(&mut self.state.owed.targets, read) {
                    turn.answer(held, &answer)?;
                }
            }
            Reading::Bytes { buffer } => {
                let bytes = ready.then(|| mapped_bytes(&buffer, <[u8]>::to_vec)).flatten();
                let answer = match bytes.map(|bytes| turn.put(bytes)) {
                    Some(Ok(bytes)) => StorageContents::Read { bytes },
                    Some(Err(_)) => StorageContents::Refused(ReadRefused::Unstored),
                    None => StorageContents::Refused(ReadRefused::Unmapped),
                };
                for held in owed_by(&mut self.state.owed.storing, read) {
                    turn.answer(held, &answer)?;
                }
            }
            Reading::Stamps { buffer, bytes, period, named } => {
                let passes = ready
                    .then(|| {
                        mapped_bytes(&buffer, |mapped| mapped.get(..bytes).map(|slice| timing::passes(slice, period)))
                    })
                    .flatten()
                    .flatten();
                if passes.is_some() {
                    turn.open(&mut self.state.kept)?.stamps.give_back(buffer);
                }
                if let (Some(nanos), Named::Named { elapsed_nanos, passes: names }) = (&passes, named) {
                    let times = GpuTimes::Took { elapsed_nanos, passes: stats::named(names, nanos) };
                    turn.to(&self.state.timed).send(&times)?;
                }
                let answer = passes.map_or(Timed::Refused(TimingRefused::Unmapped), |passes| Timed::Took { passes });
                for held in owed_by(&mut self.state.owed.timing, read) {
                    turn.answer(held, &answer)?;
                }
            }
            // A frame's stacks that fail to map are not sent: the next frame's carry the events they would have.
            Reading::Picks(stacks) => {
                let picked = ready.then(|| mapped_bytes(&stacks.buffer, |bytes| stacks.picked(bytes))).flatten();
                if let Some((window, picked)) = picked {
                    turn.to(path::<Window>(window)).send(&picked)?;
                }
            }
        }

        Ok(())
    }
}

/// What `read`, a read, a window, or a dispatch, owes of `owed`, taken from it.
pub(super) fn owed_by<K: Copy + PartialEq, T>(owed: &mut Vec<(K, T)>, read: K) -> Vec<T> {
    owed.extract_if(.., |(owing, _)| *owing == read).map(|(_, owing)| owing).collect()
}

/// What `read` makes of the bytes of `buffer`, which the chassis has mapped, before it is unmapped: none when the GPU
/// will not show them.
pub(super) fn mapped_bytes<T>(buffer: &wgpu::Buffer, read: impl FnOnce(&[u8]) -> T) -> Option<T> {
    let made = buffer.get_mapped_range(..).ok().map(|view| read(&view));
    buffer.unmap();

    made
}

impl Kept {
    /// Keeps `reading` under a new read, until the chassis says its buffer is mapped, and answers the read with the
    /// ask for the chassis to map it.
    pub(super) fn reading(&mut self, reading: Reading) -> (u64, Mapping) {
        let read = self.ids.next();
        let mapping = Mapping::new(read, reading.buffer().clone());
        self.reads.insert(read, reading);

        (read, mapping)
    }
}

impl Reading {
    /// The buffer the GPU copies into, which the chassis maps.
    pub(super) const fn buffer(&self) -> &wgpu::Buffer {
        match self {
            Self::Pixels { buffer, .. }
            | Self::Target { buffer, .. }
            | Self::Bytes { buffer }
            | Self::Stamps { buffer, .. }
            | Self::Picks(Stacks { buffer, .. }) => buffer,
        }
    }
}

/// The copy of the frame `texture` into a buffer, recorded on `encoder`, to read back once it is mapped: refused
/// for a canvas that cannot be copied from, or of a format no answer is laid out in.
pub(super) fn copy_frame(
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    texture: &wgpu::Texture,
) -> Result<Reading, ReadRefused> {
    let copyable = texture.usage().contains(wgpu::TextureUsages::COPY_SRC);
    if !copyable {
        return Err(ReadRefused::Uncopied);
    }
    let (format, order) = readback::frame_format(texture.format()).ok_or(ReadRefused::Format)?;

    Ok(copy_texture(device, encoder, texture, format, order))
}

/// The copy of `texture`, of `format`, its channels in `order`, into a buffer the chassis can map, recorded on
/// `encoder`: each row padded to the 256 bytes WebGPU copies rows on.
pub(super) fn copy_texture(
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    texture: &wgpu::Texture,
    format: TextureFormat,
    order: Order,
) -> Reading {
    let copied = Copied::new(texture.width(), texture.height(), format.bytes());
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: copied.bytes(),
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let layout =
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(copied.row), rows_per_image: Some(copied.height) };
    let size = wgpu::Extent3d { width: copied.width, height: copied.height, depth_or_array_layers: 1 };
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo { buffer: &buffer, layout },
        size,
    );

    Reading::Pixels { buffer, copied, format, order }
}

/// The copy of `region` of `texture`, a frame's target holding what `kind` says, into a buffer the chassis can map,
/// recorded on `encoder`, with where the region lies in what was copied. WebGPU copies only the whole of a depth
/// texture, so of depth the whole is copied, its depth alone, and the region cut from it once mapped; of any other,
/// the region alone.
pub(super) fn copy_region(
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    texture: &wgpu::Texture,
    region: Region,
    kind: TargetKind,
) -> Reading {
    let (copy, within) = match kind {
        TargetKind::Depth => {
            let whole = Region { x: 0, y: 0, width: texture.width(), height: texture.height() };
            (whole, region)
        }
        TargetKind::Float | TargetKind::Uint => (region, Region { x: 0, y: 0, ..region }),
    };
    let copied = Copied::new(copy.width, copy.height, readback::target_bytes(kind));
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: copied.bytes(),
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let layout =
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(copied.row), rows_per_image: Some(copied.height) };
    let aspect = match kind {
        TargetKind::Depth => wgpu::TextureAspect::DepthOnly,
        TargetKind::Float | TargetKind::Uint => wgpu::TextureAspect::All,
    };
    let origin = wgpu::Origin3d { x: copy.x, y: copy.y, z: 0 };
    let size = wgpu::Extent3d { width: copy.width, height: copy.height, depth_or_array_layers: 1 };
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo { texture, mip_level: 0, origin, aspect },
        wgpu::TexelCopyBufferInfo { buffer: &buffer, layout },
        size,
    );

    Reading::Target { buffer, copied, within, region, kind }
}

/// The copy of `storage`, of `size` bytes, into a buffer the chassis can map, recorded on `encoder`.
pub(super) fn copy_storage(
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    storage: &wgpu::Buffer,
    size: u64,
) -> Reading {
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    encoder.copy_buffer_to_buffer(storage, 0, &buffer, 0, size);

    Reading::Bytes { buffer }
}
