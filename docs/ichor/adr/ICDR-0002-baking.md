# ICDR-0002: How a form is baked

- **Status:** Proposed
- **Date:** 2026-12-25

## Context

ICDR-0001 fixes what crosses between Ichor's crates, and leaves how each works inside to a record of its own. This is the baker's: how `aethereal-ichor-mesh` turns a `Form` into the vertices of a `BakedForm`.

What decides its shape:

- **The same document is the same bytes on every host** (ICDR-0001). Every order and every rounding is the crate's own.
- **A bake is cut into slabs** (ICDR-0001: `BakerConfig::slab_cells`), so no pass may do more in one call than its slab has room for, sorting included, but for the few steps that Consequences names and bounds.
- **A distance costs microseconds.** It is worked out from every node of the solid, about 3 µs over 399 nodes, and a head's strokes make the field steep all over (`Field::steepness`), so cells far from any stroke are looked at too.
- **Cloth and wings are thinner than a cell.** As a solid shell a cape needs cells finer than its thickness, and its hem comes out in steps.

## Decision

### 1. A solid is one vertex a cell, in passes

`Extraction` finds every finest cell the surface may pass, puts one vertex in each, and joins the four about each crossed edge (surface nets):

```text
Search ─> Corners ─> Crossings ─> Spots ─> Follow ─> Merged ─> Faces ─> Finish
```

- **Search** halves the cube that holds the lattice, and lets go of each half whose middle is farther from the surface than the half reaches, times the field's steepness.
- **The lattice stands at the origin of rest space**, not at the solid's box, so a solid is cut alike wherever its box begins.
- **Order is the cells' own.** A `Place` is a cell's three coordinates with their bits interleaved, so any cube that halving makes is one run of cells. Vertices are numbered in that order, and a lookup is a binary search. No hash map is used.
- **A vertex goes to where the planes of its cell's crossings meet**, sought from their middle by a fixed sixteen steps, then settled on the surface by the field's slope, and is kept in its cell. A crease or a hem edge stays sharp. An exact solution would run off along a flat surface.
- **Weights are read at the vertex** from the field (`Field::sample`), so they are as smooth as the field's own. Nothing is guessed from a distance to a bone.
- **What the shader reads beneath the surface is read from the field**: `mass_normal` from its slope 16 mm to each side, and `flow` along the limb. `crest` and `crevice` are how far the surface bends away or in, from its distance at eight places about it, 8 mm off along the broad form. Four, along the grain and across it, would read a narrow fold twice as deep aslant of the grain as along it, and a crease that curves down a cheek would darken with no change of shape. They are not read above and beneath the surface: a stroke lifts the field there as much as at the surface, so a brow or a mouth line would read as flat.

### 2. A field is narrowed to where it is asked

`Field::within(region)` gives a field with only the nodes that can matter in a box, and whose distances and samples there are equal **to the last bit**. A join whose other side is farther than its blend all through the box is that side alone, and a stroke that does not touch the box is not there. `Nearby` keeps one for each cube from the lattice's down to eight cells, and as every pass goes in the order of the cells, only the last few are made again.

This answers the steepness too: a stroke makes the field steep only in the cubes it touches. A head with 40 strokes, whose steepness is 21, bakes in 1.13 times what it takes without them.

The bounds behind it are widened for rounding, since a node let go in one cube and kept in the next would open a crack. A test holds narrowed fields to whole ones over 8,000 boxes.

### 3. Halving is merging, and has no seams

`Detail::halvings` is met from the fine side. Every surface cell is cut at the finest size, and then eight halves become one where a single vertex speaks for all of theirs: they lie within a quarter of a finest cell of its plane, their normals agree within 18 degrees, **and both hold again of where each expression moves them**; no weight differs by more than a sixteenth, and they have one material, ink, and pigment.

Without the expressions a place that is flat at rest would be merged first and shaped after. A 20 mm lump raised from a slab cut at 4 mm was 1.9 mm off its surface unmerged, and 12.8 mm off after three halvings. It is now 1.9 mm off at every number of halvings.

A cell halves six times at the most (`Detail::MOST_HALVINGS`). All that is in a flat coarsest cell is compared at once, some 4096 vertices there, and a coarser cell saves next to nothing.

**A solid may do without some of the halvings** (`Solid::spared`). Every surface cell is cut at the finest size first, so what costs is the finest size and not what is merged after, and a sleeve cut as finely as an eye is most of a figure's triangles. What is spared is said by whoever authors the form, as only they know that nobody looks at a boot.

No vertex is moved and nothing is asked of the field again. A face goes from the leaders of its corners, so cells of two sizes meet with no crack and no rule about neighbours. Where merging would fold a triangle over, what folded it is taken apart again.

### 4. An expression is followed

Every vertex is followed before any is merged away, and the moves of those that are left are the `Delta`s. A vertex follows the surface as its distance turns evenly from the neutral's to the expression's, by the slope of the field between them. The nearest point of the last surface may be on the other side of a lid or a lip, and this one is not. A vertex whose distance has the same bits in both fields stays without a step. The two fields are narrowed side by side, and where they are alike in a cube (`Field::is_alike`) all of its vertices are passed over at once, so an expression costs what it reaches and not what the figure has. One that finds no place refuses the bake (`Unsettled`), and is not left hanging.

### 5. A ribbon is swept

- **A `Lock` is a closed tube, and a `Sheet` is one layer.** The sheet is the double-sided thin primitive: it has no thickness, its front faces `outward`, and its `Layer` is `Sheet`, which is drawn with no face culled. The shader turns the normal to whoever looks.
- **A section is carried along the spine by two reflections from one ring to the next** (the double reflection method), and what is then left to turn to the next station's `outward` is turned about the spine, eased in and out. `Form::check` refuses an `outward` along the spine at a station; between two of them, one drawn straight from the first to the second may still come to lie along it, and the section would shrink to a line there. This never does.
- **A vertex says how far across its ribbon it is**, from 1 at one edge to 255 at the other, and 0 on a solid. It is `wash`'s third number, and how far along it is, the fourth. Together they are the ribbon's own two directions, which strokes on a lock of hair are drawn by (ICDR-0004). No place or normal can give them: a pencil line measured from the origin of rest space slides 28 mm for one degree of the normal at a head's height.
- **It is swept a span of its spine at a time, and then a ring at a time**, across as many slabs as that takes.
- **Rings stand closer where it bends**: no more than 15 degrees of turning, or two coarsest cells, from one to the next, and at least four from one bone to another.

### 6. The ground is `Heights`' triangles

`GroundBake` draws the two triangles that `Heights::cell` gives for each cell, and shares a vertex between cells of one material. Its pigment and its ink there are the mean of those cells', each colour weighed by its cover, so a path fades evenly into the grass and does not step from cell to cell. Two materials keep the line between them.

### 7. The baker

- **An asker has one `Bake` and one `BakeGround` at a time.** A newer one ends the last of its kind, which is answered `Interrupted`.
- **At `EachTick` one slab is made a `Tick`, whatever is being baked**, the oldest bake first.
- **A worker reads and checks its document in its first slab**, apart from the steps.
- **A bake that is let go is interrupted and told to stop.** An interrupt reaches only a turn in flight (ADR-0072), so each alone would leave a worker behind.

## Consequences

- A solid costs what its finest cells cost, however few vertices are left. Another halving takes about four times as long. **For a figure of about 100 nodes at 2 mm, 3.3 s on one thread**, and 12 s at 1 mm.
- A slab of 4096 cells takes some milliseconds, 20 at the longest on that figure, and the last one also writes the bytes. A browser wants fewer cells: `BakerConfig`'s default is for a host with a crew.
- **A few triangles in creases narrower than a cell face away from their vertices' normals**, 24 of 127,202 on that figure, where two sides of a crease share a cell. The mesh is closed all the same. A finer detail moves them.
- A solid thinner than a cell may have holes that go through it. Its author draws it as a `Sheet`.
- A sheet's triangles are as wide as its author's profile, which is not cut finer.
- `Field` gains `within`, which every implementation must hold to the last bit.
- **An expression costs what it reaches.** On that figure a blink adds some 30 ms at the most to 3.3 s, 50 of them 1.5 s, and a breath that swells the chest and moves half of the figure's vertices 0.8 s.
- **Following every vertex finds more to refuse**: one that would have been merged away can be `Unsettled` too.
- **An expression that opens what is all but shut turns triangles over about its rim, and nothing says so.** A mouth carved as a slit 4 mm high and opened to 24 mm, cut at 2 mm, has 146 triangles, 41 mm² of its 176 cm², that face away from their normals, and a pass that culls back faces shows them as holes. The lid of the figure's blink has 6, 0.8 mm². The skin that was where the mouth now is has nowhere to go but into the lips. Merging adds none. An author models such a mouth part open, and gives it an expression that shuts it and one that opens it wider. A tool can count them, as the baker's tests do.
- **An expression moves vertices and makes none.** A hollow sealed inside a solid at rest cannot break through its skin, nor a hole close up: both change what is joined to what. A mouth that is to open is carved open at rest, however little.
- **These steps do not end with their slab.** Their longest, measured on one thread:
  - Memory given out, copied, and given back as one pass hands on to the next: up to 5 ms for the figure of 100 nodes in slabs of 512 cells, where the median slab takes 0.1 ms.
  - A finished solid or ribbon added to its layer: 6 ms for a sheet of 125,000 vertices.
  - One span of a spine, of up to 65,535 rings, and one ring, as wide as its author's profile.
  - A flat coarsest cell, compared once for each expression that moves it. With 64 finest cells a side, and every expression moving all of it: 1.2 ms for one, 4.5 for 20, and 12 for 60.
  - The last slab, which writes the bytes of every layer.
- **The moves of a solid are held until it is finished**, 32 bytes for each vertex that each expression moves, those that merging leaves out among them. Each expression's are counted as it is done being followed, at the 16 bytes a `Delta` has on every host, and past a mesh's own bound the bake is refused `TooLarge` there and then. So they take twice that bound at the most and one expression more, and a figure is refused whose moves would have come under the bound only once merging had left some out.

## Reinvented or library gaps

- **A box grown to hold a point** (`part.rs`: `including`). *Different meaning*: `Aabb::union` takes `f32::min`, whose answer between `0` and `-0` is the host's to choose, and a bake's bounds are part of its bytes.
- **Three-dimensional Catmull–Rom.** *One user*, as ICDR-0001 lists.
- **Octahedral directions** (`pack.rs`). *One user* on the CPU; the shader's side is `render`'s, and `unpack_direction` is what it is held to.

## Alternatives considered

- **Marching cubes.** Makes about twice the triangles, many of them slivers, and rounds off every crease.
- **An octree cut from the top, coarse cells first.** It must find detail it has not looked at, keep neighbours within a halving of each other, and stitch the sizes. Merging sees everything first.
- **Quadric error simplification of the finished mesh.** Its queue is in an order that rounding decides, and each collapse must weigh skin, paint, and expressions.
- **Never merging what an expression touches.** Simpler, but a breath would leave the whole chest at its finest cells. Asking whether the moved vertices still lie in one plane keeps the figure at 65,077 vertices with the breath or without it.
- **Skipping cells by the whole field's steepness.** A finely marked face would skip almost none.
- **A thin solid shell for cloth.** Twice the vertices, stepped hems, and two sides that meet through each other as it moves.
