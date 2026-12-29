# ICDR-0008: Rigging in four layers, and what a motion must answer for

- **Status:** Proposed
- **Date:** 2026-12-29

## Context

ICDR-0003 moves a character's legs, look, hinges, and chains by rules, and authors no pose. That carries a walk, a turn, and a stop. It does not carry a leap, a dance, or a creature that shows its temper in how it stands, and its Consequences say so: there is no leap, an arm reaches for nothing, and a giant cannot ask for a slower cadence.

What decides the shape of what comes next:

- **A performance outlives the figure it was written for.** One written in a figure's own angles and metres is written again for each other one.
- **A body is a few rigid masses joined by short soft parts.** A spine that bends evenly along its length, and skin weighted as evenly, stretch a chest like rubber as it turns against the hips.
- **What looks wrong is mostly what does not move.** A foot that slides breaks a rule that a test can hold. A pelvis that never turns through a whole dance breaks none, and is the worse picture.
- **A step stays what ICDR-0003 made it**: it reads the rig, the intent, and the ground, and gives the same bits on every host.

This record fixes the layers, the terms, and what is checked. No code comes with it, and the types that `aethereal-ichor-rig` has today stand until a change brings each layer in.

## Decision

### 1. A rig is four layers, and each reads only those before it

```text
Anatomy ─> Joint Mechanics ─> Solvers ─> Performance
```

| Layer | Holds | Says nothing of |
|---|---|---|
| **Anatomy** | bones, plates, bridges, segment masses, and which chain is a leg, an arm, a neck, or a tail | how far or how hard anything moves |
| **Joint Mechanics** | for each joint its rest length, its range of motion, and its muscle | what it is moving for |
| **Solvers** | inverse kinematics, the look, the carry of a prop, secondary chains, the body's flight | why, or when |
| **Performance** | curves over time, contacts, and style | any one figure's bones or metres |

- **A rest length is rigid.** No solver, curve, or style makes a bone longer. A target that is out of reach is missed, and the miss is reported.
- **A range of motion is a joint's own**, about axes of its own, and is met softly: resistance grows over the last of it, so a limb that is stopped by its range is not stopped in one step.
- **A muscle is `(stiffness, damping)`**, in the terms of ICDR-0003, section 5: swings a second, and a part of critical. Tension is a curve over that pair. A limb that hardens before a strike and goes loose after it is one curve, and no pose is keyed for it.

### 2. The solvers

- **Inverse kinematics** places an end, a sole or a palm, by two bones and the way their joint bends. ICDR-0003's rules for a leg stand: it is kept short of straight, and lets go of what it cannot reach.
- **A look** is shared among eyes, neck, and chest, each with its lag. The eyes hold what they look at while the head moves beneath them, as the vestibulo-ocular reflex does: they turn back by what the head turned in the same step, so a head that bobs does not shake its gaze. When their range runs out they jump to the next place, and do not drift there.
- **A prop is carried in a travel frame**: the body's place and heading, smoothed, with the trunk's sway left out. A cup, a lantern, or a blade at rest is held to that frame, and the arm is solved to the hand. A prop held to the chest's own bone would nod with every step.
- **A secondary chain is `N` nodes in one or more strands** from one root. Each strand is worked out once from root to tip, as ICDR-0003, section 5, has it. Strands of one garment are held to each other across, by a constraint that gives way as a bead does, so a skirt opens and does not come apart into ribbons.

### 3. A performance is portable

A curve is written in terms that every figure has, and is scaled as it is played.

- **Lengths are parts of the leg's length**, and angles are parts of a joint's range.
- **Time goes by Froude's number.** Two walkers move alike when `v² / (g · l)` is the same, so for legs in the ratio `r` a stride's length is scaled by `r`, and its speed and its time by the square root of `r`. A giant is slow, and a mouse quick, with no curve touched. This is the cadence that ICDR-0003 found a spec could not ask for.
- **Contacts are said and not found.** A curve names which end stands, and from when to when. The solvers hold it there, whatever the figure's proportions do to the rest.
- **A part that a figure lacks is left out** by its role. A curve for a tail does nothing to who has none, and says so once.

### 4. Plates are rigid, and bridges bend

The trunk is built as Bridgman drew it, from blocks that tilt against each other.

- **Three plates**: `pelvis_plate`, `ribcage_cage`, and `skull`. Each is one rigid transform. Flesh in the middle of a plate is weighted to it alone, so the plate turns and never stretches.
- **Two bridges**, the `flex_bridges`: `lumbar_waist` between pelvis and ribs, and `neck` between ribs and skull. All bend and twist of the trunk is theirs. Each is short, and shares its turn over its length.
- **Flesh blends across a junction and no farther.** Its weights go from one plate to the next over the bridge, and the mix is the dual quaternions' (ICDR-0001), so a waist that twists keeps its girth.
- **Plates are counted by the anatomy, and not by the solver.** A quadruped has the same three, with a long bridge and a level one. A serpent is a row of small plates. A creature with no neck joins two plates by a bridge of no length.

Contrapposto, a hip thrown out, and shoulders set against the hips are each a tilt of one plate against another. They are said so, and not as angles of five vertebrae.

### 5. The body's mass is conserved, and its buoyancy is declared

- **The center of mass is worked out** from the segments' masses and where they are, and not taken to be the pelvis.
- **In the air it goes on a parabola.** From the last contact that lets go to the first that holds, no curve moves it. Limbs that are drawn in or flung out move the pelvis about it. A leap so has weight, though its poses are stylized.
- **Two dials depart from that, and both are declared by the performance**:
  - `gravity_scale` is the pull on this flight, 1 for the earth's. Below 1 it hangs, and it still goes on a parabola.
  - `stretch_flight` slows the flight about its top and makes that time up at its ends, with takeoff and landing where and when they were. It is the held moment at the height of a leap.
- **What is not declared is an error.** A flight that leaves its parabola with both dials at rest breaks an invariant (section 7). A checker tells style from a mistake by reading what was declared, and never by guessing.

On the ground the center of mass is over what stands, or is on its way there. A lean that is held with nothing under it is a fall, and the solvers take the step that catches it.

### 6. Style is seven knobs that do not touch each other

A director says "prouder", "lighter", or "tired", and not a joint's angle. Each knob goes from 0 to 1, is at 0.5 for the performance as written, and moves terms of its own that no other knob moves.

| Knob | From 0 to 1 | What it moves |
|---|---|---|
| `poise` | slumped to drawn up | the plates' rest tilts and the height of the stance |
| `buoyancy` | heavy to floating | `gravity_scale`, `stretch_flight`, and how deep a landing sinks |
| `core_vitality` | still to alive | breath, and how much the bridges answer the limbs |
| `plate_swagger` | square to swung | how far pelvis and ribs turn and tilt against each other |
| `gaze_calmness` | darting to steady | how long a look rests, and how much of a turn the eyes lead by |
| `tempo_energy` | languid to brisk | cadence about Froude's own, and how sharply a muscle's tension rises |
| `arm_grace` | blunt to flowing | how far wrist and hand trail the elbow, and the arc they go by |

- **They are of roles, and not of a human's bones.** On a quadruped `plate_swagger` sets haunches against shoulders, and `arm_grace` is of the forelegs while they are in the air. On whoever bears a prop `arm_grace` stops at the hand, as the prop is the travel frame's. A creature with nothing in a role has a knob that does nothing.
- **No knob reaches a rule.** At any setting contacts hold, bones keep their lengths, and ranges are kept. A knob is a direction to a performer, who has a body.
- **Orthogonal is held and not hoped for.** Turning one knob over its range leaves the terms of the other six as they were, to the bit.

### 7. Invariants are failed, and obligations are explained

A motion is checked over its whole length by what reads the poses and not how they were made. There are two kinds of finding, and they are never mixed.

**A structural invariant is broken or it is not.** It has no false positive: what breaks it is wrong in any style. One that is broken fails the check, and nothing said excuses it.

- A bone changes its length.
- A joint is past its range.
- An end that is said to stand slides, or is in the ground.
- The center of mass leaves its parabola in the air with no dial declared.
- A pose has a number that is not finite, or two runs of one motion differ by a bit.

**An attention obligation is a thing that is most often a mistake, and sometimes meant.** It says what was seen, where, and over which frames. Whoever wrote the motion fixes it, or explains it in a sentence kept beside the motion. A check passes when no obligation is open, and an explanation is for that finding on that motion alone: it lapses when the motion there changes.

| Obligation | What was seen |
|---|---|
| `dormant_dof` | a degree of freedom that the anatomy has, and that never moves |
| `pelvis_plate_frozen` | the pelvis keeps one tilt and turn while the limbs work |
| `rigid_plate_plank` | pelvis, ribs, and skull turn as one, with both bridges straight |
| `tension_jerk_spike` | an acceleration that changes faster than the muscle's tension accounts for |
| `compatibility_drift` | the same performance on another figure departs from what the first did, past what the scaling of section 3 accounts for |

- **They are of any rig.** Each is stated over roles, plates, and declared ranges, so a dragon and a dancer are asked the same questions, and none has a threshold in one figure's metres.
- **The split is what keeps both honest.** An invariant that sometimes cried wolf would be switched off, and the sliding foot with it. An obligation that could fail by itself would forbid the statue that is meant to stand still.

### 8. What a picture shows is judged by two observers

No number says that a leap has weight. A **verification circuit** closes that gap, and is run on a motion that has passed section 7.

1. The motion is drawn as a strip of frames, from the front and from the side, on a plain figure, so that costume and light do not speak for it.
2. **Two observers look apart.** One is told what was meant, and says whether it is there. The other is told nothing, and says what it sees. Neither reads the other's answer, the curves, or the findings before it has given its own.
3. Where both see what was meant, the circuit is closed. Where they differ, the frames they name become an obligation, to be fixed or explained as any other.

The observer who is told finds what is asked for and is missing. The one who is not finds what nobody thought to ask about. An observer may be a person or a model, and a circuit never overrules an invariant.

## Consequences

- One performance serves figures of any size and most shapes, and a new figure costs its anatomy and its joints' mechanics.
- A turn of the ribs against the hips moves flesh at the waist alone. A form that was sculpted with an even spine has its weights done again.
- A leap costs a declaration. An author who wants one to hang says so, and a reader finds it said.
- An author answers for stillness. A motion that means to be still has a sentence for each finding, which is work, and is the point.
- The checks read poses alone, so they hold for motion from any source: a solver, a curve, or a recording.
- The two observers cost far more than a check does. A circuit is run when a motion is new or has changed, and not with every build.

What this record asks for and no code has yet: ranges of motion and tension, the travel frame, strands held across, flight, the knobs, and the checker. Each comes with tests of its own, and ICDR-0003 stands for the gaits until its sections are changed in place.

## Alternatives considered

- **Clips retargeted from one figure to the next.** Each correction is of one pair of figures, and a foot is still put back on the ground after.
- **A trunk of many even vertebrae.** It bends anywhere, and so has no mass anywhere. The masses then have to be put back as rules about which vertebrae move together, which is what a plate is.
- **Flight keyed by hand, with physics as advice.** Most keyed leaps are wrong by a little, and nobody can say which were meant to be. A declared dial can be read.
- **One knob for each joint, or one for each mood.** The first is a rig's panel and not a direction. The second is a list that never ends, whose entries overlap, so two moods at once are neither.
- **A score for how good a motion is.** It adds a sliding foot to a dull wrist, and a motion gains on one by losing on the other. It also says nothing about what to do.
- **Warnings beside errors.** A warning needs no answer, so a list of them grows until nobody reads it. An obligation is closed or it is open.
