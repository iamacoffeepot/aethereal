//! Task guides compiled and executed as doctests in CI (`docs/guide/`).

#[doc = include_str!("../../../docs/guide/first-actor-and-program.md")]
pub mod first_actor_and_program {}

#[doc = include_str!("../../../docs/guide/linking-to-a-hub.md")]
pub mod linking_to_a_hub {}

#[doc = include_str!("../../../docs/guide/engine-tools.md")]
pub mod engine_tools {}

#[doc = include_str!("../../../docs/guide/testing-with-the-harness.md")]
pub mod testing_with_the_harness {}
