use aethereal_data::{Key, Migrate, Plain};

/// A bone, by its place in [`Skeleton::bones`](crate::Skeleton::bones).
#[derive(Debug, Clone, Copy, Hash, Plain, Migrate, Key)]
pub struct BoneId(pub u16);

/// A material, by its place among the form's or the ground's own.
#[derive(Debug, Clone, Copy, Hash, Plain, Migrate, Key)]
pub struct MaterialId(pub u16);

/// A node, by its place in [`Form::nodes`](crate::Form::nodes).
#[derive(Debug, Clone, Copy, Hash, Plain, Migrate, Key)]
pub struct NodeId(pub u32);

impl NodeId {
    /// Its place, as an index.
    #[must_use]
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

/// An expression, by its place in [`Form::expressions`](crate::Form::expressions).
#[derive(Debug, Clone, Copy, Hash, Plain, Migrate, Key)]
pub struct ExpressionId(pub u16);
