//! Read the location table once per region, then only the requested sectors.
use anyhow::{Context, Result, bail, ensure};
use flate2::bufread::{GzDecoder, ZlibDecoder};
use std::{
    collections::{HashMap, hash_map::Entry},
    fs::File,
    io::{ErrorKind, Read, Seek, SeekFrom},
    path::PathBuf,
};

const SECTOR: usize = 4096;
pub(super) const LIMIT: usize = 32 * 1024 * 1024;

struct Region {
    file: File,
    locations: [u8; SECTOR],
}

pub(super) struct Regions {
    directory: PathBuf,
    open: HashMap<(i32, i32), Option<Region>>,
}

impl Regions {
    pub fn new(directory: PathBuf) -> Self {
        Self {
            directory,
            open: HashMap::new(),
        }
    }

    pub fn chunk(&mut self, x: i32, z: i32) -> Result<Option<Record>> {
        let key = (x >> 5, z >> 5);
        let region = match self.open.entry(key) {
            Entry::Occupied(e) => e.into_mut(),
            Entry::Vacant(e) => {
                let path = self.directory.join(format!("r.{}.{}.mca", key.0, key.1));
                e.insert(match File::open(&path) {
                    Ok(mut file) => {
                        let mut locations = [0; SECTOR];
                        file.read_exact(&mut locations)
                            .with_context(|| format!("truncated {}", path.display()))?;
                        Some(Region { file, locations })
                    }
                    Err(e) if e.kind() == ErrorKind::NotFound => None,
                    Err(e) => return Err(e).with_context(|| format!("opening {}", path.display())),
                })
            }
        };
        let Some(region) = region else {
            return Ok(None);
        };
        let slot = (((z & 31) << 5) | (x & 31)) as usize * 4;
        let location = u32::from_be_bytes(region.locations[slot..slot + 4].try_into()?);
        if location == 0 {
            return Ok(None);
        }
        let sectors = (location & 255) as usize;
        let offset = location >> 8;
        ensure!(offset >= 2 && sectors != 0, "invalid region location");
        region
            .file
            .seek(SeekFrom::Start(u64::from(offset) * SECTOR as u64))?;
        let mut bytes = vec![0; sectors * SECTOR];
        region.file.read_exact(&mut bytes)?;
        let len = u32::from_be_bytes(bytes[..4].try_into()?) as usize;
        ensure!(
            (1..=bytes.len() - 4).contains(&len),
            "chunk exceeds allocated sectors"
        );
        bytes.truncate(4 + len);
        if bytes[4] & 0x80 != 0 {
            ensure!(len == 1, "invalid external chunk");
            let external = File::open(self.directory.join(format!("c.{x}.{z}.mcc")))?;
            external.take(LIMIT as u64 + 1).read_to_end(&mut bytes)?;
            ensure!(bytes.len() <= LIMIT + 5, "oversized external chunk");
        }
        Ok(Some(Record(bytes)))
    }
}

pub(super) struct Record(Vec<u8>);

impl Record {
    pub fn decode(&self) -> Result<Vec<u8>> {
        decode(self.0[4] & 0x7f, &self.0[5..])
    }
}

pub(super) fn decode(kind: u8, payload: &[u8]) -> Result<Vec<u8>> {
    let mut data = Vec::with_capacity(96 * 1024);
    match kind {
        1 => GzDecoder::new(payload)
            .take(LIMIT as u64 + 1)
            .read_to_end(&mut data)?,
        2 => ZlibDecoder::new(payload)
            .take(LIMIT as u64 + 1)
            .read_to_end(&mut data)?,
        3 => return Ok(payload.to_vec()),
        other => bail!("unsupported Anvil compression {other}"),
    };
    ensure!(data.len() <= LIMIT, "oversized decompressed chunk");
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{
        Compression,
        write::{GzEncoder, ZlibEncoder},
    };
    use std::io::Write;

    #[test]
    fn supported_codecs_and_external_flag() -> Result<()> {
        let payload = b"\x0a\0\0\0";
        let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
        gz.write_all(payload)?;
        let mut zlib = ZlibEncoder::new(Vec::new(), Compression::fast());
        zlib.write_all(payload)?;
        for (kind, encoded) in [
            (1, gz.finish()?),
            (2, zlib.finish()?),
            (3, payload.to_vec()),
        ] {
            for flag in [0, 128] {
                let mut bytes = vec![0, 0, 0, 1, flag | kind];
                bytes.extend_from_slice(&encoded);
                assert_eq!(Record(bytes).decode()?, payload);
            }
        }
        for kind in [1, 2, 4] {
            assert!(Record(vec![0, 0, 0, 3, kind, 0, 0]).decode().is_err());
        }
        Ok(())
    }
}
