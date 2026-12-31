# ADR-0025: Frames

- **Status:** Accepted
- **Date:** 2026-10-21

## Context

The render root draws every placement in one pass onto the canvas at each `Render` (ADR-0023). That pass is all a frame is: nothing drawn can be read, by a later draw or by a program, and the order between placements is the render root's.

A frame that does more is several passes. A pass draws into images fixed when it begins, and its draws run in the order they are recorded. Its images are finished when it ends, and only then can a later pass read them as textures; a pass never reads an image it writes. So:

- **Order across what different actors draw** is the order of passes: everything a pass draws is under everything a later pass draws.
- **Depth one pass writes** can be tested by a later pass, or read by it as a texture: a surface drawn first that later draws are clipped to.
- **A blend no fixed blend gives** is a pass that reads the finished image as a texture and writes what its program computes: multiplying through paper, darkening at edges, any post-processing.

What engines have learned about such frames:

- **What is costly is the pipeline, not the frame.** A program compiles in milliseconds or more and stalls the frame that waits for it, so engines make them at load and keep them (ADR-0021). A frame's passes are a list and some textures. Its shape changes rarely, at load, at a change of settings, at a change of mode; what changes every frame is the data the passes read.
- **The large render graphs rebuild the frame every frame and compile it** (Frostbite's FrameGraph, Unreal's RDG), mostly to place the barriers between passes, schedule queues, and alias memory. WebGPU places its own barriers and has one queue.
- **Passes cost little.** The earlier engine measured about 35 µs a pass, and a fullscreen pass at 1280×720 about 0.3 ms.
- **Many lights do not need a pass each.** Lights are read from a buffer in one pass, and shadows drawn into tiles of one depth texture in one pass, each light's draws in its own viewport.
- **Order taken from where actors stand is hard to follow.** The earlier engine painted each frame's draws in the order of their senders' places in its tree of actors. Where something drew depended on where its actor was made and when, and the renderer and the tree of actors, which need nothing of each other, each had to know the other.

## Decision

**A frame is an ordered list of passes over the textures it draws into, made once, checked whole, and run at every `Render` until its maker pauses it.** It is made by asking the render root, as everything drawn is (ADR-0021), and owned by its maker.

```rust
CreateFrame { ends: Ends, targets: Vec<TargetSpec>, passes: Vec<PassSpec> }   -> Made<FrameId> | Refused
enum Ends { Window(WindowId), Texture { size: Size, format: TextureFormat }, Depth { size: Size, format: DepthFormat }, Follows { .. }, Compute }   // window, colour texture, depth texture, window-following texture, or compute-only (ADR-0026)
struct Size { width: u32, height: u32 }         // the texture's, each side at most the GPU's longest
enum TextureFormat { Rgba8, Rgba8Srgb, R8, Rgba16Float }   // ADR-0021's, each one a pass draws into and a program filters
struct TargetSpec { kind: TargetKind, size: TargetSize, samples: Samples }
enum TargetSize { Scaled(Scale), Fixed(Size) }  // scaled from the end, or explicit viewport-independent pixels
enum TargetKind { Float, Rgba8, Uint, Depth, Depth16 } // Rgba16Float, Rgba8Unorm, R32Uint, Depth32Float, Depth16Unorm
enum Scale { Full, Half, Quarter, Eighth }      // each side the end's divided by 1, 2, 4, or 8, rounded up
enum Samples { One, Four }                      // samples a pixel, as WebGPU multisamples

struct PassSpec { name: PassName, does: Does }   // a type's id, as a kind's is (ADR-0006)
struct Attachment { target: Target, load: Load } // one colour target and how the pass loads it
enum Does {
    Draw   { into: Vec<Attachment>, depth: DepthUse, reads: Vec<Target> },  // 1..=4 colour attachments (MRT)
    Depth  { depth: DepthUse, reads: Vec<Target> },                         // depth-only pass: zero colour targets (shadow maps, depth prepasses)
    Effect { program: ProgramId, reads: Vec<Target>, into: Target, bindings: Vec<Bind> },  // one draw over the whole target
}
enum Target { End, Texture(u32) }        // the frame's end, or one of `targets`
enum DepthUse { Off, Write(Target), Test(Target) }    // a depth target in `targets` or the end of an `Ends::Depth` frame
enum Load { Clear, ClearZero, Keep }     // (0,0,0,1), (0,0,0,0), or Load
```

- A target of floats is four 16-bit floats a pixel, `Rgba16Float`, and one of normalised bytes is `Rgba8` (`Rgba8Unorm`), both filtered and blended by WebGPU and read as `texture_2d<f32>`; one of whole numbers is one 32-bit whole number, `R32Uint`; depth is `Depth32Float` (`TargetKind::Depth`) or `Depth16Unorm` (`TargetKind::Depth16`, half the bandwidth for shadow maps). A depth-only pass (`Does::Depth`, built via `FrameBuilder::depth`, `FrameBuilder::depth_over`, or `FrameBuilder::finish(..., OntoDepth(..))`) draws into a depth target (either an intermediate depth target or the end of an `Ends::Depth` frame) with zero colour targets (`color_attachments: &[]`), skips picking automatically, and produces a depth target that later draw or effect passes read via `Read::Depth` (`texture_depth_2d`) or, across frames from an `Ends::Depth` frame's returned `TextureId`, via `BindingKind::DepthTexture`, with `textureLoad` or hardware comparison sampling (`BindingKind::ComparisonSampler`, `Resource::ComparisonSampler`). An `Ends::Depth` frame requires a concrete depth format (`Depth16Unorm` or `Depth32Float`, refusing `DepthFormat::None` with `FrameRefused::Format`), allocates a single `RENDER_ATTACHMENT | TEXTURE_BINDING` depth texture with zero colour attachments, and refuses colour `ReadBack` with `ReadRefused::Format`. The description's pass is `PassSpec`, as the builder's `Pass` is the trait a pass's type implements.
- **A draw pass writes 1..=4 colour attachments (MRT),** capped at `MAX_COLOUR_TARGETS = 4` (and the adapter's `max_color_attachments`), each distinct (`PassRefused::DuplicateTarget`) and sharing one `Scale` (`PassRefused::TargetScale`) and one sample count (`PassRefused::Samples`) with the pass's depth target. Each attachment carries its own `Load`: `Load::Clear` clears to black `(0, 0, 0, 1)`, `Load::ClearZero` clears to all zeros `(0, 0, 0, 0)` (needed alongside `Load::Clear` in weighted-blended OIT passes where accumulation starts at zero alpha and revealage starts at unit alpha), and `Load::Keep` preserves prior contents. `FrameBuilder::draw_mrt` and `draw_over_mrt` build multi-target passes with compile-time scale and sample matching (`Zero(Float)` marks `Load::ClearZero`), while `draw` and `draw_over` remain ergonomic single-target shortcuts.
- **An effect binds what it reads and what it lists besides.** Its targets are bound in its first group, the first it reads at binding 0; its `bindings` are bound in the groups after, as a placement binds what its program lists (ADR-0023), so an effect that comes and goes is switched by its uniforms, and an effect reads a texture another frame ends on by binding it. Without bindings an effect would have no way to bind those uniforms.
- **An effect may read nothing**, as a sky or a ray tracer that begins a frame does. Its first group is then bound empty, and what it lists is bound from group 1 as it is for an effect that reads, so where an effect's shader finds its bindings never hangs on how many targets it reads. A builder that took one to four targets would leave a frame no way to begin with an effect, and a full-screen pass that read nothing would be drawn as a placement.
- An effect pass begins from what an earlier pass drew into its target, so an effect that blends lays its colour over it, and from black when no earlier pass wrote it: an effect that begins a frame begins from black.

- A pass that draws reads only targets an earlier pass of the frame wrote, never the one it writes, and a depth it tests is one an earlier pass wrote. A compute pass may also read a target before a pass writes it, as the last cycle left it (ADR-0026).
- **A target's size is either scaled from the end (`TargetSize::Scaled`) or fixed in pixels (`TargetSize::Fixed`)**: scaled targets divide each side of the end by 1, 2, 4, or 8 rounded up (at least 1 pixel), keeping bloom chains inside one frame; fixed targets declare explicit viewport-independent dimensions (checked against `1..=max_texture_dimension_2d`, returning `FrameRefused::Size` out of range) so fixed-resolution passes such as a `2048×2048` shadow map can live inside the main frame and be pooled across frames of different viewport sizes. Full size is a scale like the others, `Scale::Full`, written out, never a scale left out.
- **A pass's targets are all of one size**, as WebGPU draws a pass: a draw pass's colour attachments and depth target share one `TargetSize` (the end being `TargetSize::Scaled(Scale::Full)`). The check refuses mismatched colour attachments (`PassRefused::TargetScale`) or a mismatched depth (`PassRefused::DepthScale`). A pass draws over the whole of its target: WebGPU begins each pass with its viewport and its scissor the size of what it draws into, so a draw into a half-size target is drawn at that target's size, and an effect's triangle covers a quarter-size target as it does the end. An effect reads targets of any scale.
- **The scale is a small enum, not a divisor of any size.** A divisor of 3, or of 1000, would make sizes no downsample chain uses and edges rounded differently each time, and four steps of two cover a bloom's chain; a finer one is a scale added, not a number left open.
- **A frame that ends on a window follows the window's size.** When the window is resized (ADR-0024: `Resized`), its chassis configures the window's surface to the new size before it acquires the next frame (ADR-0021), and at the next `Render` each frame that ends on the window makes its targets again at the sizes their scales make of the size of the frame's texture, with the bind groups its effects read them through, before anything is drawn; never during a frame. Resizes heard between two `Render`s are applied once, at the last size. A frame made for a window is made at one pixel and fitted at the first `Render` that draws it, so a frame that replaces another while the window stands at a size is drawn at that size.
- A pass draws into one colour target. Several at once are later work.

**A target may hold four samples of each pixel, `Samples::Four`, and is resolved to one as each pass that draws into it ends.** So a frame is antialiased where its edges are drawn, and a program can turn its alpha into coverage (ADR-0021: `Fixed`), drawing a soft edge in one pass that would otherwise be sorted and blended.

- A multisampled target of floats is two textures, made together: the four samples a pass draws into, and one sample a pixel that each pass drawing into it resolves into as it ends. **What any later pass or frame reads is the resolved one**, a `texture_2d<f32>` as every target of floats is. The four samples are kept (`StoreOp::Store`) only when a later pass draws into the same target with `Load::Keep` before a fresh clear; otherwise the pass resolves into the single-sample texture and discards the four-sample buffer (`StoreOp::Discard`). When no pass in the frame keeps those four samples (or tests a four-sample depth target), native adapters allocate the four-sample texture with `TextureUsages::TRANSIENT_ATTACHMENT` (memoryless tile storage on tile-based GPUs such as Apple Silicon and mobile Vulkan).
- **A multisampled depth is tested and written, and never read.** WebGPU resolves no depth, and a depth of four samples is read only sample by sample, as another kind of binding. A pass that reads a depth of four samples is refused (`PassRefused::ReadsSamples`). A frame that needs both writes the depth it reads at one sample, in a pass of its own: a depth-only pass is the cheapest a frame has.
- **A pass's colour and its depth hold the same samples** (`PassRefused::Samples`), as WebGPU draws a pass.
- A target of whole numbers holds one sample, as WebGPU multisamples no `R32Uint` (`PassRefused::Samples`).
- **The end holds one sample.** A frame antialiased draws into a target of four and ends with an effect that lays it on the end, as a frame that tone-maps does already. An end of four samples, resolved into the window, is later work.
- An effect draws one sample a pixel: one triangle over its target has no edge to antialias. An effect into a multisampled target is refused (`PassRefused::Samples`).
- **A shape's samples are the pass's**, from the first pass, as the shape was made one type to allow, rather than one until a target of another shape is needed.

**A draw pass may read targets an earlier pass wrote, as an effect does.** A draw that tests its fragments against a surface drawn earlier, and draws into another target with a depth of its own, reads that surface's depth: the soft rims of strokes laid over a floor read the floor's depth at their pixel, and drop a fragment the floor is in front of, while their own depth holds the order they are painted in.

- A draw pass lists what it reads, `reads`, as an effect pass does, and each target is read as `Read` says (`Float`, `Uint`, `Depth`). Each is one an earlier pass of the frame wrote, of one sample or the resolved texture of four, and none is the target the pass draws into or the depth it tests or writes.
- **A program is made for what it reads**, `CreateProgram { .., reads: Vec<Read> }`, empty for most. A program that reads binds what it reads at group 0, the first at binding 0, and lists nothing there; one that reads nothing keeps every group. **A draw program does not take an effect's rule that group 0 is always what is read**: one that reads nothing binds from group 0, as every draw program does.
- **A join's program reads what its pass reads**, kind for kind and in order (`JoinRefused::Reads`), as an effect's reads are checked against its pass. A main frame replaced keeps a placement drawn in a pass of the same type, the same shape, and the same reads.
- A read is loaded with `textureLoad` at the fragment's pixel or sampled with a sampler; a depth target is a `texture_depth_2d` and may also be filtered with hardware PCF via `textureSampleCompare` and a `BindingKind::ComparisonSampler` (`Resource::ComparisonSampler`).
- The builder takes a draw's reads as an effect's: a tuple of target handles, `()` for none, so a pass reading what no earlier pass wrote does not compile.
- The last pass writes the frame's end.

**The frame is described whole, and replaced whole.** There is no frame half made, and no pass added to a frame or taken from it: a frame of another shape is a new frame, which takes the old one's place at the next `Render`. A frame made for a window is its main frame from the turn it is made in, to what is placed after it and to `ShapeOf`, and is drawn from the next `Render`, which is the first to run after it; the frame it replaces is taken back with its id. A frame's shape changes as a setting does, so it is described in one ask, and what changes every frame rides the data its passes read: placements, instances, uniforms, storage (ADR-0023). An effect that comes and goes is switched by its uniforms, and costs its pass while off.

**An actor builds the description with a typed builder,** so a frame that would be refused does not compile:

```rust
struct Surfaces;  impl Pass for Surfaces {}   // a pass is named by a type, which the frame's maker and the
struct Splats;    impl Pass for Splats {}     // actors that place things share
struct Blur;      impl Pass for Blur {}

let mut frame = FrameBuilder::on(Ends::Window(window));
let (ids, depth) = frame.draw(Surfaces, Uint, scale::Full, depth::Write);   // -> (Target<Uint>, DepthTarget)
let splats = frame.draw(Splats, Float, scale::Full, depth::Test(&depth));   // -> Target<Float>
let glow = frame.effect(Blur, Effect::new(&blur, (splats,)), Float, scale::Half);   // -> Target<Float, scale::Half>
let create = frame.finish(Glaze, Effect::new(&glaze, (glow, ids)))?;                // -> CreateFrame, on the window
```

- **A pass's type and its target's kind are given as values**, `Surfaces` and `Uint`, not as types, `draw::<Surfaces>(Colour::<Uint>, ..)`: a call that names one of its types and infers the rest is not one Rust has, and the kinds and the use of depth decide what a pass returns, so each is inferred from its value. A pass type is a unit struct, so its value is its name.
- `draw_over` draws a pass over a target an earlier pass returned (`Load::Keep`), `effect` draws an effect into a new target, and `finish` takes the last pass's type and either an `Effect` or a draw `Onto` the end.
- **A new target's size is given as a value too**, `scale::Full`, `scale::Half`, `scale::Quarter`, `scale::Eighth`, or `scale::Fixed(size)`, and is in its handle's type, `Target<Float, scale::Half>`, whose scale is `scale::Full` when it is not written. A depth a pass writes is of its colour target's scale, and `depth::Test` takes only a depth of the scale of the target it draws into, so a pass whose targets are of two sizes does not compile; `draw_over` keeps its target's scale, and a draw `Onto` the end uses a depth of the end's size. An effect takes targets of any scale.

- **A pass is named by a type, not a string.** A name mistyped, or one renamed by the frame's maker and not by those who place things, is a compile error, where a string would join nothing and be found only by what was not drawn. A guest names a pass by the type's id, as it names a kind: a pass type is a kind, `trait Pass: Kind`, given a name of its own, and its `PassName` is its `KindId`.

- A target is the output of the pass that draws it, so a pass that draws reads only what an earlier pass returned, and never what it writes. A compute pass is also told, once a later pass has returned a target, to read it as the last cycle left it, `reads_last` (ADR-0026).
- `finish` takes the pass that writes the frame's end, and is the only way to a `CreateFrame`.
- An effect is made for what it reads and writes, `EffectId<(Float, Uint)>`, and `Effect::new` takes targets of those kinds and no others; one that reads nothing is an `EffectId<()>`, drawn by `Effect::new(&sky, ())`. Handles are typed by kind and not by frame, so one taken from another builder compiles, and is refused by the render root when it names no target of this frame that an earlier pass wrote.
- A target of whole numbers takes no blend: a program or an effect made for a shape of whole numbers is refused a blend, and writes `u32` where one of fractions or floats writes `vec4<f32>`.
- Two passes of one type in one frame are refused by `finish`, at once and before anything is sent.
- Each bound reads plainly when it fails (`#[diagnostic::on_unimplemented]`): which target, what the effect reads.

**An effect is made by asking for its fragment stage and what it reads,** as a program is (ADR-0021):

```rust
CreateEffect { wgsl: Bytes, fragment: String, reads: Vec<Read>, bindings: Vec<Binding>, blend: Blend, shape: Shape }
    -> Effected::Made(MadeEffect { program: ProgramId, reads: Vec<Read> }) | Effected::Refused(ProgramRefused)
enum Read { Float, Uint, Depth }   // texture_2d<f32>, texture_2d<u32>, texture_depth_2d, at @group(0) @binding(i); `reads` may be empty
```

- **The render root writes the vertex stage**: one triangle over the whole target, passing its fragment stage where each pixel is across the target from the top left, `@location(0) uv: vec2<f32>`, beside `@builtin(position)`. `uv` is the same place across a target of any size, so an effect that samples what it reads at `uv` reads it at the place it shades whatever its scale. The pixel an effect shades is the pixel it reads with `textureLoad` only of a target of its own target's scale: one that loads a target of another scale scales the pixel itself, by `textureDimensions`, as WebGPU answers a load past a texture's edge with zero or with a texel inside it, and never refuses it. An effect's shape holds no depth, and it lists nothing in group 0.
- Its WGSL travels as a blob of UTF-8, as a program's does (ADR-0021).
- It is checked as a program is: its WGSL valid, its fragment stage reading only what the vertex stage writes and writing its shape's colour, each target it reads declared as `reads` says, each binding it uses listed, and no more textures than a stage binds, its reads counted with them. That is where an effect is held to the device's limits.
- **`EffectId<R>` is had only from the answer, and only when the answer reads what `R` says**: `EffectId::<(Float, Uint)>::of(&made)` is none for an effect made to read anything else. On the wire, and in an actor's state, it is the program's id alone, as a guest names it; what it reads is its type's, and the render root checks a pass's reads against what the effect was made to read, whatever its sender claims.
- An effect is a program, released as one; a placement cannot join with it, and an effect pass cannot draw a program that is not an effect.

**The render root checks the description again, whole,** as a guest's mail does not come through the builder, and a forged one must fail as the builder would have. Whatever the builder rules out is refused here too, and so is what no type sees: a window that is not there, a program released, an effect program made for another format than the target it writes, an effect's bindings not what the pass reads, more than the device allows. A frame that is made can be drawn: nothing in it fails at `Render`.

**A frame that ends on a texture is paused by its maker, and keeps its texture.**

```rust
SetFramePaused { frame: FrameId, is_paused: bool }   // no answer
RunFrameOnce { frame: FrameId }                      // no answer
```

- A paused frame runs no pass, draw or compute, and whoever reads its texture reads what the last run left there. Without it, a frame with a draw pass is run in every cycle that draws, whether anyone looks at its texture or not, since the render root cannot tell what its draws would change.
- `RunFrameOnce` arms an offscreen frame to run on the next `Render` that actually executes, and pauses it automatically once that run is submitted. Undrawn cycles leave it armed until a `Render` draws, so a maker that updates a still picture (such as a paused stage whose camera or mood moved) never pauses a frame before its change has reached the GPU.
- Its targets, its placements, and what is written to them are kept as ever, so a frame that goes on is run in the next cycle with whatever changed meanwhile. A dispatch that waits in a paused frame waits on (ADR-0026).
- Only its maker pauses it. A window's own frame is not paused, as a window that nothing changed is already not drawn (ADR-0045). One told of either is logged and dropped.

**A program is made against the shape of what it draws into: its colour target (a format or none for depth-only), its samples, and its depth.** A pass's targets have a shape, and a program fits every pass whose targets have its shape. So a frame replaced by one that keeps its passes' shapes keeps every program valid, and nothing compiles again. Samples are one or four, as the pass's targets hold, and depth is `Depth32Float`, `Depth16Unorm`, or none for a pass that uses no depth and for an effect; `Shape::depth_only(depth)` names a pass with zero colour targets. The shape is one type from the start, so that each addition widens it rather than changing every program's, as samples did.

**A placement joins passes by their type, each with its own program and bindings.** A depth pass and the pass that shades draw the same things, with a program that writes only depth and one that shades:

```rust
Place {
    mesh: MeshId,
    instances: Drawn,
    joins: Vec<Join>,          // Join::to::<Splats>(frame, program, bindings): the pass by its type's id,
                               // drawn only while its maker lists it (ADR-0031, ADR-0055)
}                                                                    -> Made<PlacementId> | Refused
```

- Each join is checked as ADR-0023 checks a placement: the program's shape is the pass's, and the mesh, the instances, and the bindings are what the program reads. A placement that joins nothing, or one pass of one frame twice, is refused, and a refused join is named by its place in `joins`.
- **A join names a window's main frame by the window, `Frame::Main(WindowId)`**, whichever frame is that window's main frame at each `Render`, so the placements that joined it follow it when it is replaced. A frame that ends on a texture is never replaced, and is joined by its id. Its texture keeps its id when the renderer makes it again at a new size (ADR-0049).
- **An actor learns the shape a join's program is made against by asking**, `ShapeOf { frame, pass } -> Shaped::Shape(Shape) | Shaped::Refused(JoinRefused)`, refused when there is no such frame or it has no such pass. A program written for a window's main frame cannot know the window's format, which is the host's: a browser's canvas prefers one laid out blue first.
- A placement is drawn in every pass it joins, once in each, in every frame while its maker's list holds it and that list is called (ADR-0031, ADR-0055). No join is loose.
- When a frame is replaced by one with a pass of the same type and shape, the placements that joined it draw in the new one. One whose pass the new frame has not, or has in another shape, is not drawn, and is logged, until a frame has that pass again.

**There are many frames, and each window shows one: its main frame.**

- A frame that ends on a texture is answered with that texture's `TextureId` beside its own id, `Framed::Texture { frame, texture }`. The texture is an ordinary one: an effect pass of another frame binds it, a placement binds it, and it is read back. A minimap, a screen in the world, a layer of interface, a reflection, each is a frame of its own that ends on a texture. A side of no pixels, or longer than the GPU's longest, is refused (`Size`).
- **The texture is of the format its frame names, any `TextureFormat`**, and the pass that writes it is shaped by that format, so an effect or a program made for another is refused it (`PassRefused::Shape`), and `ShapeOf` answers it. **A texture that was always `Rgba8` would lose what a glow kept between frames holds past one**: the galaxy and black hole demos each kept theirs as a dithered `sqrt(x / (1 + x))` in bytes and undid it as they laid it over the scene. `Rgba16Float` is four 16-bit floats a pixel, as a target of floats is, and keeps them. A texture frame names its format as a texture made from pixels does (ADR-0021), which may be of `Rgba16Float` too, eight bytes a pixel; one that keeps bytes names `Rgba8`.
- **Every `TextureFormat` is one WebGPU filters**, so whatever a texture frame ends in, a placement or an effect binds it as it binds any texture, `texture_2d<f32>` sampled through a filtering sampler, and no binding names what it reads of a texture. That is why the end's format is a `TextureFormat`, and not one of the `TargetSpec`s or any colour format: `R32Uint` is read as whole numbers and `Rgba32Float` is not filtered without a feature, so neither is a format a frame ends in: a texture of either would be bound otherwise than every texture is. `R8` is drawn into as one byte read as a fraction, and `Rgba8Srgb` as bytes encoded as sRGB.
- **A texture frame of floats is read back in floats**: `Pixels::Read` names `Rgba16Float`, and each pixel is its four 16-bit floats, little-endian, eight bytes, as the GPU holds them. Reading back is how a test or a tool learns what a frame drew, and the floats past one are what this format is for, so they are answered as they are, not refused and not turned to bytes.
- A frame that ends on a window is that window's main frame, and a window has one. Until an actor makes one, a window's main frame is the render root's own: a compute pass, `Compute`, which every dispatch joins (ADR-0026), then one pass onto the window, with depth, which every placement joins as `Main`, each a pass the render root names, as ADR-0023's one pass was.
- An actor that asks to make a frame on a window whose main frame another owns is refused, `FrameRefused::Owned { owner }`, naming the owner's `ActorId`.
- The chassis hands the render root the GPU, and through its config the id of each window it draws to (ADR-0024: `WindowId`) with the format of the window's surface, so a frame that ends on a window names it as every other actor does, and each frame of each window's surface through the one front it holds for every window, keyed by the window's id (ADR-0021). Each window has its own main frame. The chassis configures each surface to each size its window is resized to; nothing else configures it. A browser's chassis opens each canvas it is handed as a window and WebGPU on them in one call. **A `Render` draws the frames that end on textures, then the main frame of each window handed a frame that cycle, in the order the chassis opened them, then each window is shown**; a window handed none, hidden, of no size, or given no texture, is skipped, and its main frame is not drawn that cycle. One cycle draws every window shown, so a window on a slower display paces every window to its rate.
- **The main frame of a window is owned as a resource is** (ADR-0010): the first actor to make a frame ending on a window owns that window's main frame, only it may replace it, and another actor's is refused, naming the owner. When the owner releases it, or ends, the window's main frame is the render root's own again. The render root tracks the owner as it tracks the maker of everything it holds (ADR-0021: `Made`, and its watch of each maker), and no token passes between them. **The slot is not a resource the owner holds.** A resource is shown only by giving it, so each replacement would give it to the render root and back; what a held resource would add is handing the slot to another actor, and a token is added when that is needed.

**Frames meet only through textures, and their order follows from what reads what.** No frame writes into another's targets: it reads another's finished texture. A frame names another's texture only once that frame is made and has answered with it, so a frame reads only frames made before it, and no two frames read each other. **A frame reads what its effects bind and what the placements that join it bind**, and a placement made later can join an earlier frame and bind a later one's texture, so the render root refuses a placement whose joins would have frames read each other round, or a frame read its own texture (`JoinRefused::Round`), and the order is worked out again whenever a frame or a placement comes or goes, not at `Render`. Frames that do not read each other run in the order of their ids. At each `Render` the render root runs every frame that ends on a texture before the frames that read it, then each window's main frame, and then shows each window. A frame read in the same `Render` is read as drawn in that `Render`. Two frames that do not read each other run in no order an actor may rely on, as neither touches what the other draws.

**Order is declared where drawing is described, and nowhere else.** It is the order of a frame's passes, which their author writes, the order of one placement's records, which one actor writes (ADR-0023), the order of one actor's list, which it sends and which stands until it sends another (ADR-0031: `DrawList`), and the actors a list calls, from the root list the program's setup writes (ADR-0055: `Call`). Within one pass, every call is in that order, and the render root chooses none. Order is never taken from where actors stand, when they were made, or when their mail came: a list calls an actor because its author wrote the call, not because the actor is its child. **This departs from the earlier engine's order of its tree of actors**, which made what was drawn on top hang on where and when actors were made, and joined the renderer to the tree of actors, which need nothing of each other.

**A frame keeps what it reads, as a placement does** (ADR-0023). A texture frame's maker ending, or its release, takes back its ids, and the frames and placements that read its texture read it as it was last drawn, until they are released themselves.

**Passes and multi-pass frames may be declared concisely and created atomically.** The `pass!` macro emits `#[derive(Plain)] #[kind(name = "...")]` and `impl Pass` for one or more pass marker types while keeping wire `KindId`s explicit. Inside `CreateBundle` (ADR-0021), a `BundleFrame` step can reference earlier effect and resource slots in the same bundle, a later placement or dispatch can join that frame (`BundleFrameRef::Texture(slot)` or `BundleFrameRef::Compute(slot)`) or bind an `Ends::Texture`/`Ends::Follows` frame's output texture directly by its frame slot, and rolling back a bundle that displaced a window's previous main frame restores that previous main frame intact.

## Consequences

- A frame is checked when it is made and walked at `Render`: a pass is begun, its placements or its one effect draw recorded, and the next pass begun. Nothing is built, looked up, or refused at `Render`.
- A program that draws things and never mentions frames draws as it did: the render root's own main frame is ADR-0023's one pass.
- A change of settings is one `CreateFrame` and one release. The programs are kept, as they are made against shapes, so a frame is replaced without compiling anything.
- An actor written in Rust gets a frame's mistakes as compile errors that name them. A guest gets them as refusals from the render root's check, which is the one that decides.
- Each frame's targets are planned once when the frame is made: targets of the same `(TargetKind, TargetSize, Samples)` whose pass-liveness intervals `[first_pass, last_pass]` are strictly disjoint (`prev.last_pass < next.first_pass`) share physical GPU texture slots (including pooling a four-sample colour target's resolved single-sample texture with disjoint single-sample targets of the same kind and size). Unread multisampled colour sample buffers and unread depth attachments use `StoreOp::Discard` (and `TRANSIENT_ATTACHMENT` for single-pass four-sample attachments on native adapters). Across frames, transient (non-pinned) physical slots are borrowed lazily at `Render` from a renderer-wide internal `ScratchPool` keyed by resolved `(Size, TargetKind, Samples, transient)`: concurrent frames executing sequentially on the command encoder share one physical scratch set (including pooling `TargetSize::Fixed` targets across frames of different viewport sizes), track borrowed slot generations so steady-state frames perform zero bind-group rebuilds, and sweep idle scratch entries after an idle-cycle TTL (default 60 cycles) or oldest-first once idle scratch bytes exceed a ceiling (default 256 MiB, never evicting active entries), dropping paused frames' scratch VRAM to 0 B. `targets_bytes` counts privately owned pinned slots, frame output textures, window last-frame copies, and resident `ScratchPool` bytes (excluding memoryless transient attachments on adapters where `transient_saves_memory` is `Some(true)`). A target a compute pass reads before an earlier pass writes it (`reads_last`, ADR-0026) is pinned privately on its frame across cycles, shares no slot, and never discards its store.
- An interface library, or anything drawn over the game, draws in the `Interface` pass that every window's main frame has, after `Main` (ADR-0055). A layer drawn into a texture frame of its own, which the main frame's owner lays over the scene, is still possible.
- A frame cannot depth test against another frame's depth. A frame that needs to reads it as a texture, which the other frame ends on.
- ADR-0021 and ADR-0023 are edited to match: a program is made against a shape rather than the surface's format, a placement joins passes, and what ADR-0023 drew in one pass is the render root's own main frame.
- What is decided separately, each when it is needed:
  - **Compute passes**, and the storage they write (ADR-0026). Then **draws whose count a buffer holds**, as counts a storage holds (ADR-0026).
  - **An end of four samples**, resolved into the window, and **multisampled depth read sample by sample.**
  - **A viewport for each draw**, for shadows drawn into tiles of one texture.
  - **A texture frame run at a rate of its own**, or once when asked.
  - **Places in a frame another actor's passes fill**, for a frame put together from parts that do not know each other.
  - **Handing a window's main frame to another actor.**

## Alternatives considered

- **One frame per window, and no other.** A minimap, a screen in the world, and a layer of interface would each be passes in the one frame its owner writes, and every library that draws would need that owner to write its passes.
- **A frame rebuilt every frame**, as the large render graphs are. Its shape could follow each frame's data, a pass for each of a number of views. It is a description sent each frame and checked each frame, and what it most buys, barriers, queues, and aliasing, WebGPU does itself or a fixed frame can do once.
- **A frame edited a pass at a time.** A frame between two edits is one nobody described, and every edit is checked against every other.
- **Passes named by their place in the list.** A pass put before another would change which pass every placement joined.
- **Passes named by strings.** A name mistyped, or renamed on one side, joins nothing, and nothing says so but what is not drawn.
- **Programs made against a pass.** A frame replaced would compile every program again.
- **Anyone may replace a window's main frame.** Two actors that each set it would replace each other's, and which frame was shown would hang on whose mail came last.
- **Placements drawn in the order of their makers' places in the tree of actors**, as the earlier engine drew. Order would hang on where and when actors were made rather than on what is described, and the renderer would read the topology.
- **An order key on each placement.** Refused already by ADR-0023: numbers unrelated actors must agree on, which nothing checks.
