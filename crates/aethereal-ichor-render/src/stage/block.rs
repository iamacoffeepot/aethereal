use aethereal_math::{Mat4, Vec3};

/// The bytes of a uniform block or of storage, written in the order the shader lays them out.
#[derive(Debug, Default)]
pub struct Block {
    bytes: Vec<u8>,
}

impl Block {
    pub fn floats(&mut self, values: &[f32]) {
        for value in values {
            self.bytes.extend(value.to_ne_bytes());
        }
    }

    pub fn whole(&mut self, value: u32) {
        self.bytes.extend(value.to_ne_bytes());
    }

    /// Three floats and the one that fills their place out to sixteen bytes.
    pub fn vector(&mut self, value: Vec3, last: f32) {
        self.floats(&value.to_array());
        self.floats(&[last]);
    }

    pub fn matrix(&mut self, value: Mat4) {
        self.floats(&value.to_columns_array());
    }

    /// Fills it out with zeros to `bytes` in all.
    pub fn fill(&mut self, bytes: usize) {
        self.bytes.resize(bytes.max(self.bytes.len()), 0);
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }
}
