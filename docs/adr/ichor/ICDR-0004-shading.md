# ICDR-0004: How a scene is painted

- **Status:** Proposed
- **Date:** 2026-12-25

## Context

ICDR-0001 fixes the passes, the mail, and the two actors of `aethereal-ichor-render`. It leaves open how a fragment is painted, and how the world's own light and its repeated pieces come in later without a shader being rewritten.

## Decision

- **A fragment is a `Dab`**: its place at rest and in the world, its normals, the way its strands run, its traits, and its pigment. Each vertex and fragment stage makes one by the same two functions, `between` and `dabbed`, so the four passes place and turn a surface alike. A sheet is drawn with no culling, and its normals are turned to the eye.
- **A medium is a branch of one function, `reflected`**, by the row's `medium`. Light a surface reflects is held to 1 there, and emission is added after.
- **The light from all around is one function, `indirect(WorldPoint, normal)`**, and nothing else in the package says what it is. Now it evaluates four numbers for each colour channel, the first two bands of spherical harmonics, which the stage writes from the mood's sky and bounce. Probes placed through a scene replace the body of that function and add their bindings to group 2. No medium changes, as each already asks by place and normal.
  - The price is that a mood lights a cave and a meadow alike until then. The alternative, a trait of a probe with one implementation, would be a shape guessed from one user.
- **An instance has a pose of its own.** The vertex stage reads `palette[instance · bones + bone]`, so one placement draws many of a stone, a trunk, or a leaf cloud, each posed by its own bones, from the media and brushwork that a character has. A palette of rigid poses is what an instanced kit needs, and no shader is added for one.
  - No mail enters many of one form yet: a placement is `Drawn::Count(1)`. What enters a kit is the world's piece to add. Until then each landmark is an entity.
  - An instance costs 32 bytes and a bone, where a world that only places and never turns would need 16. It is the price of one vertex stage.
- **A stage draws where its `StageTarget` says**, on a window or into a texture of its own size and format, and the passes are the same. `CreateFrame` ends on one or the other, and every performer joins the frame that was made (`Frame::Main` or `Frame::Texture`), so nothing else in the package knows which it is.
  - A stage in a texture subscribes to no window and takes no window's main frame, so a host sets its picture in a pane beside others. It answers `OutputTexture` with the texture's id once its frames are made, as `Share` is answered, so nobody polls for it.
  - Dressing of another root's is not drawn there, as the renderer draws a texture's frame from its maker's list alone (ICDR-0001). What stands in such a stage is what is entered in it.
  - **`Resize` draws it into a texture of another size, with no frame of nothing between.** A placement joins the frame it was made for (ADR-0023), so the main frame is made again beside the last, and every performer places what it draws in it while it is still drawn in the last. The programs, effects, uniforms, and the key light's shadow are of no size of the picture's, and stay.
    - The swap is at the first `Tick` after the last performer is ready, as an entity's is (ICDR-0001): the performers' lists, the camera's shape, and the release of the last frame are all on that `Tick`'s chain, so no `Render` falls among them. The new texture's id is answered there too. The last texture stays as it was last drawn wherever it is placed (ADR-0025), until whoever shows it places the new.
    - It waits for a `Tick` and not for the stage's time, so a paused stage is resized too, and nobody in it moves. The stage tells its performers of the swap before the `Advance` of that `Tick`, so what they pose at it is for the new size.
    - One size is made at a time, and only the last asked for waits after it. A frame made as another size waits is released with nothing placed in it, and its askers are answered with the texture that comes. Once performers place in a frame it is swapped in before the next is begun, so a pane that is dragged is drawn as it goes.
    - A form being made is placed in the new frame too, and swapped in with it. Were it left for the `Tick` after, a stage resized at each `Tick` would place it again each time and never draw it.
    - A size of no pixels, or one the renderer refuses, is answered `Output::Renderer`, and the picture stays as it was. A stage on a window follows its window, and answers `Resize` with it.
  - `Rgba8Srgb` is what a program that samples the picture wants. In `Rgba8` the bytes are the same, and are read as they are.
- **What a world draws by itself joins by type.** River water, strokes of paint that come and go, and canopy cards are dressing (ICDR-0001: `Share`). They import the package, so they are lit, shadowed, and inked over as the rest is.
- **Every expression that shows is drawn, whole.** A bake puts all solids of one layer in one part, and an expression moves a run of vertices in each solid it names, so a blink of lids, lashes, and brows is many runs. The runs that show are storage, made with room for every run the part has. Nothing is left out, so there is no bound to pass and no part of a face that stays behind.
  - The price is a walk over the runs that show, for each vertex in each pass that draws it. An expression at rest costs nothing.
  - It is the fifth storage buffer a shaded program binds, of the 8 that WebGPU promises a stage.
- **What shines off a surface is apart from its paint.** `reflected` answers a `body` and a `shine`, each held to 1. `Surfaces` adds them and holds the sum to 1. `Veils` thins the body by the veil's cover and leaves the shine whole (ICDR-0001), so clear glass is not matte. The grazing light is the body's, or sheer cloth would have a bright edge that its cover does not account for.
- **A sole's dark ends a third of its length above it.** It falls on the ground, which on a slope rises beside the foot, and fades from a tenth of the sole's length to three tenths. So a foot does not shade the shoulders over it, and the top of a low boot takes a little of its own sole's dark.
- **What a sitter is made of is painted by the hand's own modules**, skin, eyes, hair, and cloth, each in a file of its own, in the mood's `Hand` of three lights. A pencil runs along the hair by the flow the baker says (ICDR-0002).
- **Ink is drawn where depth breaks too**, and not only where one entity ends: a sleeve before a waist, or a jaw before a throat. A break is what is left of the depth past an even run over three pixels, so a floor seen aslant has none.
- **A solid's far side is not drawn, and a sheet's is.** Shading both sides of closed surfaces was about half of what a crowd costs. It takes a program more for each of the two passes that draw them.
- **Nothing is black.** The world's media are raised to their mood's `floor`, a dark of the mood's own colour, so a shadow keeps a hue. What the hand paints of a sitter is lifted by its own pigment instead.
- **The key light's shadow keeps still.** Its reach grows in steps, and its middle lies on whole texels. A shadow still takes other texels when what casts it moves, so its edge can differ by a texel, though the paint inside it does not move at all.
- **No draw is left out for being out of sight.** The GPU clips it. A stage of many entities would want it, and the bounds the stage is told are what it would test.

## What is held by a test

The tests draw on a Vulkan adapter, and those that compare pictures end early on a machine with none.

- In each mood no pixel of a figure with a veil and a lantern has all three channels under 16 of 255.
- A ball in each of six media, and the eye with it, moved a metre: no channel of any pixel changes by more than 1 of 255.
- A lineless edge before a shaded inked surface draws no line, a shaded edge has from 95 to 105% of the mood's full line before a shaded wall and before a sunlit one alike, and a shaded ground of material 0 draws one against bare paper.
- Two veils entered in either order make the same picture, to 1 of 255.
- A veil of `Gloss` at cover 0.6, 0.3, and 0 has a highlight at least 0.85 as bright as an opaque one's, which is itself half as bright again as cloth.
- The shader's `skin` and `DualQuat::blend` followed by `::point` put 4096 points within 0.01 mm of each other, with bones on either side of the sphere of quaternions, and `unpack_direction` agrees with the baker's.
- Beside a planted sole the ground's dark is half gone within 0.6 of the distance it takes beside one whose heel has lifted, and is half as dark again. A shelf 0.3 m over a planted sole is not darkened.
- One expression of twelve solids moves all twelve, and so do twelve expressions of one each.
- A ball's shadow falls away from the key. A glow lights where its bone has taken it and not where it was at rest, and the picture is what it was once its entity leaves. A shaded side is bluer above than below under the Rembrandt sky. A mood half turned lies between the two, and arrives. As a turn begins and no time has passed, no channel changes by more than 1 of 255, in the middle of another turn too.
- Skin in shade is redder than its own colour, cloth of fine folds varies less than half as much as what is shaded by its own normals, and what glows brightens the paper beside it.
- On a ball of cloth, hair, and skin the line along the sunlit edge is under 0.6 of the shaded edge's. Hair between two locks that lie over it is darker than with neither. A head turned half about is still light toward the key. A candle lights what is 0.6 m farther above it less, and the day does not.
- No `Render` falls inside a swap, nor between a new ground and the feet planted on it, by the engine's record of its turns. The first frame of an entity on a slope at 144 hertz has its soles within 0.5 millimetres of it.
- A figure on a stage in a texture is the picture that a window's shows, to 1 of 255, in either format of bytes, and the window stays blank.
- The renderer accepts both frames, and refuses one whose `Inked` reads the four-sample depth.

All of this ran on a native Vulkan adapter. No picture has been read back in a browser or on the headless chassis yet.

## Reinvented or library gaps

- `aethereal_render::noise` has noise in a plane and not in space, which brushwork at rest needs. The package has its own, for one user. A second user would move it there.
- `Fronting::hand` was private, so that no crate but `aethereal-render` could test what it draws. It is public now, and `Handing` with it.
- `wesl` takes a package's name from its crate, and refuses one with a hyphen, so the build script names `aethereal_render`'s modules itself.
