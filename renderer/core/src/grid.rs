//! Shared little-endian block palette indices for construction volumes.
use serde::Deserialize;

#[derive(Deserialize, Default, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub enum IndexFormat {
    #[default]
    U16le,
    U8,
}

impl IndexFormat {
    pub fn stride(self) -> usize {
        match self {
            Self::U16le => 2,
            Self::U8 => 1,
        }
    }

    /// The caller has already checked the total byte count against the dimensions.
    #[inline]
    pub fn index(self, bytes: &[u8], i: usize) -> usize {
        match self {
            Self::U16le => u16::from_le_bytes([bytes[2 * i], bytes[2 * i + 1]]) as usize,
            Self::U8 => bytes[i] as usize,
        }
    }
}
