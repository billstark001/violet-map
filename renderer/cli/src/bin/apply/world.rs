use super::Replacements;
use anyhow::{Context, Result, bail, ensure};
use flate2::{Compression, bufread::GzDecoder, write::GzEncoder};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};
use valence_nbt::{Compound, List, Value, from_binary, to_binary};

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

fn exclude(path: &Path) -> bool {
    let leaf = path
        .file_name()
        .unwrap()
        .to_string_lossy()
        .to_ascii_lowercase();
    let base = path.parent().unwrap();
    if base.as_os_str().is_empty()
        && matches!(
            leaf.as_str(),
            "backups" | "session.lock" | "level.dat_old" | "worldmirror_meta.json"
        )
    {
        return true;
    }
    // WorldMirror's capture database and Distant Horizons' derived meshes
    // belong to the source, including SQLite WAL and journal side files.
    if base.file_name().is_some_and(|v| v == "data") {
        for db in ["world_mirror.sqlite", "distanthorizons.sqlite"] {
            if leaf == db || leaf.strip_prefix(db).is_some_and(|s| s.starts_with('-')) {
                return true;
            }
        }
    }
    false
}

fn regular(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return false;
        } // reparse point
    }
    meta.is_file() || meta.is_dir()
}

pub fn inventory(save: &Path) -> Result<Vec<PathBuf>> {
    let mut directories = vec![PathBuf::new()];
    let mut files = Vec::new();
    while let Some(dir) = directories.pop() {
        for item in fs::read_dir(save.join(&dir))? {
            let item = item?;
            let rel = dir.join(item.file_name());
            if exclude(&rel) {
                continue;
            }
            let meta = fs::symlink_metadata(item.path())?;
            ensure!(
                regular(&meta),
                "unsupported link or special file: {}",
                rel.display()
            );
            if meta.is_dir() {
                directories.push(rel);
            } else {
                files.push(rel);
            }
        }
    }
    files.sort();
    Ok(files)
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

fn load_gzip(path: &Path) -> Result<(Compound, String)> {
    let bytes = fs::read(path).with_context(|| format!("opening {}", path.display()))?;
    decode(GzDecoder::new(bytes.as_slice()))
}

fn as_gzip(doc: &Compound, root: &str) -> Result<Vec<u8>> {
    let mut enc = GzEncoder::new(Vec::new(), Compression::default());
    to_binary(doc, &mut enc, root)?;
    Ok(enc.finish()?)
}

pub fn metadata(
    save: &Path,
    name: &str,
    view: Option<[f64; 5]>,
    files: &mut Replacements,
) -> Result<String> {
    let (mut level, root) = load_gzip(&save.join("level.dat"))?;
    let Some(Value::Compound(data)) = level.get_mut("Data") else {
        bail!("missing level Data");
    };
    data.insert("LevelName", name);
    let outcome = match view {
        Some(coords) => place_spectator(save, data, coords, files)?,
        None => "not requested",
    };
    files.insert("level.dat".into(), as_gzip(&level, &root)?);
    Ok(outcome.to_owned())
}

fn place_spectator(
    save: &Path,
    data: &Compound,
    view: [f64; 5],
    files: &mut Replacements,
) -> Result<&'static str> {
    let Some(Value::IntArray(uuid)) = data.get("singleplayer_uuid") else {
        return Ok("unchanged: no singleplayer_uuid");
    };
    let [a, b, c, d] = uuid.as_slice() else {
        return Ok("unchanged: malformed singleplayer_uuid");
    };
    let rel = PathBuf::from(format!(
        "players/data/{a:08x}-{:04x}-{:04x}-{:04x}-{:04x}{d:08x}.dat",
        *b as u32 >> 16,
        *b as u16,
        *c as u32 >> 16,
        *c as u16
    ));
    if !save.join(&rel).try_exists()? {
        return Ok("unchanged: no local player file");
    }
    let (mut player, root) = load_gzip(&save.join(&rel))?;
    if player.get("UUID") != data.get("singleplayer_uuid") {
        return Ok("unchanged: player UUID mismatch");
    }
    if !matches!(player.get("playerGameType"), Some(Value::Int(3)))
        || !matches!(player.get("Dimension"), Some(Value::String(dim)) if dim=="minecraft:overworld")
    {
        return Ok("unchanged: local player is not spectating the overworld");
    }
    player.insert("Pos", List::Double(view[..3].to_vec()));
    player.insert(
        "Rotation",
        List::Float(vec![view[3] as f32, view[4] as f32]),
    );
    files.insert(rel, as_gzip(&player, &root)?);
    Ok("positioned local spectator")
}

/// All transformations are validated in memory first. Only ever copy
/// regular files into an empty tree. Never write through a hard link.
pub fn publish(
    source: &Path,
    target: &Path,
    files: &[PathBuf],
    replacements: &Replacements,
) -> Result<()> {
    let parent = target.parent().context("output parent")?;
    let stage = parent.join(format!(
        ".violet-apply-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    fs::create_dir(&stage)?;
    let result = (|| -> Result<()> {
        for file in files {
            if file == Path::new("level.dat") {
                continue;
            }
            let dst = stage.join(file);
            fs::create_dir_all(dst.parent().context("output directory")?)?;
            if let Some(data) = replacements.get(file) {
                fs::write(&dst, data)?;
            } else {
                fs::copy(source.join(file), &dst)
                    .with_context(|| format!("copying {}", file.display()))?;
            }
        }
        fs::write(
            stage.join("level.dat"),
            &replacements[Path::new("level.dat")],
        )?;
        ensure!(
            fs::symlink_metadata(target).is_err(),
            "output was created during copy"
        );
        fs::rename(&stage, target)?;
        Ok(())
    })();
    if result.is_err() {
        // The unique, newly-created staging directory is the only cleanup target.
        let _ = fs::remove_dir_all(&stage);
    }
    result
}
