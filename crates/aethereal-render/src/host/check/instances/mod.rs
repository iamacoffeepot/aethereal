//! Host-side validation of instance buffers and writes (ADR-0021).

#[cfg(test)]
mod tests;

use crate::host::check::mesh;
use crate::instances::InstancesRefused;
use crate::mesh::VertexLayout;

/// Checks instances before they are made: their layout against `limits`, their room within `limits.max_buffer_size`,
/// and that their records are whole and fit. Answers how many records they hold.
///
/// # Errors
///
/// Why they would not be made as asked.
pub fn check(
    layout: &VertexLayout,
    capacity: u32,
    records: &[u8],
    limits: &wgpu::Limits,
) -> Result<u32, InstancesRefused> {
    mesh::check_layout(layout, limits).map_err(|why| InstancesRefused::Layout { why })?;

    let stride = u64::from(layout.stride);
    let room = u64::from(capacity) * stride;
    let roomy = capacity > 0 && room <= limits.max_buffer_size;
    if !roomy {
        return Err(InstancesRefused::Capacity { capacity });
    }

    let bytes = records.len() as u64;
    let whole = bytes.is_multiple_of(stride);
    let fits = bytes <= room;
    let counted = u32::try_from(bytes / stride);
    let (true, true, Ok(length)) = (whole, fits, counted) else {
        return Err(InstancesRefused::Records { bytes });
    };

    Ok(length)
}

/// How instances stand: the bytes of a record, the records there is room for, and how many they hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Held {
    pub stride: u32,
    pub capacity: u32,
    pub length: u32,
}

/// Why a write to instances was left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteRefused {
    /// The write begins past the records they hold.
    First { first: u32, length: u32 },
    /// The write is no whole number of records, or passes their room.
    Records { bytes: u64 },
}

impl Held {
    /// What instances hold once `bytes` of records are written from the `first`: as many records as the write
    /// reaches or they held before, or the `first` when the write is empty.
    pub fn write(self, first: u32, bytes: u64) -> Result<u32, WriteRefused> {
        if first > self.length {
            return Err(WriteRefused::First { first, length: self.length });
        }
        let stride = u64::from(self.stride);
        let whole = bytes.is_multiple_of(stride);
        let end = u64::from(first) + bytes / stride;
        let fits = end <= u64::from(self.capacity);
        let (true, true, Ok(end)) = (whole, fits, u32::try_from(end)) else {
            return Err(WriteRefused::Records { bytes });
        };
        if bytes == 0 {
            return Ok(first);
        }

        Ok(self.length.max(end))
    }
}
