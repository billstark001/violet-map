//! Sector addressing and zlib records for Anvil terrain.
use anyhow::{Result, ensure};

pub const SECTOR: usize = 4096;
pub type Coord = (i32, i32);

pub fn slot((x, z): Coord) -> usize {
    ((x & 31) | ((z & 31) << 5)) as usize
}

/// Validate the allocation table before copying or changing any sectors.
pub fn location(bytes: &[u8], index: usize) -> Result<Option<(usize, usize)>> {
    let loc = u32::from_be_bytes(bytes[index * 4..index * 4 + 4].try_into()?);
    if loc == 0 {
        return Ok(None);
    }
    let start = (loc >> 8) as usize;
    let length = (loc & 255) as usize;
    ensure!(
        start >= 2 && length != 0 && start + length <= bytes.len() / SECTOR,
        "bad location at slot {index}"
    );
    Ok(Some((start, length)))
}

pub fn append(out: &mut Vec<u8>, i: usize, encoded: &[u8], timestamp: u32) -> Result<()> {
    let start = out.len() / SECTOR;
    ensure!(
        i < 1024 && (2..1 << 24).contains(&start) && encoded.len() + 5 <= SECTOR * 255,
        "MCA allocation overflow"
    );
    out.extend_from_slice(&(encoded.len() as u32 + 1).to_be_bytes());
    out.push(2);
    out.extend_from_slice(encoded);
    out.resize(out.len().next_multiple_of(SECTOR), 0);
    out[SECTOR + 4 * i..SECTOR + 4 * i + 4].copy_from_slice(&timestamp.to_be_bytes());
    let count = out.len() / SECTOR - start;
    let loc = ((start << 8) | count) as u32;
    out[i * 4..i * 4 + 4].copy_from_slice(&loc.to_be_bytes());
    Ok(())
}
