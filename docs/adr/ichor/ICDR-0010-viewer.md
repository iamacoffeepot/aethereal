# ICDR-0010: A viewer is two parts of a screen, and commands for a stage

- **Status:** Proposed
- **Date:** 2026-12-29

## Context

A `Stage` draws into a texture of its own and is resized, slowed, paused, and stepped by mail (ICDR-0001: `StageTarget::Texture`, `Resize`, `SetTimeScale`, `StepStage`), and an asset is loaded from wherever its bundle is kept (ICDR-0009). Nothing yet shows one to a person.

Two programs will: an editor, which reads and writes, and a file viewer in Bloomery, which only reads. They differ in what surrounds the picture and in who loads an asset, and not in how a character is looked at.

What decides the shape:

- **A guest runs its own stage, and links no renderer** (ICDR-0001, ADR-0059). Both programs may be guests, so the viewer is built without a `host` feature, and must not take the stage for a root of the program.
- **A subview belongs to one screen's type, and a part to none** (ADR-0056: Parts). A part holds state, is placed in any screen's markup, and sends no mail: what its holder should hear, it hands up.
- **A widget hears of the pointer, the wheel, and the keys, and not of its own layout.** A screen reads where a node was laid out with `Screen::laid`, one layout behind.

## Decision

**`aethereal-ichor-viewer` is two parts, `Viewport` and `Inspector`, over a plain `ViewerState`. Each control hands up the one `StageCommand` it stands for, and the screen that holds the part sends it.** The crate is `no_std`, and its `host` feature is needed only by a program that has the stage as a native root.

```text
Viewport    the picture, the camera's bar over it, and playback's beneath
Inspector   a Viewport beside a drawer of assets
    -> StageCommand -> driver::send -> Stage
    <- Output, Grounded, each with the context it was asked with
```

### 1. What a program does to hold one

It holds the `ActorRef<Stage>` of a stage it spawned, or that was handed to it, and does four things:

- It places the part, and gives each `StageCommand` that is handed up to `driver::send`, with that reference.
- Once a tick it sends what `advance` and `laid_out` answer, if anything.
- It handles two answers, `(Output, Fitting)` and `(Grounded, Laying)`, by handing them to `ViewerState::fitted` and `ViewerState::grounded`.
- Once its character is entered, it calls `frame` with what bounds it, and sends each command of `opening`.

While its picture is out of sight, behind another tab or in a folded panel, it sends what `set_suspended` answers, and again as it is seen. A holder that ends has nothing to send, as a stage ends with its parent (ICDR-0001).

An `Inspector` also hands up `Open`, with an asset's bundle. Its holder reads the bundle, enters the character or replaces the last, and says with `set_status` what came of it. So the viewer never touches a tree or a file, and an editor may load from its own unsaved copy.

### 2. State answers with commands

**A method that changes `ViewerState` answers with the command that has the stage follow.** It takes no turn, so what a control does is tested by calling it. `opening` answers with all of it, for a stage begun later.

- **A pause is a time scale of 0**, and the speed that was picked is kept for when time goes on. A step is of a paused stage alone, and its button is there but disabled otherwise.
- **A suspended stage is not a paused one.** The first is what the holder says of a picture that nobody sees, and the second is what a person picked. So it is kept beside the pause and the speed and changes neither, and the camera follows nobody meanwhile, as the figure stands still.
- **An asset's status tells `OutdatedLayout` from `WrongKind`** (ICDR-0009). The first says "Rebuild from source". The second does not, as a rebuild would make the same mistake again. `Viewport` surfaces loading (`Baking…`) and failure/outdated notices quietly over the canvas so standalone viewports never show a silent blank canvas, hiding the notice once the stage is live and loaded.

### 3. The camera

`OrbitCamera` goes round a target, `Y` up and looking along its `-Z` (ADR-0005). Its pitch stops just short of the poles, its distance keeps within bounds set by what it framed, and a number that is not finite changes nothing, so `to_look` is always one a stage takes.

- **A drag is measured against the canvas's height**, so it turns the picture as far on a small canvas as on a large one, and what is panned stays under the pointer.
- **The turntable goes by the engine's time, and the camera's following by the stage's.** A paused figure can still be looked at all round.
- **A walking character is followed by the speed it was sent at**, eased as a character comes up to it. The stage does not say where anybody stands (see the gaps).

### 4. The canvas

`StageCanvas` draws the stage's texture over its box, or a quiet frame until there is one. The button that went down first keeps the drag until it comes up: the main one orbits, the secondary and the middle one pan.

**The stage draws at the canvas's own size.** `laid_out` compares the size the canvas was laid out at with the last one asked for, and a new one is a `Resize`. While it is under way the old picture is stretched, and a size that is refused leaves the old picture.

## Consequences

- A guest built by Bloomery spawns a `Stage` on a texture, with a `Baker` of its own, and shows it in a viewer. The chassis it runs on names nothing of Ichor.
- An editor places a bare `Viewport` between panels of its own. A read-only viewer places an `Inspector`, and has a drawer and a status with nothing more written.
- A new canvas size is asked for a frame after the layout, and shown a few frames later.
- A character goes straight ahead, on ground that reaches a kilometre each way. At a run that is some four minutes.
- The camera is a little off a character that is starting or stopping: the tests hold it within six tenths of a metre.
- `aethereal-bloomery-sabi-base` packs the viewer, so a guest built by Bloomery may name it (ADR-0071). It brings `aethereal-lattice` with it, which the desk already does.

## Reinvented or library gaps

- **A widget cannot raise an event when it is laid out** (`aethereal-ui`). `laid_out` reads `Screen::laid` each tick in its place, by a key path built from where the parts put the canvas. An event of layout belongs in `aethereal-ui` once a second widget needs one.
- **A part cannot name a node** (`aethereal-ui-macros`), so `canvas_at` and `viewport_at` count places in the markup, as `aethereal-lattice`'s `input_box_field` does.
- **The markup macros write `::std::vec`** (`aethereal-ui-macros`), so a `no_std` crate with a part in it has to name `std`.
- **A stage does not say where an entity stands** (`aethereal-ichor-render`). The camera reckons it from the speed that was asked for, and keeps its own copy of the most time a rig takes up in a frame, which `SetTimeScale` states and no constant hands over. Mail that tells an entity's place would remove both.
- **A stage's ground can be replaced and not taken away** (`aethereal-ichor-render`). For none, the driver lays a square metre far out of sight.
- **`LabeledSlider`'s track is 12 pixels high** (`aethereal-lattice`), under the 16 that `aethereal-ui`'s own audit asks for. The bar uses `NumberField` for its speed and wind, which is also narrower.
- **There are no icons for play, pause, step, or a camera** (`aethereal-lattice`). The buttons have words.
- **The tests' figure is a second sample character** (one user each): `aethereal-ichor-asset`'s is private to its tests, and has no legs to walk on. The tests' screen makes its own frame, as `aethereal-ui`'s sandbox keeps its `offscreen_frame` private.

## Alternatives considered

- **An actor of its own, drawing into its holder's frame.** It could send its own mail. An editor would then ask it for everything the viewer shows, and lay it out as a child instead of among its own controls.
- **One screen for both programs, with a read-only setting.** The editor's panels would have to be the viewer's, or be drawn outside it.
- **Parts that send mail.** A part has no turn, on purpose (ADR-0056), and one that did would fix the type of whoever holds it.
- **A camera bound to the stage.** `Look` already says all that a stage needs, and a cutscene moves it by other means.
