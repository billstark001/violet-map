//! Shared resource index. Each archive clone has its own cursor over the same
//! compressed bytes and central directory. Only the selected entries inflate.
use super::{AtomicU64, Relaxed};
use anyhow::{Context, Result, ensure};
use std::{
    collections::HashMap,
    fs,
    io::{Cursor, Read},
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};
use zip::ZipArchive;

#[derive(Clone)]
pub(super) struct Bytes(Arc<Vec<u8>>);

impl AsRef<[u8]> for Bytes {
    fn as_ref(&self) -> &[u8] {
        self.0.as_slice()
    }
}

type Archive = ZipArchive<Cursor<Bytes>>;

enum Layer {
    Zip(Archive),
    Directory {
        root: PathBuf,
        assets: HashMap<String, PathBuf>,
    },
}

pub(super) enum Input<'a> {
    Disk(PathBuf),
    Zip(&'a Archive, usize),
}

fn link(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Also exclude junctions and other reparse points.
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    meta.is_symlink()
}

fn metadata(path: &Path) -> Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(m) => Ok((!link(&m)).then_some(m)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn component(value: &str) -> bool {
    !value.is_empty()
        && !value.starts_with('.')
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_.-".contains(&b))
}

fn valid(key: &str) -> bool {
    key.len() <= 1024 && key.split('/').count() <= 34 && key.split('/').all(component)
}

// A directory mtime alone won't change when a nested PNG is overwritten.
// Check the ordered layers and all regular files in unpacked packs. ZIP
// layers need only one stat each; don't reread the JAR on each selection.
#[derive(PartialEq)]
pub(crate) struct Stamp(Vec<(PathBuf, u64, SystemTime)>);

impl Stamp {
    pub(crate) fn read(paths: &[PathBuf]) -> Result<Self> {
        let mut stamp = Self(Vec::new());
        for path in paths {
            let path = std::path::absolute(path)?;
            let meta = metadata(&path)?.context("missing pack or symlink")?;
            stamp.visit(path, meta, 0)?;
        }
        Ok(stamp)
    }

    fn visit(&mut self, path: PathBuf, meta: fs::Metadata, depth: usize) -> Result<()> {
        ensure!(
            self.0.len() < 131072 && depth <= 34,
            "pack inventory limit exceeded"
        );
        if meta.is_dir() {
            // Directory metadata may be stale on Windows. The sorted file
            // inventory already captures added, renamed or deleted children.
            self.0.push((path.clone(), 0, SystemTime::UNIX_EPOCH));
            let mut children = Vec::new();
            for entry in fs::read_dir(path)? {
                let entry = entry?;
                if entry.file_name().to_str().is_some_and(component) {
                    ensure!(children.len() < 131072, "pack inventory limit exceeded");
                    children.push(entry.path());
                }
            }
            children.sort_unstable();
            for child in children {
                if let Some(meta) = metadata(&child)? {
                    self.visit(child, meta, depth + 1)?;
                }
            }
        } else {
            self.0.push((path, meta.len(), meta.modified()?));
        }
        Ok(())
    }
}

pub(super) fn charge(len: u64, remaining: &AtomicU64) -> Result<()> {
    ensure!(
        remaining
            .try_update(Relaxed, Relaxed, |n| n.checked_sub(len))
            .is_ok(),
        "resource pack byte limit exceeded"
    );
    Ok(())
}

fn read_limited(reader: impl Read, len: u64, remaining: &AtomicU64) -> Result<Vec<u8>> {
    charge(len, remaining)?;
    let mut bytes = Vec::with_capacity(len as usize);
    reader.take(len + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 == len,
        "resource size differs from index"
    );
    Ok(bytes)
}

impl Input<'_> {
    pub(super) fn display(&self) -> String {
        match self {
            Self::Disk(path) => path.display().to_string(),
            Self::Zip(archive, index) => archive
                .name_for_index(*index)
                .unwrap_or_default()
                .to_owned(),
        }
    }
}

pub(super) fn read(input: &Input<'_>, remaining: &AtomicU64) -> Result<Vec<u8>> {
    let load = || -> Result<_> {
        match input {
            Input::Disk(path) => {
                let meta = metadata(path)?
                    .filter(fs::Metadata::is_file)
                    .context("expected a regular resource file")?;
                read_limited(fs::File::open(path)?, meta.len(), remaining)
            }
            Input::Zip(archive, n) => {
                let mut local = (*archive).clone();
                let file = local.by_index(*n)?;
                let len = file.size();
                read_limited(file, len, remaining)
            }
        }
    };
    load().with_context(|| format!("reading {}", input.display()))
}

fn inventory(
    dir: &Path,
    prefix: &str,
    depth: usize,
    remaining: &mut usize,
    out: &mut HashMap<String, PathBuf>,
) -> Result<()> {
    ensure!(
        depth <= 32,
        "resource pack directory nesting limit exceeded"
    );
    for entry in fs::read_dir(dir)? {
        *remaining = remaining
            .checked_sub(1)
            .context("resource pack directory entry limit exceeded")?;
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if !component(&name) {
            continue;
        }
        let meta = entry.metadata()?;
        if link(&meta) {
            continue;
        }
        if meta.is_dir() {
            if depth == 1
                && !matches!(
                    name.as_str(),
                    "blockstates" | "models" | "textures" | "violet_map"
                )
            {
                continue;
            }
            inventory(
                &entry.path(),
                &format!("{prefix}{name}/"),
                depth + 1,
                remaining,
                out,
            )?;
        } else if meta.is_file() && depth >= 2 {
            out.insert(format!("{prefix}{name}"), entry.path());
        }
    }
    Ok(())
}

impl Layer {
    fn open(path: &Path, bytes: &AtomicU64, entries: &mut usize) -> Result<Self> {
        let meta = metadata(path)?.context("expected a regular directory, JAR or ZIP")?;
        if meta.is_dir() {
            let base = path.join("assets");
            let assets_dir = if metadata(&base)?.is_some_and(|m| m.is_dir()) {
                &base
            } else {
                path
            };
            let mut assets = HashMap::new();
            inventory(assets_dir, "assets/", 0, entries, &mut assets)?;
            Ok(Self::Directory {
                root: path.to_owned(),
                assets,
            })
        } else {
            ensure!(meta.is_file(), "expected a regular resource archive");
            let data = read_limited(fs::File::open(path)?, meta.len(), bytes)?;
            Self::archive(data, entries)
        }
    }

    fn archive(data: Vec<u8>, entries: &mut usize) -> Result<Self> {
        let zip = ZipArchive::new(Cursor::new(Bytes(Arc::new(data))))?;
        *entries = entries
            .checked_sub(zip.len())
            .context("resource archive entry limit exceeded")?;
        Ok(Self::Zip(zip))
    }

    // Asset IDs never become filesystem paths. Extra keys (version.json and
    // biome definitions) are checked component by component, including links.
    fn find(&self, key: &str) -> Result<Option<Input<'_>>> {
        if !valid(key) {
            return Ok(None);
        }
        match self {
            Self::Zip(archive) => {
                let Some(n) = archive.index_for_name(key) else {
                    return Ok(None);
                };
                let regular = archive.clone().by_index_raw(n)?.is_file();
                Ok(regular.then_some(Input::Zip(archive, n)))
            }
            Self::Directory { root, assets } => {
                if key.starts_with("assets/") {
                    return Ok(assets.get(key).cloned().map(Input::Disk));
                }
                let mut path = root.clone();
                let mut parts = key.split('/').peekable();
                while let Some(part) = parts.next() {
                    path.push(part);
                    let Some(m) = metadata(&path)? else {
                        return Ok(None);
                    };
                    if parts.peek().is_none() {
                        return Ok(m.is_file().then_some(Input::Disk(path)));
                    }
                    if !m.is_dir() {
                        return Ok(None);
                    }
                }
                Ok(None)
            }
        }
    }

    fn renderers(&self) -> Vec<&str> {
        fn registration(key: &&str) -> bool {
            key.strip_prefix("assets/")
                .and_then(|s| s.strip_suffix("/violet_map/renderers.json"))
                .is_some_and(component)
        }
        let mut keys: Vec<_> = match self {
            Self::Zip(archive) => archive.file_names().filter(registration).collect(),
            Self::Directory { assets, .. } => assets
                .keys()
                .map(String::as_str)
                .filter(registration)
                .collect(),
        };
        keys.sort_unstable();
        keys
    }
}

#[derive(Default)]
pub struct Sources {
    layers: Vec<Layer>,
}

fn asset(id: &str, kind: &str, suffix: &str) -> Option<String> {
    let (ns, path) = id.split_once(':')?;
    component(ns).then(|| format!("assets/{ns}/{kind}/{path}{suffix}"))
}

impl Sources {
    pub fn open(paths: &[PathBuf]) -> Result<Self> {
        let mut remaining = 131072;
        let compressed = AtomicU64::new(256 * 1024 * 1024);
        let mut layers = Vec::new();
        for path in paths {
            layers.push(
                Layer::open(path, &compressed, &mut remaining)
                    .with_context(|| format!("opening pack {}", path.display()))?,
            );
        }
        Ok(Self { layers })
    }

    pub fn extras(&self, keys: &[String]) -> Result<HashMap<String, Vec<u8>>> {
        let budget = AtomicU64::new(32 * 1024 * 1024);
        let mut out = HashMap::new();
        for key in keys {
            if let Some(input) = self.lookup(key, false)? {
                out.insert(key.clone(), read(&input, &budget)?);
            }
        }
        Ok(out)
    }

    pub(super) fn empty(&self) -> bool {
        self.layers.is_empty()
    }

    // The client JAR is the bottom layer. Project registrations and built-in
    // models override it, and explicit user packs override those in CLI order.
    fn client(&self) -> bool {
        matches!(self.layers.first(), Some(Layer::Zip(zip)) if zip.index_for_name("version.json").is_some())
    }

    fn lookup(&self, key: &str, skip_client: bool) -> Result<Option<Input<'_>>> {
        for layer in self
            .layers
            .iter()
            .skip(usize::from(skip_client && self.client()))
            .rev()
        {
            if let Some(input) = layer.find(key)? {
                return Ok(Some(input));
            }
        }
        Ok(None)
    }

    pub(super) fn json(&self, kind: &str, id: &str, builtin: bool) -> Result<Option<Input<'_>>> {
        let Some(key) = asset(id, kind, ".json") else {
            return Ok(None);
        };
        self.lookup(&key, builtin)
    }

    pub(super) fn renderers(&self) -> Result<Vec<(bool, Input<'_>)>> {
        let mut out = Vec::new();
        for (i, layer) in self.layers.iter().enumerate() {
            for key in layer.renderers() {
                if let Some(input) = layer.find(key)? {
                    out.push((i == 0 && self.client(), input));
                }
            }
        }
        Ok(out)
    }

    pub(super) fn texture(&self, name: &str) -> Result<(Option<Input<'_>>, Option<Input<'_>>)> {
        let Some(key) = asset(name, "textures", ".png") else {
            return Ok((None, None));
        };
        let meta = format!("{key}.mcmeta");
        let mut animation = None;
        for layer in self.layers.iter().rev() {
            if animation.is_none() {
                animation = layer.find(&meta)?;
            }
            if let Some(png) = layer.find(&key)? {
                return Ok((Some(png), animation));
            }
        }
        Ok((None, animation))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::atlas::Atlas;
    use serde_json::json;
    use std::io::Write;
    use zip::{ZipWriter, write::SimpleFileOptions};

    fn archive(entries: &[(&str, &[u8])]) -> Result<Layer> {
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        for (name, bytes) in entries {
            writer.start_file(*name, SimpleFileOptions::default())?;
            writer.write_all(bytes)?;
        }
        let data = writer.finish()?.into_inner();
        let mut remaining = 100;
        Layer::archive(data, &mut remaining)
    }

    fn rgba_png(edge: u32, rgba: &[u8]) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        let mut png = png::Encoder::new(&mut bytes, edge, edge);
        png.set_color(png::ColorType::Rgba);
        png.write_header()?.write_image_data(rgba)?;
        Ok(bytes)
    }

    #[test]
    fn native_atlas_preserves_static_parts_sprite_ids_and_every_texel() -> Result<()> {
        // The opaque 2x2 part sorts after the translucent 1x1 body by ID,
        // but must come first on the shelf because it is taller.
        let body = [11, 22, 33, 128];
        let corners = [
            [255, 0, 0, 255],
            [0, 255, 0, 255],
            [0, 0, 255, 255],
            [255, 255, 0, 255],
        ];
        let layer = archive(&[
            ("version.json", br#"{"id":"test"}"#),
            (
                "assets/test/blockstates/fixture.json",
                br#"{"variants":{"":{"model":"test:block/base"}}}"#,
            ),
            (
                "assets/test/models/block/base.json",
                br#"{"textures":{"all":"test:block/base"}}"#,
            ),
            (
                "assets/test/models/block/part.json",
                br#"{"textures":{"all":"test:block/part"}}"#,
            ),
            (
                "assets/test/violet_map/renderers.json",
                br#"{"blocks":{"test:fixture":[{"model":"test:block/part"}]}}"#,
            ),
            ("assets/test/textures/block/base.png", &rgba_png(1, &body)?),
            (
                "assets/test/textures/block/part.png",
                &rgba_png(2, corners.as_flattened())?,
            ),
        ])?;
        let mut doc = json!({
            "palette":[{"name":"test:fixture"}], "entities":[], "blockEntities":[], "atlas":{}
        });
        let mut atlas = Atlas::empty();
        Sources {
            layers: vec![layer],
        }
        .apply_all(&mut doc, &mut atlas)?;
        assert_eq!(
            doc["bundle"],
            json!({
                "blockstates":{"test:fixture":{"variants":{"":{"model":"test:block/base"}}}},
                "models":{
                    "test:block/base":{"textures":{"all":"test:block/base"}},
                    "test:block/part":{"textures":{"all":"test:block/part"}}
                },
                "renderers":{"blocks":{"test:fixture":[{"model":"test:block/part"}]},"entities":{},"blockEntities":{}},
                "textureAnimations":{}
            })
        );
        assert_eq!(
            doc["textureHasAlpha"],
            json!({
                "__missing__":false, "test:block/base":true, "test:block/part":false
            })
        );
        let ids: Vec<_> = doc["atlas"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(ids, ["__missing__", "test:block/base", "test:block/part"]);
        assert_eq!((atlas.width, atlas.height), (64, 64));
        assert_eq!(
            doc["atlas"],
            json!({
                "__missing__":{"u0":0.125,"v0":0.125,"u1":0.375,"v1":0.375},
                "test:block/base":{"u0":0.125,"v0":0.625,"u1":0.140625,"v1":0.640625},
                "test:block/part":{"u0":0.625,"v0":0.125,"u1":0.65625,"v1":0.15625}
            })
        );
        // Independent expected image. Each edge texel extends eight pixels
        // into the gutter, including corners. Unused shelf pixels stay zero.
        assert_eq!(atlas.pixels.len(), 64 * 64 * 4);
        for (i, &pixel) in atlas.pixels.as_chunks::<4>().0.iter().enumerate() {
            let (x, y) = (i % 64, i / 64);
            let expected = match (x, y) {
                (0..32, 0..32) if (x < 16) == (y < 16) => [0, 0, 0, 255],
                (0..32, 0..32) => [248, 0, 248, 255],
                (32..50, 0..18) => corners[2 * usize::from(y >= 9) + usize::from(x >= 41)],
                (0..17, 32..49) => body,
                _ => [0; 4],
            };
            assert_eq!(pixel, expected, "pixel ({x}, {y})");
        }
        Ok(())
    }

    #[test]
    fn jar_then_builtin_then_user_zip_only_read_selected_assets() -> Result<()> {
        let jar = archive(&[
            ("version.json", br#"{"id":"test"}"#),
            ("data/minecraft/worldgen/biome/test.json", b"biome"),
            (
                "assets/test/blockstates/foo.json",
                br#"{"variants":{"":{"model":"test:block/foo"}}}"#,
            ),
            ("assets/test/models/block/foo.json", b"not selected"),
            ("assets/test/models/block/other.json", b"unrelated"),
            (
                "assets/test/violet_map/renderers.json",
                br#"{"entities":{"test:mob":{"model":"test:block/other"}}}"#,
            ),
            ("assets/test/textures/block/bar.png", b"overridden"),
            ("assets/test/textures/block/bar.png.mcmeta", b"overridden"),
            ("assets/test/textures/block/other.png", b"unrelated"),
        ])?;
        let pixels = rgba_png(1, &[11, 22, 33, 128])?;
        let pack = archive(&[
            ("assets/test/textures/block/bar.png", &pixels),
            (
                "assets/test/models/block/bar.json",
                br#"{"textures":{"all":"test:block/bar"}}"#,
            ),
            (
                "assets/test/violet_map/renderers.json",
                br#"{"entities":{"test:unused":{"model":"test:block/other"}}}"#,
            ),
        ])?;
        let sources = Sources {
            layers: vec![jar, pack],
        };
        let extra = sources.extras(&[
            "version.json".into(),
            "data/minecraft/worldgen/biome/test.json".into(),
            "../version.json".into(),
            "missing.json".into(),
        ])?;
        assert_eq!(extra.len(), 2);
        assert_eq!(extra["data/minecraft/worldgen/biome/test.json"], b"biome");
        let mut doc = json!({
            "palette":[{"name":"test:foo"}],"entities":[{"id":"test:mob"}],
            "bundle":{
                "models":{
                    "test:block/foo":{"parent":"test:block/bar","textures":{"particle":"missingno"}},
                    "test:block/bar":{"textures":{"all":"test:block/other"}}
                },
                "renderers":{"entities":{"test:mob":{"model":"test:block/foo"}}}
            },
            "atlas":{},"textureHasAlpha":{}
        });
        let mut atlas = Atlas {
            width: 1,
            height: 1,
            pixels: vec![0; 4],
            table: Vec::new(),
        };
        sources.apply_all(&mut doc, &mut atlas)?;
        assert_eq!(
            doc["bundle"]["renderers"]["entities"]["test:mob"]["model"],
            "test:block/foo"
        );
        assert_eq!(
            doc["bundle"]["models"]["test:block/bar"]["textures"]["all"],
            "test:block/bar"
        );
        assert_eq!(doc["atlas"].as_object().unwrap().len(), 3);
        assert!(
            doc["atlas"]["__missing__"].is_object()
                && doc["atlas"]["minecraft:missingno"].is_object()
        );
        assert_eq!(doc["textureHasAlpha"]["test:block/bar"], true);
        assert!(doc["bundle"]["textureAnimations"]["test:block/bar"].is_null());
        Ok(())
    }
}
