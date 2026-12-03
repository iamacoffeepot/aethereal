# ADR-0061: Marks: icons drawn from the distance fields text is drawn from

- **Status:** Proposed
- **Date:** 2026-12-03

## Context

A screen draws icons: a chevron on a tree's row, a close cross on a tab, a spinner while work runs, a state badge. Today it has two ways to, and neither fits. A `Picture` (ADR-0056: Pictures, `Pixels`, `PictureId`) draws a decoded PNG or JPEG: it is sharp at one size, blurred enlarged, aliased shrunk, and the caller ships a raster for each size and each colour. A widget's own primitive (ADR-0056: Your own widgets) draws quads and rounded boxes, which no icon set is written in. Icons are written in SVG.

What is already decided:

- **An actor asks the render root to make what it draws,** and is answered with its id or a refusal saying why (ADR-0021: `CreateTexture`, `Textured`). What it made is released by it alone, or when it ends (`Release`).
- **Text is drawn from multi-channel signed distance fields** that the renderer generates from outlines, as Chlumský's msdfgen does, off the render root's turn in a job (ADR-0052: `font::msdf::generate`, `GenerateGlyphs`, `Runner::Compute`). One field at a base size draws a glyph at every size with its edge a pixel wide and its corners sharp; an outline is closed contours of lines and quadratic curves (`font::outline::{Outline, Contour, Segment}`), filled by the nonzero rule.
- **A screen draws through its own placements** of the library's programs (ADR-0056: Draws are kept by widget key; `draw::PROGRAM`, `draw::FILL_PROGRAM`), and makes one texture for each picture its tree shows, waiting a layout for it and releasing it once no widget shows it (ADR-0056: Pictures, `screen::pictures::Pictures`).
- **Mail is bounded** by its writer's arena (`aethereal_actor::arena::ARENA_BYTES`): what may be longer travels as a blob (`Bytes`), as a font's bytes do.

An icon is a silhouette in nearly every set a UI takes: a few filled paths in one colour, tinted to the text beside it. That is exactly the shape a distance field keeps.

## Decision

**A mark is an SVG document the render root reads strictly into one filled outline, generates the distance field of with the glyph generator, and makes a texture of. A screen draws it with a third program of the library's, from that texture, at any size and turned by any angle, in its style's colour. What a silhouette cannot draw as the document asks is refused, named, never dropped.**

```
screen ── CreateMark { svg: Bytes } ──────────────────────────────> render root
render root ── GenerateMark { svg } job, Runner::Compute ──> svg::read ──> Outline ──> msdf::generate ──> canvas
render root <── MarkGenerated::Field { width, height, rgba, view_box, size } | Refused(MarkRefused)
render root: texture Rgba8, kept for the asker ──> Marked::Made(MarkMade) | Marked::Refused(MarkRefused)
screen ── Release::Texture(mark.texture) ─────────────────────────> once no widget shows it
```

### What is asked and answered

```rust
CreateMark { svg: Bytes }                 // UTF-8, at most MOST_MARK_BYTES (64 KiB)
enum Marked { Made(MarkMade), Refused(MarkRefused) }

struct MarkMade {
    texture: TextureId,   // Rgba8: the field in red, green, blue; alpha opaque
    view_box: Vec2,       // the viewBox's width and height, in the document's units
    size: Vec2,           // what it asks to be drawn at, in logical pixels: width and height, or the viewBox's
    width: u32, height: u32,
    field_size: u32,      // MARK_FIELD_SIZE, 64: texels across the viewBox's longer side
    range: f32,           // MARK_PADDING, 4: texels past the viewBox on every side, and past the edge to 0 and to 1
}

enum MarkRefused {
    TooLarge { bytes, most }, TooDeep { most }, TooComplex { most },
    MalformedXml(String), MissingViewBox, InvalidViewBox(String), EmptyMark,
    UnsupportedElement(String), UnsupportedAttribute(String), InvalidAttribute(String),
    InvalidPath(String), GenerationFailed(String),
}
```

- **The SVG is a blob,** as a font's bytes are: a document may be longer than one piece of mail holds. It is checked against `MOST_MARK_BYTES` before the job runs.
- **The answer is held until the job answers** (`Turn::hold`, `Reply::Later`), as a text waits on its glyphs (ADR-0052). The asker is watched from its ask; a field made after it ended is let go, as nothing it made outlives it.
- **A mark is released as the texture it is,** `Release::Texture`. No kind is added for it: what the renderer keeps of a mark is a texture, and its `MarkMade` is the asker's.
- **The answer is an enum of `Made` and `Refused`,** as `Textured` and `FontMade` are, not a `Result`, so it is a kind of the renderer's own.

### The field covers the `viewBox` exactly

The outline is read in the document's units from the `viewBox`'s top left, `y` turned up as a font's is, so the generator's `y` convention holds unchanged. Its field is generated at `MARK_FIELD_SIZE` texels across the `viewBox`'s longer side with `MARK_PADDING`, then laid on a canvas that covers the `viewBox` and `MARK_PADDING` texels past it on every side: what the generator did not reach is more than a range outside the edge, which every channel reads as 0. So where the `viewBox` lies in the texture is known from `MarkMade` alone (`MarkMade::view_box_uv`), whatever the shape's own bounds, and the drawing side needs no second answer to place it. What lies past the `viewBox` is cut away, as an SVG's viewport cuts it: on the canvas's edge, and by the program at the `viewBox`'s.

An outline reaching so far past its `viewBox` that the generator makes no field of it (its side past `msdf::MAX_SIDE`) is refused, `GenerationFailed`, never drawn as nothing.

### The SVG read

The reader is `quick-xml`'s pull reader, walked with an explicit stack and a depth cap, every element and attribute checked as it comes. It is the `host` feature's alone: a guest that names the renderer's mail builds without it.

Drawn, as one filled outline:

- `<svg viewBox="x y w h">`, the root, its `viewBox` required, four numbers with a positive width and height; `width` and `height` in plain numbers or `px` give `size`; `preserveAspectRatio` only as its default, `xMidYMid meet`.
- `<g>`, nesting, each with `transform`.
- `<path d>`: the whole SVG 1.1 path grammar, absolute and relative: `M L H V Q T C S A Z`, repeated coordinates, packed numbers and arc flags. Cubic curves are split into quadratic curves within a twentieth of a texel at the field's size; elliptical arcs are made cubic curves first, a quarter turn at most each.
- `<rect>` with `rx` and `ry` as SVG resolves them, `<circle>`, `<ellipse>`, `<polygon>`.
- `transform`: `translate`, `scale`, `rotate` (about a point too), `matrix`, `skewX`, `skewY`, composed down the stack.
- `fill`: omitted, `inherit`, `currentColor`, or any solid colour (hex, `rgb()`, `rgba()`, `hsl()`, `hsla()`, the CSS named colours); `none` and `transparent` fill nothing; `fill-rule="nonzero"`; `opacity` and `fill-opacity` of 1. Every filled shape joins one outline: a mark has one colour, given as it is drawn. A document whose shapes differ in colour is drawn in one, as an icon set's currentColor icons are meant to be.
- Inert, and taken: `title`, `desc`, `metadata` and what they hold; elements and attributes of another namespace, an editor's own, as a renderer draws nothing of them; `id`, `aria-*`, `data-*`, `role`, `xml:space`; the `stroke-*` settings of a stroke that is never drawn; `display="none"`, which draws its subtree as nothing.

Refused, naming it:

- **Elements:** `filter`, `mask`, `clipPath`, `style`, `defs`, `use`, `symbol`, `text`, `image`, `linearGradient`, `radialGradient`, `pattern`, `marker`, `animate` and its kin, `script`, `foreignObject`, `switch`, `a`, a nested `svg`, `line` and `polyline` (drawn by stroke), and any element not named above: `UnsupportedElement`.
- **Attributes:** `stroke` other than `none`, `fill="url(…)"`, `fill-rule="evenodd"` (the generator's sign correction is nonzero), `opacity` or `fill-opacity` other than 1, `visibility` other than visible, `style`, `class`, `clip-path`, `mask`, `filter`, `href` and `xlink:href`, `marker-*`, event attributes, and any attribute not named above: `UnsupportedAttribute`. A value that does not read as its attribute's kind is `InvalidAttribute`; a path that does not read is `InvalidPath`.
- **Content:** text, character references, and processing instructions outside `title`, `desc`, and `metadata`.
- **Size:** more than `MOST_MARK_BYTES`, deeper than the depth cap, or more than `MOST_SEGMENTS` (4,096) curves and lines, past what one field is made from in good time: `TooLarge`, `TooDeep`, `TooComplex`.

### Drawn by the library's third program

- **`MSDF_PROGRAM`** draws a record for each mark: the field's quad, its clip, its colour, the `viewBox`'s part of the field, and its angle, its field's span, and the point it turns about. It samples the field, takes the median of its channels, and turns it to coverage over one pixel of the screen by the span and the texels a pixel covers, read off `fwidth`, as the glyph program does (ADR-0052: `GLYPH`): an icon drawn at 12 pixels and at 512 has an edge a pixel wide. The part of the field past the `viewBox` is eased away the same way.
- **It is not snapped to whole pixels,** as the library's other two programs are (ADR-0056: Draws): a mark's edge is the field's, eased wherever it falls, so a mark keeps its shape as it slides a fraction of a pixel or turns. Its quad turns on the GPU about its pivot, clockwise on the screen.
- **It is made after the fill program,** against the same pass's shape, and binds what the library's program binds: the frame's size, a texture, a sampler. A run of one document's marks is one layer, one placement (`Binding::Mark(SvgId)`).

### The `Svg` widget and the screen's marks

- **`Svg { source: SvgSource, fit: PictureFit, angle: f32 }`**, in the prelude: `SvgSource` is the document's text, shared and named by a digest of it (`SvgId`), as `Pixels` is, and kept with a screen's state across a move onto new code (ADR-0054). It measures as a `Picture` does, its natural size the size its document asks for, and fits its `viewBox` within its content box, centred. Its style's colour tints it. Its angle is drawing's alone: a turn does not lay the screen out again.
- **The screen asks for one mark for each document its tree shows,** whatever widgets show it, the first time a layout meets it, and that layout waits, as for a picture (`screen::marks::Marks`). A widget reads its mark through its measuring (`Measuring::mark`). A refusal is logged at the error level with its `MarkRefused`, and the widget measures and draws nothing. A mark's texture is released once no widget shows it, after the list that last named it is replaced.
- **A screen handles `Answer<Marked, Marking>`** beside its other answers (`handles!`, `screen!`, `Ordering`).

## Consequences

- An icon set written as filled paths draws crisp at every size and in any colour from one 72-texel field, about 20 KiB of texture, made once per document per screen. A spinner turns without a layout.
- A stroked icon set (outline icons drawn with `stroke`) is refused until it is converted to filled paths, which every icon tool does. The refusal names the stroke, so the cause is plain.
- A document of several colours draws in one: a mark is a silhouette by decision. A document using `evenodd` must be rewritten nonzero; supporting it is a change to the generator's sign correction, a fill rule beside the nonzero one, and would be decided with it.
- The renderer reads untrusted XML on a compute thread: bounded in bytes, depth, and curves, and refusing, never panicking, on any input.
- **A full SVG renderer can sit beside this one,** for documents a silhouette cannot be: gradients, strokes, filters, several colours. Such a backend would rasterise the document as a picture, on the GPU by compute as Vello does, and be asked for by its own kind; the screen would choose it for an `Svg` whose document needs it. The mark path stays the fast one for icons, and its refusals say which documents would need the other.

## Alternatives considered

- **Rasterise SVG to a picture at each size:** a raster for each size and each scale factor, blurred between them and re-made on every zoom; a turned icon aliases.
- **A full SVG library (`usvg` and `resvg`):** some dozens of crates into the lock, and an output that is pixels, not a field, so the size and turn problems stay.
- **Tessellate paths to triangles:** sharp at every size but aliased without multisampling, which a screen's pass does not have, and a mesh per icon.
- **Answer `Result<MarkMade, MarkRefused>`:** the renderer's answers are its own enums of made and refused, `Textured` and `FontMade`.
- **A `DropMark` kind:** what the renderer keeps is a texture, released as any texture is.
- **Silently drop what a silhouette cannot draw:** an icon drawn wrong with no word why is worse than one refused naming the stroke.
