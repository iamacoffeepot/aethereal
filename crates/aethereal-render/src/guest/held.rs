//! What the renderer's state holds of its host, in a build without `host`: a resource of each type it holds a handle
//! of, of which none is ever made, as a guest never runs the renderer. A handle's layout is its ticket whatever it
//! holds, so the state these stand in is laid out as the host's is.

use aethereal_actor::Resource;

/// The GPU, as a guest's renderer state names it.
pub enum Gpu {}

impl Resource for Gpu {}

/// What the renderer made of the GPU, as a guest's renderer state names it.
pub enum Kept {}

impl Resource for Kept {}

/// The front each window's frame is drawn into, as a guest's renderer state names it.
pub enum Front {}

impl Resource for Front {}

/// What the renderer asks its chassis to present, as a guest's renderer state names it.
pub enum Present {}

/// What the renderer asks its chassis to map, as a guest's renderer state names it.
pub enum Mapping {}
