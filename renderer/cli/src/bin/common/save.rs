//! Save destinations may only be new siblings outside the input tree.
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};
use valence_nbt::{Compound, from_binary};

pub fn target(source: &Path, out: &Path) -> Result<PathBuf> {
    let name = out.file_name().context("missing output folder name")?;
    let parent = out
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()
        .context("output parent must exist")?;
    let out = parent.join(name);
    // Canonicalize parents first, including junctions. Reject overlap on
    // case-insensitive filesystems even when the caller changed spelling.
    let folded = |p: &Path| PathBuf::from(p.to_string_lossy().to_lowercase());
    ensure!(
        !folded(&out).starts_with(folded(source)) && !folded(source).starts_with(folded(&out)),
        "source and output may not overlap"
    );
    ensure!(
        !out.try_exists()? && fs::symlink_metadata(&out).is_err(),
        "output already exists: {}",
        out.display()
    );
    Ok(out)
}

pub fn decode(reader: impl Read) -> Result<(Compound, String)> {
    const LIMIT: usize = 32 * 1024 * 1024;
    let mut bytes = Vec::new();
    reader.take(LIMIT as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= LIMIT, "oversized NBT document");
    let mut rest = bytes.as_slice();
    let doc = from_binary(&mut rest)?;
    ensure!(rest.is_empty(), "trailing bytes after NBT document");
    Ok(doc)
}

pub fn stage<T>(target: &Path, tool: &str, write: impl FnOnce(&Path) -> Result<T>) -> Result<T> {
    let parent = target.parent().context("output parent")?;
    let stage = parent.join(format!(
        ".violet-{tool}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    fs::create_dir(&stage)?;
    let result = (|| -> Result<T> {
        let report = write(&stage)?;
        ensure!(
            fs::symlink_metadata(target).is_err(),
            "output appeared during export"
        );
        fs::rename(&stage, target)?;
        Ok(report)
    })();
    if result.is_err() {
        // The unique, newly-created staging directory is the only cleanup target.
        let _ = fs::remove_dir_all(&stage);
    }
    result
}
