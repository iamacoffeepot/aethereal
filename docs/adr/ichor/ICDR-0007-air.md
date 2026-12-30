# ICDR-0007: The air is one field, which shaders and rigs read alike

- **Status:** Proposed
- **Date:** 2026-12-26

## Context

ICDR-0001 leaves the wind to a record of its own, and asks that hair in the rig and grass in the shader read the same one. Grass, hems, and hair are to answer one field to whoever dashes by, for under 0.15 ms of the GPU, at no cost of the CPU for each blade, and with nothing of the brushwork moving over its surface.

## Decision

- **The field is a function of a place, and not a texture.** `Air::at(place, wakes)` of `aethereal-ichor-rig` is a wind, four waves of a gust, and at most eight wakes. The shaders' module `air` sums the same from one uniform of 480 bytes. The rig's crate has it because it is `no_std` and a rig is to read it; the numbers of the waves cross in the uniform, so they are written once.
  - A test runs `blowing` on the GPU beside `Air::at` at 4096 places with eight wakes, to 1 mm a second.
- **The wind carries its gusts.** Each wave keeps a direction of its own in the world, and its phase goes on by how far the wind went across it. A wind that turns about therefore turns where the crests go, and makes no place jump. Gusts laid along the wind itself would be swept over a far place in one frame as it turned.
  - A gust never blows backward: the waves' shares sum to one, and a wind's `gusts` is at most 1.
  - A wind blows at most 40 m/s, a hurricane's. One that is faster, or not a number, is logged and dropped, as the phases it would carry on never come back from what is not finite.
- **Time is the stage's own**, which it takes from each `Tick` at its scale (ICDR-0001), so a paused stage's air stands still. Easing and phase are worked out exactly over a tick, so the air is the same at any frame rate.
- **A wake is a line and not a point**: from where a body is to a tail that follows it with a lag of 0.35 s. How fast its air goes is the line's length over the lag, so one place kept from frame to frame gives the wake its length, its strength, and its dying away. It drags the air along and pushes it aside, to 0.9 m from the line.
  - The stage feeds each entity's from the `Footprint` its performer already tells, so nothing is asked of an author and no mail is added. The eight fastest are sent. A body under 0.15 m/s has none, so that a breath stirs no grass.
  - A wake does not know how high a place is. Someone on a bridge would stir what grows beneath it.
- **A material says how far it sways**, `sway_meters`, and a ribbon goes by the square of how far along itself a place is. The root stays. A solid has no such place, and never moves, so one material does for the leaves and the mass of a crown.
  - **A place goes across its ribbon and is drawn back along it**, by the way the ribbon runs there (`flow`). A push that is only added draws out whatever leans with the wind or lies along it, as most of a crown's leaves do.
  - **`sway_meters` is at most six tenths of the length of the material's shortest ribbon.** Every ribbon then stays within an eighth of its length, whichever way it lies and in any wind. A test holds that of the shader, and an author holds each scene to the six tenths. So grass of many heights is of several materials: a meadow's blades of 4 to 22 centimetres are of three. The stage does not check it, as a form's ribbons are the author's to measure.
  - The bend is in `skin`, which every pass calls. A blade's shadow, its line, and its paint cannot part.
  - It moves the place in the world and not the place at rest, by which paint is laid (`RestPoint`), so brushwork does not swim.
  - A normal stays as it was. A blade bowed far is lit as if it stood.
- **`SetWind` is mail to the stage**, apart from the mood. Until it comes the wind is still. The air is bound at group 2, binding 3, and `Share` hands it out as `SceneBindings::air`, so grass, water, or canopy that a root of the world's own draws blows with the rest.

## What it costs

At 1920 by 1080, from 6.2 m, a meadow's grass takes 0.068 to 0.086 ms more when it sways in a gusty wind with all eight wakes than when it stands stiff, over the shadow, the census, and the surfaces together. That is five of six readings, each the middle of nine, taken in turn with the stiff one; in the sixth the stiff one was disturbed. The bound is 0.15 ms. It is the cost of 1,500 thin tufts, and grows with the vertices that sway. No test holds it.

## Consequences

- Grass is bowed by the wind and parts beside who runs. A picture with no wind and nobody moving is what it was.
- The shadow's program binds the rows of a material too, which it did not.
- **Hair, hems, and scarves do not feel it yet.** They hang on the rig's chains, and `Rig::step` is to be handed an `Air` and its wakes. Until then only what grows answers whoever dashes by.
- Soles, slashes, and the ripples of a focus do not stir it. Each is one more kind of wake, to be added with the first who makes one.

## Alternatives considered

- **A texture or a grid of velocities**, scrolled about the eye. It holds any number of stirrings and lets them mix, and needs a compute pass, a readback or a second copy for the rig, and a choice of cell. With eight wakes the sum costs less than the pass would. It is worth taking up again if a scene needs dozens.
- **A wake with a velocity and an age of its own**, dropped behind a body every so often. It would curve with a path, and needs a list that grows and a rule for what to drop.
