# Aethereal Guide

Task-oriented guides for writing programs, wiring tools, linking engines to a hub, and testing actors. Every Rust code
example in these pages is compiled and executed in CI as a doctest (`cargo test -p aethereal-chassis-headless
--all-features --doc`), so the guides stay in lockstep with the crates.

- [Writing your first actor and program](first-actor-and-program.md) — `Plain` / `Bound`, `#[actor]`, `Depends`,
  `Spawns`, `Bootstrap`, and assembling a `Program`.
- [Starting a hub and linking an engine](linking-to-a-hub.md) — running `aethereal-hub`, minting a token, wiring
  `Tcp` + `Tools` + `Link`, and matching the byte limits both sides enforce.
- [Engine tools and sibling roots](engine-tools.md) — every `Tool` actor in the workspace, the tool names it offers,
  and the sibling roots that must be listed beside it in the `Program`.
- [Testing an actor with the harness](testing-with-the-harness.md) — deterministic stepping with `Harness::bare`,
  bootstrapped programs with `Harness::of`, typed requests/answers, and observing turns and state without shared state.

Design decisions and their rationale live in [`docs/adr/`](../adr/).
