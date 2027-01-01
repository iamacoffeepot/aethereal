# ADR-0052: Text the renderer lays out and draws

- **Status:** Accepted
- **Date:** 2026-11-09

## Context

No program can draw text. ichor's console uses an 8×8 bitmap font and a pass written by hand. The dev overlay, labels, nameplates, damage numbers, menus, and chat will all need text, so text is used by nearly every program, and it belongs where everything drawn is made.

Drawing text takes five steps:

1. **A font:** each glyph's outline, as curves, or, in a colour emoji font, its picture. A browser has no fonts the engine can read, so the engine carries its own.
2. **Shaping:** a string turned into glyphs and positions, using the font's character map, advances, and kerning; Arabic and Indic scripts also need reordering and joining.
3. **Rasterising:** a glyph's outline turned into pixels.
4. **Caching:** each glyph rasterised once into an atlas on the GPU, and reused.
5. **Drawing:** a quad for each glyph, sampled from the atlas, in a pass.

What is already decided:

- **An actor asks the render root to make what it draws,** and is answered with its id or a refusal saying why (ADR-0021: `CreateMesh`, `CreateTexture`, `CreateProgram`, `Made`, `Refused`). What is drawn is kept on the render root, and only what changes is sent (ADR-0023).
- **A placement draws a mesh in the passes it joins,** with a program and bindings for each join (ADR-0023, ADR-0025: `Place`, `Join`, `Frame::{Main, Texture}`). A placement is drawn only while it is in its maker's draw list, in the list's order (ADR-0031: `DrawList`), and order between actors is declared by the lists that call them (ADR-0055: `Call`).
- **The renderer knows no camera** (ADR-0048). A program's camera keeps the view and projection.
- **A position in a window is in its surface pixels,** from the top left (ADR-0024: `Event`).
- **Heavy work runs in a job, off the render root's turn,** as `capture_frame` encodes its PNG (ADR-0043).

A program that lays out around its text, as a widget library lays out a screen in one turn, needs each text's size without placing it.

## Decision

**The render root makes text, as it makes a mesh: an actor asks for a text, laid out from runs in a font, and places it in the passes of a frame at a point in that frame's pixels. The text is drawn with the renderer's own glyph program, from an atlas of multi-channel signed distance fields (MSDFs) that the renderer fills from TrueType fonts as glyphs are needed, beside the colour pictures of emoji. The renderer carries a default proportional font and a default monospace font, each in four faces (regular, bold, italic, and bold italic), and a math font in one face, every face falling back to a colour emoji font and then a monochrome symbol font it carries too. Each run of a text is set in a face of its own: its text's font or one it names, in its weight and slant.**

```
program ── CreateFont { source, fallbacks } ──────────────────────> render root ── Made<FontId>
program ── ReadMetrics { face } ───────────────────────────────────> render root ── FontMetrics { own, fallbacks }: blobs
program: text::shape(faces, font, size, runs) ───────────────────> Shaped (cached across widths & colour-only writes)
program: shaped.measure(wrap) / text::measure(…) ────────────────> Measured { width, height, lines }, zero glyph alloc
program ── CreateText { font, size, runs, wrap, align, outline } ──> render root ── Made<TextId>
program ── PlaceText { text, at, layer, opacity, joins } ─────────> render root ── Made<PlacementId>
program ── DrawList { frame, pass, [panel, line_1, line_2, cursor] } ─> drawn in that order
program ── WriteText / RewrapText / UpdateText ──────────────────> updated in place  program ── MoveText { placement, at, opacity } ──> moved, not laid out
```

### A text

```rust
CreateText {
    font: Font,          // Font::Sans, Font::Mono, or Font::Math, the renderer's own, or Font::Made(FontId)
    size: f32,           // the em size, in the pixels of the frames it is drawn in
    runs: Vec<Run>,      // the text, a colour and a face for each part
    wrap: Wrap,          // Wrap::None, At { width }, BreakWord { width }, Ellipsis { width }, or MiddleEllipsis { width }
    align: Align,        // Left, Centre, Right: each line within the widest line, or within the wrap width
    outline: Outline,    // Outline::None, or Outline::Of { width, colour }: a rim around each glyph, width in pixels
} -> Made<TextId> | Refused

struct Run {
    text: String,
    colour: Colour,      // linear RGBA, as the renderer's colours are
    font: RunFont,       // RunFont::Inherit, the text's font, or RunFont::Font(Font), as inline code is Font::Mono
    weight: Weight,      // Weight::Regular or Weight::Bold
    slant: Slant,        // Slant::Upright or Slant::Italic
}
Run::new(text, colour)   // regular and upright in its text's font; .bold(), .italic(), .font(font) set the rest

struct Face { font: Font, weight: Weight, slant: Slant }   // what a run is set in: Run::face(text_font)

WriteText { text: TextId, runs: Vec<Run> }     // no answer, as a write is not (ADR-0023)
RewrapText { text: TextId, wrap: Wrap }        // no answer: rewraps existing runs in place without reallocating text or placements
UpdateText { text, size?, runs?, wrap?, align?, outline? } // no answer: coalesced in-place update without releasing text or placements
```

- **A text is what is laid out, not where it is drawn.** It keeps its glyphs, their positions, and its lines, as a mesh keeps its vertices. Where it is drawn is its placement's. One text may be placed more than once.
- **A run is a part of the text with one colour and one face,** so a console line has a dim timestamp, a coloured level, and the message in one text, and a paragraph of markdown has its strong words bold, its emphasis italic, and its inline code monospace in one text. One size for each text keeps the layout simple; mixing sizes in one text is later work.
- **`\n` breaks a line.** Other control characters are not drawn, nor are variation selectors (U+FE00 to U+FE0F, U+E0100 to U+E01EF), which ask for a form, as text or as emoji, that simple shaping does not choose: most emoji typed are followed by U+FE0F, and no font maps it to a glyph.
- **A write lays the text out again.** Its placements draw the new text from the first `Render` at which all of the new text's glyphs are in the atlas. Until then they draw the text as it was, so a rewritten line never flickers or shows half its glyphs. A new text's placements draw nothing until all its glyphs are in the atlas, so a new text is answered once it can be drawn: at once when its glyphs are all in the atlas, and otherwise once the last it waits on is written in. An asker that lists a text beside what else it draws then shows them together. A glyph that fits nowhere in the atlas, or has no outline, is not waited on.
- **Refused as it is made:** a size outside 1 to 1024 pixels, an outline wider than the size allows, a font not made or released, the text's own or one a run names, and runs over 64 KB. A refused write is logged, and the text keeps what it had: a write is refused too when a run names a font the text was not set in before and that is not made, or released.
- **A character no font has never refuses a text.** It draws the font's missing glyph, a box, and the renderer logs each such character once. People type anything, and one character no font has must not refuse a chat line.
- **Released as anything made is, by its maker,** with its placements.

### Placing a text

```rust
PlaceText {
    text: TextId,
    at: Point,             // where the first line's top left is, in the pixels of the frame it is drawn in
    layer: Layer,          // Layer::Over: drawn over what the pass drew; Layer::At { depth }: tested at depth, 0 near, 1 far
    opacity: f32,          // 0 to 1, multiplying every run's alpha
    clip: Clip,            // Clip::None, or Clip::To(Rect): nothing drawn outside the box, in the frame's pixels
    joins: Vec<TextJoin>,  // TextJoin { frame: Frame, pass: PassName }: TextJoin::to::<P>(frame)
} -> Made<PlacementId> | Refused

MoveText { placement: PlacementId, at: Point, layer: Layer, opacity: f32, clip: Clip }   // no answer
```

- **A placed text is a placement,** so it goes in its maker's draw list and is ordered with the maker's other placements (ADR-0031). A console lists its panel, its lines, and its cursor in that order. A placed text is drawn only while its maker lists it, as any placement is (ADR-0055). Leaving a placement out of the list stops drawing it, and the text stays made.
- **`at` is in the coordinates its maker's list is drawn in,** which its parent's call names (ADR-0055): a window's main frame's surface pixels, from its top left, or a texture frame's, moved by the list's origin, zero for a list drawn in the window's pixels. The text is cut to the list's clip as well as its own, whose box is in the same coordinates as `at`. Text is placed on the screen only. A program that wants text at a point in its world projects the point with its own camera and moves the placement, giving `Layer::At` the point's depth so that what is nearer hides it.
- **A join names no program and no bindings.** The renderer draws a text with its own glyph program, made for each shape of pass it joins: its target's format, samples, and depth. A join into a pass that reads targets is refused, as the glyph program reads none (ADR-0025: `JoinRefused::Reads`).
- **`clip` cuts what is drawn to a box,** so a console's scrollback, moved a line at a time, never draws past its panel. The glyph program discards what falls outside the box, so placements that clip differently still draw together.
- **`MoveText` does not lay the text out again.** A damage number that rises and fades is one write a frame of a few bytes. Its sender is the placement's maker, as for every write.

### Fonts

```rust
CreateFont {
    source: FontSource,      // FontSource::{Sans, Mono, Math}, the renderer's own, or FontSource::Bytes(Bytes)
    fallbacks: Vec<FontId>,  // fonts made before it, tried in order for a character it lacks
} -> Made<FontId> | Refused(FontNotMade)

enum FontNotMade { Read(FontRefused), Fallback { fallback: u32 }, Unstored }
```

- **A font is made from a source: one of the renderer's own, or the bytes of a TrueType file** (`.ttf`, outlines of quadratic curves, or colour pictures in `CBDT`), which the program reads with the file capability. The render root reads the font's tables as it is made, in its turn, and refuses a font it cannot read, saying which table (`FontNotMade::Read`). CFF outlines (most `.otf` files), WOFF2, and variable fonts are refused for now, as are colour fonts of vector layers (`COLR` and `CPAL`) and `CBDT` in any form but the one Noto Color Emoji is written in (see *Colour glyphs*).
- **A font made from `Sans`, `Mono`, or `Math` shares the renderer's own:** its parsed font, its metrics' blob, and its glyphs in the atlas, which are keyed by the face they were read from, not by the font's id. Nothing is read, encoded, or generated a second time, so a program makes `Sans` with fallbacks of its own for the cost of the fallbacks.
- **The renderer carries two fonts, `Font::Sans` and `Font::Mono`,** open-licensed (SIL OFL), compiled in, so every program, browser or desktop, draws text with nothing to load. They are IBM Plex Sans and IBM Plex Mono, one family for both, which the owner chose from sheets of five candidates each, drawn by the engine.
- **The renderer carries a third font, `Font::Math`, for mathematics,** open-licensed (SIL OFL), compiled in: Libertinus Math, which the owner chose from a sheet of candidate math fonts, drawn by the engine. A program that sets an equation, a chat reply's LaTeX among them, needs letters in the styles mathematics distinguishes (italic variables, upright operators, bold vectors, script, double-struck, and Fraktur letters) and the symbols of its operators, relations, arrows, and delimiters, which IBM Plex lacks. Unicode encodes each of those letter styles as characters of their own, the mathematical alphanumeric symbols, so a math font is one face, regular and upright, holding them all: a math italic `x` is the character U+1D465, chosen by whoever sets the equation, never an italic face. `Face::resolved` maps every face of `Font::Math` to its one face, as it does a made font's. It is some 1.2 MB, TrueType outlines in `glyf`; the renderer reads its character map, advances, and kerning, and not its `MATH` table of stretched glyphs and constants, which this build does not carry: layout sizes delimiters and places scripts itself.
- **All three fall back to two bundled fallback fonts the renderer carries, Noto Color Emoji and then Noto Sans Symbols 2** (both SIL OFL), compiled in, so an emoji draws in colour and common monochrome symbols (geometric triangles such as `▾` and `▸`, bullets, dingbats such as `✗`, and keyboard marks such as `⌘`) draw as crisp MSDF outlines rather than missing-glyph boxes in any text in the renderer's own fonts, with nothing to load or make. Neither is a `Font` of its own: no text is laid out in them directly, only looked up in them. Noto Color Emoji is tried before Noto Sans Symbols 2 so colour emoji that also appear in the symbol font keep their colour pictures. A font made from `Sans`, `Mono`, or `Math` falls back to both as well, after the fallbacks its maker names. Noto Color Emoji is some 10 MB and Noto Sans Symbols 2 some 640 KB; a smaller emoji font, or one loaded where it is needed, is weighed in *Alternatives*.
- **`Font::Math` falls back to `Font::Sans`'s regular face before the emoji and symbol fonts.** Libertinus Math draws Latin, Greek, and the symbols of mathematics; prose set within an equation (`\text{…}`) may hold any character, and one it lacks draws upright in Sans rather than as a box. A font made from `Math` falls back to all three too, after the fallbacks its maker names.
- **A font's fallbacks are fixed as it is made, and are one level deep.** A character a text's font lacks is looked for in each of its fallbacks in turn, then drawn as the font's missing glyph. Each fallback's own face is what the font keeps: a fallback's own fallbacks are never tried, so what a font draws depends only on the fonts its maker named, and no chain of fallbacks can loop. The renderer's own proportional and monospace fonts have two fallbacks, its emoji font and then its symbol font, and its math font three: Sans's regular face, the emoji font, and the symbol font. Japanese, Chinese, and Korean fonts are many megabytes, and a program shows them by choice, so none is carried: a program that needs one makes it and names it as a fallback. Emoji are carried, though as large, because anyone writes them anywhere, Claude in a chat line among them.
- **A fallback that is not made, or is released, refuses the font,** naming its place in the list (`FontNotMade::Fallback { fallback }`). A fallback released later changes nothing about a font that named it, or about the texts laid out in that font: the font keeps what it needs of each fallback, its parsed face and its metrics' blob, as a text keeps its font after the font is released.
- **A font whose metrics would take the render root past its share of the budget for blobs is refused** (`FontNotMade::Unstored`, ADR-0042).
- **Shaping is simple:** each character is mapped to a glyph by the font's character map, advanced by its advance, with the pairs the font kerns kerned (`kern`, and pair adjustment in `GPOS`). That serves Latin, Greek, Cyrillic, and Han, kana, and Hangul text, which needs no joining. Scripts that join or reorder, such as Arabic and the Indic scripts, are drawn in their characters' plain forms until shaping is extended. So are emoji made of several characters, which a font joins by substitution (`GSUB`): a family joined by U+200D draws as its people side by side, a skin tone as a swatch after its hand, and a flag as its two letters.
- **Weights and italics are faces of their own,** each its own file. The renderer's own two fonts are four faces each, IBM Plex Sans and IBM Plex Mono in Regular, Bold, Italic, and Bold Italic, read lazily on first request from the process-wide font cache, each falling back to the emoji and symbol fonts; `Font::Sans` and `Font::Mono` name the family, and a run's `Weight` and `Slant` choose the face. Two weights and two slants are what text in a program asks for (a heading, a strong word, an emphasised one, code), so they are named cases, not a number on a scale no face carried here could follow.
- **A font an actor made is one face,** from one file, so a run in it is set in that face whatever weight and slant it asks for: `Face::resolved` maps every face of a made font to its regular, upright one, so the render root, `ReadMetrics`, and an actor's measure all look up the same face, and a bold run in a made font draws, and measures, as it would regular. A program that wants a made font bold makes the bold file a font of its own and names it in the run. `FontSource::Sans` and `FontSource::Mono` share the regular face of the renderer's own, and `FontSource::Math` its one face.
- **A text keeps every face it is set in,** its own font's regular face and each run's, from when it is made or written, as it kept its font before: a text set partly in a font released later still draws, and is written in it.

### Metrics and measuring

```rust
ReadMetrics { face: Face } -> FontMetrics::Read { own: Bytes, fallbacks: Vec<Bytes> } | FontMetrics::Refused(MetricsRefused::Font)

font::Metrics::decode(bytes: &[u8]) -> Result<Metrics, MetricsMalformed>
trait Faces { type Fallback: AsRef<Metrics>; fn metrics(&self, face: Face) -> Option<(&Metrics, &[Self::Fallback])>; }
text::lay_out(faces: &impl Faces, font: Font, size: f32, runs: &[Run], (wrap, align)) -> Result<Laid, Unheld>
text::measure(faces: &impl Faces, font: Font, size: f32, runs: &[Run], wrap: Wrap) -> Result<Measured, Unheld>
struct Measured { width: f32, height: f32, lines: u32 }
text::carets(faces: &impl Faces, font: Font, size: f32, runs: &[Run], wrap: Wrap) -> Result<Carets, Unheld>
struct Carets { lines: Vec<CaretLine>, line_height: f32 }
struct CaretLine { start: usize, end: usize, ends: Ends, width: f32, stops: Vec<Stop> }   // Ends::{Hard, Soft}
struct Stop { at: usize, x: f32 }
```

- **A font's metrics are a value, and layout runs on it.** `font::Metrics` holds the units per em, the line metrics, each glyph's advance, the character map, and the pairs kerned: all that shaping, the missing glyph, and laying a text out read. A read font is its metrics and its outlines; the outlines, and the fields generated from them, stay with the renderer, which needs them only to draw. `lay_out` takes the metrics of each face a text is set in and of its fallbacks, through `Faces`, so the render root, which holds every face it keeps, lays a text out to draw it, and an actor, which holds the faces it asked for, lays it out to measure it, with one function. A face whose metrics are not held is named (`Unheld`), never laid out silently in another, as a measure in the wrong face would be a box the text does not fit.
- **A font's metrics are answered as a blob the render root keeps.** Mail is decoded within the engine's `read_limit`, 1024 bytes by default, and a font's metrics are tens of kilobytes (IBM Plex Sans) to well over a hundred (a Japanese, Chinese, or Korean font), so they cannot be a piece of mail. When a face is read, the renderer's own two as the render root begins and each other as its font is made, its metrics are encoded once (`Metrics::encode`) and put as a blob (ADR-0042: `turn.put`), kept for as long as any font holds the face. `ReadMetrics` is answered with the face's own blob and each fallback's, in the order they are tried, and every answer for a face hands over the same blobs: nothing is read or encoded again. A font not made, or released, is refused.
- **`Metrics::decode` is pure and bounded, and refuses what is malformed.** It reads exactly what `encode` wrote, every count checked against the bytes left before anything is taken for it, so it holds no more than its bytes describe. Bytes cut short or left over, a character map whose groups are out of order or name a glyph past the font's, and kerning whose pairs or classes are out of order or listed twice are refused, as each would break a lookup. Kerning is held as sorted lists searched by halves, the shape it is written in, so a decoded font kerns exactly as the renderer's does.
- **Measuring a text is a pure function,** `text::measure`, which lays the text out with the same `lay_out` and answers its box, in the pixels of the frames it would be drawn in. Its width is its widest line's, trailing spaces left out, wrapped or not, so a box laid out around it shrinks to its text: a tooltip that wraps at 300 pixels and holds a phrase 120 pixels wide is 120 pixels wide. Its height is its lines times its own font's line height, regular and upright, ascender to descender and the gap after, which neither its runs' faces nor its fallbacks change, so a line holding a bold word stands where a line without one does. Alignment sets each line within the box and does not change it, and an outline does not change the box either, so `measure` takes neither: a rim draws up to the outline's width outside the measured box.
- **A text is drawn in exactly its measured box** by measuring it with the wrap width it is offered, making it with `Wrap::At { width: measured.width }`, and aligning it within that width. Every line fits the measured width, so its lines break at the same places they were measured at. A word wider than the offered width is left whole and measured wider than the offer, and wrapping at that may set together lines the offer broke apart: such a text does not fit what it was offered.
- **Each run is shaped in its own face.** A character its face lacks is looked for in that face's fallbacks, and two neighbours are kerned only when one face's own font set both: no font's table kerns another's glyph. So a bold word wraps at its own width, and a caret, a selection, and a press stand on its glyphs.
- **Where a caret stands is a pure function too,** `text::carets`, which lays the runs out with the same pens and line breaks as `lay_out` and answers each line as it is drawn: the bytes of the text the runs make together that it holds, whether it ends at a `\n` or where it wraps, and how far along it each character's boundary stands. A line that wraps holds the space it broke after, so a caret at its end stands at the next line's start, and its last place for a caret is before that space. So a text field finds its caret, its selection, a press, and a move up or down among the lines exactly as they are drawn, and a selected text its highlight, in its own turn.
- **An actor measures in its own turn, with no mail:** it asks each face's metrics once, the first time it meets a text set in it, decodes them, and measures every text it lays out from them. A text waits for every face it is set in, and its actor asks for all it lacks at once.

### Colour glyphs

- **A colour glyph is a picture, drawn in its own colours.** Its text's colour gives it only its alpha, as its placement's opacity does, and an outline draws no rim around it.
- **The renderer reads colour glyphs from `CBLC` and `CBDT`: a PNG for each glyph at one size,** which is how Noto Color Emoji ships them. The font's largest size is read, and of that table's forms only the one Noto is written in, 32-bit offsets (index format 1) to images that each hold small metrics and a PNG (image format 17); any other form refuses the font as unsupported (`FontRefused::Unsupported(Table::Cblc)`), never guessed at. A font that has both outlines and pictures is read as its pictures. The PNGs are kept, encoded, as the font is read, and each is decoded only when a text first needs its glyph.
- **A colour glyph is generated in the same job as a field,** at the same base size: its PNG decoded, each pixel's colour multiplied by its alpha, and shrunk from the font's size, 109 pixels to the em for Noto, to 48, each pixel the mean of those it covers, weighed by how much. Multiplied by its alpha, a clear pixel's colour, often black, never bleeds into the edge of what is drawn.
- **The glyph program draws a colour glyph by its own path,** told by the glyph's ink in its instance: the mean of 4 by 4 samples over the texels the pixel covers, each kept to the glyph's own texels, so a glyph shrunk to a chat line's size does not alias; that mean's colour divided by its alpha, decoded from sRGB to linear light, and drawn. A distance field is drawn as it always was.

### The atlas

- **The render root keeps one atlas,** an `Rgba8` texture shared by every text, of MSDF glyphs, each opaque in its alpha, and colour glyphs, each sRGB times alpha, side by side; a glyph's ink, kept beside where it lies, says which it is. It grows as glyphs are added, up to the GPU's longest side. A glyph is keyed by its face and its glyph number, so a bold glyph is never drawn from the regular one's field, and is generated once at one size, 48 pixels to the em, from which every size is drawn.
- **A glyph is generated in a job** (ADR-0043: a compute job), from its outline or its picture, off the render root's turn, and written into the atlas once its job finishes. So no `Render` waits on a glyph. A batch's pictures' PNGs go to the job as one blob, as bytes between actors are (ADR-0042).
- **Every size, and every outline, comes from one glyph.** The glyph program reads the distance to the glyph's edge and draws the edge at the text's size, and the outline at a second distance.
- **When the atlas is full, glyphs no text has drawn the longest are dropped,** and generated again when a text needs them.
- **Standalone glyph atlases (`CreateGlyphAtlas`) reuse the same atlas primitive as immutable textures.** A shader that samples glyphs directly on the GPU (such as procedural typographic canvases, terminals, or post-processing effects) asks `CreateGlyphAtlas { face, chars }` with any UTF-8 character set as a blob. The renderer resolves each character against the face and its fallbacks, generates deduplicated fields off-turn through the same `GenerateGlyphs` job at `48` pixels to the em, packs them with the same shelf `Atlas`, uploads one immutable `Rgba8` `TextureId` owned by the caller, and answers `GlyphAtlas` with its dimensions, MSDF range, font line metrics, and a bounded `Bytes` blob of `GlyphEntry` records in request order. Keeping shader-owned atlases separate from the live shared text atlas decouples custom shaders from the main atlas's growth, repacking, and eviction lifecycle while keeping the renderer the sole authority on font parsing, MSDF generation, and packing.

### Where it lives

- **In `aethereal-render`, in two modules:** `font`, which reads TrueType into metrics and outlines or pictures, maps and kerns characters, encodes and decodes metrics, generates a glyph's MSDF, and shrinks a picture, as pure functions; and `text`, which lays out and measures texts as pure functions, and keeps texts, placements, fonts, and the atlas. Nothing here is behind a feature: every program with a renderer draws text. An actor that measures depends on `aethereal-render` for `Metrics` and `measure`, as it does for the kinds it mails the renderer.

## Consequences

- **Any program draws text in one ask and one placement,** ordered with its own drawing, on desktop and in the browser alike. ichor drops its bitmap console pass, and the dev overlay draws with this.
- **Text stays sharp at every size and under scaling,** and an outline costs nothing, so a damage number over the painted world is readable.
- **Emoji draw in colour in every text in the renderer's own fonts.** Every engine's binary carries the emoji font, some 10 MB, in the browser too, and the render root holds its PNGs, as much again, from its start. A colour glyph is soft at sizes far past 48 pixels to the em, as its picture is shrunk to that size once.
- **The renderer grows a font reader and an MSDF generator.** They are pure functions, tested on their own, and the render root only keeps their results.
- **MSDF is slightly softer than a glyph rasterised at its exact size at the smallest sizes,** around 12 to 14 pixels. Whether a console line reads well enough is judged on samples before this lands.
- **A text whose glyphs are new is answered a frame or so after it is asked for.** Text already on the screen never waits.
- **World text is a program's work for now:** it projects, and moves, each label.
- **A program lays out around its text in its own turn,** measuring each text as the renderer will lay it out, from metrics it asked for once per face.
- **A font's fallbacks are its maker's,** fixed and one level deep, so no actor changes another's text, and a measure is of the text the renderer draws.
- **Follow-on work this leaves open:**
  - placing a text at a point in the world, through a matrix the program hands the renderer (a change to ADR-0048's rule);
  - sizes mixed in one text, and weights other than regular and bold;
  - shaping for scripts that join and reorder, and for emoji joined by substitution;
  - CFF outlines, WOFF2, and variable fonts.

## Alternatives considered

- **A separate text actor.** Its placements would be ordered with the program's own only where the program's list calls it (ADR-0055), and every text field would be two actors exchanging mail.
- **A library a program uses to make glyph meshes itself.** Every program would keep an atlas of its own, and text would not be shared.
- **Bold and italic drawn from the regular face,** emboldened by widening each glyph's edge in the field and slanted by shearing its quad. No file is carried, but the strokes thicken unevenly, counters fill at small sizes, a slanted roman is not an italic, and a measure would have to model what the glyph program does to each advance. The faces are a few hundred kilobytes each, beside the emoji font's ten megabytes.
- **A run's face as a font id, one font made by an actor for each face.** Every program would make the same six fonts before drawing a strong word, and a run in `Font::Sans` could not be bold.
- **Fonts and shaping in a crate of their own.** No second user needs them. A module moves to a crate when one does. Measuring adds none: an actor that measures already depends on `aethereal-render` for the kinds it mails the renderer.
- **A font's metrics as mail.** Past the engine's `read_limit` for any font, and many times past it for a Japanese, Chinese, or Korean one.
- **The renderer measuring a text when asked.** A round of mail for each text, so an actor laying out a screen waits a turn for each size, where it needs them all in the turn it lays the screen out in.
- **Metrics encoded at each ask.** Tens of kilobytes encoded and put again for every actor that asks, where one blob serves them all.
- **Fallbacks one list for the render root,** `FallbackFonts { fonts }`, set by any actor, the last list sent replacing the one before. One actor's list changes every other actor's text, a text's fallbacks change under it as the list does, and a measure could not know which list a text will be laid out with.
- **Fallbacks followed to their own fallbacks.** What a font draws would depend on fonts its maker never named, and a chain could loop.
- **Kerning held in hash maps, rebuilt as metrics are decoded.** Their order is not their written order, so a decode would rebuild every map; sorted lists are the shape written, and are searched by halves in a few comparisons for a pair.
- **Coverage rasterised at each size.** Crisper at the smallest sizes, but each size is another set of glyphs, scaling and rotating re-rasterise, and an outline is another raster.
- **Fonts baked into atlases ahead of time.** Simple, but only for glyphs known when baking; chat, names, and Han text are open sets.
- **A text that holds its own position.** Moving it would lay it out again, and one text could not be drawn in two places.
- **Text at a point in the world, projected by the renderer through the camera's uniforms.** One write of the camera's matrix would move every label, but the renderer would read a camera's layout, which ADR-0048 rules out. It is left for later, as screen pixels are simpler to reason about.
- **Text drawn immediately, said again each frame.** Most text changes rarely, and a counter that changes each frame is one write a frame either way.
- **Colour glyphs of vector layers (`COLR` and `CPAL`).** Version 0 draws each emoji as outlines stacked in flat colours, which the field generator already reads; version 1, which Noto ships, adds gradients, transforms, and blending, a renderer of its own. Either draws sharp at every size, but each emoji is many fields or a rasteriser beside the field generator, where a PNG is decoded and shrunk in a few lines. Pictures are the simplest that works; layers are worth it if large emoji are drawn often.
- **Emoji loaded where they are needed, from a file the program names.** No binary would carry 10 MB it might not draw, but every program that shows text from people would make the font and name it in every style it draws text in, a browser could not show emoji without fetching a file, and one forgotten would show boxes. Carried, every text draws them.
- **A smaller emoji font, made from Noto at a size near 48 pixels to the em.** A few megabytes, where the renderer shrinks every picture to 48 anyway, but it is a font changed by a build of its own, where the renderer's fonts are copied unchanged from their releases.
- **A second atlas for colour glyphs.** The one `Rgba8` atlas already holds four channels, of which a field uses three; a glyph's ink in its instance tells the program which it reads, so one texture, one bind, and one packer serve both.
- **Math letters drawn from faces, an italic `x` as `x` in an italic face and a bold one in a bold face.** Script, double-struck, and Fraktur letters have no face to come from, so they would need fonts of their own, and an equation copied out of the program would lose its styles. Unicode's mathematical alphanumeric symbols carry each style in the character, which one face draws and any reader keeps.
