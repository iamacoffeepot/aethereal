# ICDR-0003: How a character moves

- **Status:** Proposed
- **Date:** 2026-12-25

## Context

ICDR-0001 fixes what crosses between Ichor's crates, and leaves the gaits and the rig's inside to a record of its own. This is that record: how `aethereal-ichor-rig` turns an `Intent` and a `Ground` into the moves of a form's bones, 120 times a second.

What decides its shape:

- **A step reads nothing but the rig, the intent, and the ground**, and the same calls give the same bits on every host.
- **A frame is drawn between two steps**, and what is locked must be locked there too: a foot to the ground, and a hair's root to the skull.
- **No pose is authored.** A `RigSpec` names legs, a look, and chains, and gives no clip to blend from or to. What goes with a stride is told by its ends (section 6).
- **A planted sole is held within 0.5 mm at three points**, on a slope as on the level, and a leg nearly straight at rest reaches no foot lower than its own.

## Decision

### 1. A bone has a turn from rest, and a move that follows from it

A bone's move takes rest space to world space, so it is the palette's entry as it stands. Its turn is in rest space and in its parent's. A form's rest rotations say which way a bone's axes point, and the rig reads none of them.

A leg's four bones and a chain's have no turn of their own: a leg is solved from its foot, and a chain from its beads. A chain's first bone has its parent's move, bit for bit.

`Rig` keeps two `Moment`s: place, facing, turns, and what each foot does. A frame mixes the two and solves the legs of what it has mixed. A foot that stands is the same in both, so it is the same between them. One that leaves the ground, or lands, is drawn less and less, or more and more, as the ground has it, so the end of one step and the beginning of the next are one picture.

### 2. Everything eases by one rule

Velocity, heading, height, lean, look, expression, and what a refit leaves over each go to their goal as a critically damped spring, worked out in closed form (`Easing`). An intent moves only the goal, so a change of mind is never a jump. This is what inertialization is for, and here it has nothing else to do but carry what a new form leaves over. The body's height is the one thing that cannot wait for a spring, as its legs need it, and section 4 has a rule of its own for it.

- **Velocity is the spring, and not place.** The acceleration then has no step in it, nor has the lean, which is the acceleration over the earth's pull, up to 18 degrees.
- **Where the body will be is known.** The spring has a closed form, so a foot's landing place is worked out once and stands still until the intent changes.
- **No finite number spoils it.** Its speed is held to 100 m/s, whatever an intent or a push asks, and what it looks at to 1000 km. The heading is kept within one turn, so one who has circled for hours turns as finely as at first.

**The body turns no faster than its feet follow.** Its heading goes at most 1 radian from where any foot that stands points, less how far that foot points outward at rest. A foot on its way down to a place that is settled counts as standing there, or the body would turn away from it before it lands. A turn about in place so takes several steps, and an ankle is not wrung: a foot that stands is at most 58 degrees from the body in place and up to 2 m/s. When the mind changes again within a quarter of a second at speeds up to 5 m/s it is up to 71 on the level and 80 on a slope, for a step or two, where the body is already turning as the foot lands.

**One who turns on keeps to the side it turns to.** Where what it is to face is within 60 degrees of straight behind, the body goes on the way it was turning, and not the shorter way back. A foot is set down turned the way the body is to go on, up to 0.6 of a radian past where the body faces as it lands, so each step makes room for more of the turn.

### 3. A foot plants, rolls, swings, and lands

```text
Planted ─> Rolling ─> Swinging ─> Landing ─> Planted
```

- **Planted**: a `Print` has the forefoot pitched about its ball until the toe is on the ground, then the rest of the foot about the ball's joint until the heel is. On a plane neither pitches. Over a crease the foot hinges, and its bones stay joined.
- **Rolling**: the heel lifts 30 degrees over the ball, all of it by 0.7 of the roll, and the forefoot stands. `load` falls from 1 to 0.
- **Swinging**: the foot goes to its place as a cubic that is made anew at each step, so its place may move and its speed has no step. Its place is settled for the last 0.3 of the swing.
- **Landing**: the heel stands and the toe comes down, from up to 15 degrees at speed. `load` rises from 0 to 1.

A swing takes 0.36 s. A foot stands for as long as the body takes to go 0.75 of a leg's length, and at most 0.62 s, so a run has both feet in the air with no rule for running. A foot lands under where its hip will be halfway through its standing, and at most 0.42 of the leg's length from beneath the hip as it lands: a body that is about to turn back would otherwise stretch for a place it never comes to. The feet step by turns while the body goes or a foot is out of its place, and otherwise the clock stands. Of four legs, those across from each other step together.

It lands nearer than that where the body could not come down far enough to reach it: the place is drawn in toward beneath the hip until the leg asks no more than 0.8 of the most the body is let down. On a slope the foot that lands lower runs out of leg first, though it is no farther off seen from above.

**A foot lifts its heel before its turn when its leg is about to run out.** Were its roll to begin a step later, the body could not be counted on, at 30 m/s², to come down for it until it is off. This is reckoned from the height of the ground under that foot, so a creature of four legs, which stands lower at one end on any slope, does not step for ever. A foot in the air is given a new place when its leg would run out at the settled one before its sole is down and it has rolled off again: a foot that is set down as the body turns back has no time to lift its heel. One on the ground that its leg can no longer reach lets go.

### 4. The body looks ahead for its legs

A body that comes down only once a leg is stretched is late, and is then either thrown down or tears off the foot. So the rig reckons with what is to come: everything that moves the body has a closed form (section 2), and what each foot will do is known for as long as the intent stands. At each step it looks at up to nine moments of the next 0.2 s in which a foot will be on the ground, among them that of its landing, and works out how far down the body is to be at each.

**The body speeds up downward only as hard as the hardest of these needs,** and otherwise eases to a crouch that deepens with speed. It never speeds up or slows down by more than 60 m/s². As what is to come is known early, what it needs is most often far less.

- **The most the body is let down is a quarter of a leg's length,** 205 mm for a leg of 0.82 m. Its speed downward is held to what it can still stop from there, with half of what its legs have in hand. A foot that would need more is not come down for, and is to go.
- **A foot that the body has not come down to lets go.** The bound on the body is kept, and the foot gives way.
- **A leg is kept short of straight as it goes,** by 3% of its length at speed and by nothing at rest. A knee goes as the root of what is left of the leg's reach, so near straight a millimetre at the foot is centimetres at the knee. Half of that 3% is given up before the foot lets go, which covers the steps in which the body is behind.
- **A leg in the air is stopped softly,** most softly as its foot leaves the ground, when it still lengthens fast. As the foot lands the leg is drawn as it will stand. A foot that is pulled along by a leg at its longest goes on from where it was pulled to, so that it is not whipped back when the mind changes.
- **A knee goes round with its leg.** The way it bends swings with the leg from rest, so a leg that trails level behind still has one.

A frame between two steps mixes their heights. What a leg needs is convex in where its hip is, so a foot reached at both steps is reached between them. A replant lets the body down by the same rule as a step does, so the step after it moves nothing.

### 5. A chain is worked out once, from root to tip

Each bone past the first is a length with a bead at its end. In each of four parts of a step the bead goes on as it went, a compliant constraint (XPBD) draws it to its rest, and a stiff one puts it back at its bone's length. In the second only the bead gives way.

- **Nothing in it can grow.** However hard it is pulled, a bead is no farther from its joint than its bone is long, and its spring bends no bone past 75 degrees from the one before. Lifting it off the ground, which comes after, can.
- **A bead is kept from its joint, and not in the world.** At 40 m from the origin a place in the world is rounded to 4 µm, 480 times a second, and that alone holds a hair 2 mm from its rest.
- **It hangs at rest as it was authored.** Only what its parent's tilt changes of the earth's pull is felt, so hair does not sag as a scene begins.
- `stiffness` is in swings a second, from 1/8 to 30, and `damping` is a part of critical, from 0 to 4. `radius_meters` keeps it off the ground. The spring is itself a little damped, as it is stepped: with a `damping` of 0, a swing of 2.5 a second lasts for seconds, and one of 10 or more about one.
- The last bone has no next joint to end at, so it is as long as the one before.

### 6. A look and a habit

A joint makes its share of the whole turn, and comes half of the way in its lag. A look goes 80 degrees aside and 50 up or down, and is measured from the first joint named, which is the eyes. What is behind is looked at over the shoulder that is already turned, until it is 30 degrees past straight behind: what drifts there would otherwise throw the head from side to side.

A blink takes a third of its time to shut, a third shut, and a third to open. Each gap is from half of the mean to half as much again, by a hash of the seed and the count.

**A hinge is a bone that an expression turns** (`Hinge`): a lid, a beak, or a jaw. It turns about its own joint as far as the expression shows, worked out from the same weight the vertices take, so a lid and the brow over it are never a step apart. It eases no more than the expression does and leaves nothing over at a refit. A lid goes round a ball, and a surface that swells from one shape to another cannot follow it round (ICDR-0002, 4). A bone that a leg, a chain, a look, or another hinge moves is refused (`Shared`), and so is a turn past half round, whose short way is the other.

**An arm goes with the leg across from it** (`Sway`). It has no clock: how far it is turned is read from how far that leg's foot is ahead of where it stands at rest, or behind it, as a part of a full stride of 0.42 of the leg's length. So it keeps step at every speed, on a slope, and through a turn, and hangs still when the feet do. It has a turn for each end of the stride, as an elbow bends ahead and hardly straightens behind, and a third that comes with speed, half of it at 3 m/s, as arms are carried bent at a run. It is drawn there by a spring of 30 radians a second, as a foot that lands stops at once and an arm does not. A bone that anything else turns is refused, and so is a leg that is not there.

### 7. A refit keeps the center where it was

What the new legs change of the center's height is eased away. A turn that nothing gives a bone any more, as of a look it no longer takes part in, is what is left over, and eases away too. Bones are the same by name.

**A foot that its new leg does not reach is let go, in both steps.** Legs 10 mm shorter so take a short step down: the center stays where it was and comes down as what is left of its height eases away. It is never thrown up, nor dropped at once. An expression shows as much after as before, whatever played it: what a habit that is gone was playing is left over too.

## Consequences

- **Measured on the crate's own figure**, a biped of 0.82 m of leg, on the level and on 10, 15, and 20 degrees rising four ways. Through standing, a sprint at 5 m/s, a turn about or aside, and a stop, with the turn and the stop each at 60 parts of a stride, the joints of the trunk feel at most 70 m/s² and those of the legs 371. The hips come at most 208 mm under where they stood: the quarter of a leg, and what a slope tilts the trunk by. Through random intents the trunk feels up to 73 there and on waves. A leg feels up to 469 while the mind changes every third of a second or more, and rarely more than 495 when it changes faster than that: 3 of 3000 such runs passed 500, the worst at 592. A foot in the air at its leg's longest is then sent back before its place is settled, and the knee takes it. The tests' bounds are 100 and 500: a snap of 7 mm in the trunk would pass the first, and of 35 mm in a leg the second.
- **A foot rolls before it leaves, all but always.** Of 68 000 feet that left the ground in such turns, on every slope, and in random ones a third of a second or more apart, on slopes and waves, none had its heel lifted less than 25 degrees. When the mind changes more often than four times a second, 3 of 57 000 did, some from flat. A shove, a refit, or ground that is taken away still can.
- **A mind that changes that often can keep both feet off the ground,** for up to 87 steps, under three quarters of a second, where a change now and then keeps them off for no more than 45. A foot that would have no time to roll is sent on to another place, and the body keeps its height meanwhile.
- **A turn waits for its steps.** A body circles in place at up to 2.7 radians a second, at 3 with a walk of 1.4 m/s, and at 4 from 3 m/s on. Asked for more it falls behind, and turns the other way for part of the time.
- **The bounds are in metres and seconds, and not in leg lengths.** They hold for figures of 0.3 to 1.5 times the size of this one. One 2.5 times as large feels up to 144 in the trunk and 673 in a leg, as its swing takes no longer: a giant wants a slower cadence, which a spec cannot ask for yet.
- **Stairs are not walked.** Each foot is stood on what is beneath it, and nothing looks for a tread. Steps of 100 mm keep the bounds above. On steps of 170 mm a leg can snap by five times its bound, and both feet can be in the air for 3 seconds. A stair is given as a ramp until a gait knows of treads.
- **What is locked is locked as finely as an `f32` is**, 8 µm at 100 m from the origin and 0.5 mm at 4096 m. A world as large as that moves its origin.
- **A chain passes through the body.** Its spec has no shape for it to meet, so long hair can enter a shoulder. Stiffness and the bound on its bend are what an author has until shapes can be named.
- **An arm swings and reaches for nothing.** A `Sway` turns a bone about its joint, and no hand is held to a place. A push or a sudden stop is felt in an arm only through the feet, unless what hangs from it is a chain.
- **There is no leap.** Legs that stand hold a push up of as much as 2.5 m/s, past which they could not slow the body in time. A harder one throws it off its feet for a step. Between the strides of a run the body keeps to the ground's height.
- **A box is as wide as the form's widest blend about each shape.** Several joins in a row can let a shape pull a little farther than that, so whoever culls by it leaves a margin.
- **A sole meets the ground at three points.** Where the ground is steep and broken, as at the edge of a stair, the two halves may find no pitch at which their ends are on it, and the foot stands as near as it comes.

## Reinvented or library gaps

- **Easing by a spring** (`easing.rs`). *One user*. It belongs in `aethereal-math` when a second needs it.
- **A mix of two quaternions, and one as a vector** (`turn.rs`). *One user*, as ICDR-0001 lists.
- **The cubic soft maximum.** `sdf` has it inside its blend, with its shares. *Different meaning*: this one is of lengths, and needs no shares.
- **A shape's box** (`extent.rs`). `sdf` works one out for a solid and hands out none for a shape. It could: the rig would then need no reading of shapes.

## Alternatives considered

- **Clips, blended.** Each would be authored for one figure's proportions, and a foot would still be corrected onto the ground after.
- **A spring on place.** The acceleration would jump with each change of intent, and the lean with it.
- **The body's height as a spring alone.** It would trail behind what a planted leg needs at every stride, and the foot would slide or let go.
- **The body let down at once by what its legs need.** Every foot is then reached, and every stretched leg throws the trunk: over the 60 parts of a stride above the hips felt up to 283 m/s². Bounding each cause of a stretched leg left others.
- **The body pursuing what its legs need now,** within a bound on how hard. On the level it holds. On 20 degrees it was late: it ran 200 mm past the lowest it may go, legs felt up to 822 m/s², and feet were torn off flat. A tighter bound on any one of these made another worse, as none of them knew what was to come.
- **A heading that waits for nothing.** The turn is quicker, and a standing foot ends up behind the body it carries.
- **Mixing the bones' moves between two steps.** Simpler, and a hair's root would leave the skull by a tenth of a millimetre as the head turns fast.
- **A chain solved with both ends giving way**, over several rounds. Closer to a real rope, and its length would then depend on the rounds, and its root pull on the head.
