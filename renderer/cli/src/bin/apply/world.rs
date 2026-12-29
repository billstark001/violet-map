use super::Replacements;
use anyhow::{Context, Result, bail, ensure};
use flate2::{Compression, bufread::GzDecoder, write::GzEncoder};
use std::{
    fs,
    path::{Path, PathBuf},
};
use valence_nbt::{Compound, List, Value, to_binary};

#[path = "../common/save.rs"]
mod save;
pub use save::{decode, target};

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
    save::stage(target, "apply", |stage| {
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
        Ok(())
    })
}
