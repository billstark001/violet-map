//! Match the web atlas builder's nearest sampling, eight-pixel bleed padding
//! and per-tick interpolation. Repack old tiles as well as replacements so
//! layering several high-resolution packs never retains obsolete pixels.
use super::{Atlas, AtomicU64, Entries, Sources, charge, object, read, read_json};
use anyhow::{Context, Result, bail, ensure};
use rayon::prelude::*;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Cursor,
    sync::Arc,
};

const PAD: usize = 8;
const MIB: usize = 1024 * 1024;
const MAX_TILE: usize = 256;
const MAX_FRAMES: usize = 4096;

struct Sprite {
    w: usize,
    h: usize,
    frames: Vec<Vec<u8>>,
    times: Vec<usize>,
}

// Retain source budget costs as well as decoded animation frames. A warm
// selection must pass the same byte, pixel and frame limits as a cold one.
pub(super) struct Tile {
    sprite: Arc<Sprite>,
    animation: Option<Value>,
    png_bytes: usize,
    meta_bytes: usize,
    decoded: usize,
}

pub(super) type Cache = Entries<String, Arc<Tile>, { 32 * MIB }>;

fn integer(v: &Value, default: usize) -> usize {
    v.as_f64().map_or(default, |n| n as usize)
}

fn animation(meta: &Value) -> Option<Value> {
    let a = &meta["animation"];
    if !a.is_object() {
        return None;
    }
    let mut def = json!({"frametime":integer(&a["frametime"],1).max(1)});
    if a["interpolate"] == true {
        def["interpolate"] = json!(true);
    }
    if let Some(values) = a["frames"].as_array() {
        let frames: Vec<_> = values
            .iter()
            .filter_map(|f| {
                if f.is_number() {
                    return Some(json!({"index":integer(f,0)}));
                }
                let mut entry = json!({"index":f["index"].as_f64()? as usize});
                if f["time"].is_number() {
                    entry["time"] = json!(integer(&f["time"], 1).max(1));
                }
                Some(entry)
            })
            .take(512)
            .collect();
        if !frames.is_empty() {
            def["frames"] = Value::Array(frames);
        }
    }
    Some(def)
}

impl Sprite {
    fn missing() -> Self {
        let mut tile = Vec::with_capacity(16 * 16 * 4);
        for y in 0..16 {
            for x in 0..16 {
                let value = if (x < 8) == (y < 8) { 0 } else { 248 };
                tile.extend_from_slice(&[value, 0, value, 255]);
            }
        }
        Self {
            w: 16,
            h: 16,
            frames: vec![tile],
            times: vec![1],
        }
    }

    fn sample(
        w: usize,
        h: usize,
        available: usize,
        def: Option<&Value>,
        sample: impl Fn(usize) -> Vec<u8>,
    ) -> Self {
        let a = def.unwrap_or(&Value::Null);
        let duration = integer(&a["frametime"], 1).clamp(1, 255);
        let limit = 2 * MIB / (w * h);
        let sequence: Vec<_> = if let Some(list) = a["frames"].as_array().filter(|v| !v.is_empty())
        {
            list.iter()
                .take(512.min(limit))
                .map(|v| {
                    (
                        integer(&v["index"], 0).min(available - 1),
                        integer(&v["time"], duration).clamp(1, 255),
                    )
                })
                .collect()
        } else {
            (0..available.min(512).min(limit))
                .map(|i| (i, duration))
                .collect()
        };
        let (frames, times): (Vec<_>, Vec<_>) =
            sequence.into_iter().map(|(i, t)| (sample(i), t)).unzip();
        let count = times.iter().sum::<usize>();
        if a["interpolate"] != true || frames.len() < 2 || count > MAX_FRAMES.min(limit) {
            return Self {
                w,
                h,
                frames,
                times,
            };
        }
        let mut blended = Vec::with_capacity(count);
        for (i, from) in frames.iter().enumerate() {
            let to = &frames[(i + 1) % frames.len()];
            for tick in 0..times[i] {
                let t = tick as f64 / times[i] as f64;
                blended.push(
                    from.iter()
                        .zip(to)
                        .map(|(&v, &u)| (v as f64 * (1. - t) + u as f64 * t).round() as u8)
                        .collect(),
                );
            }
        }
        Self {
            w,
            h,
            frames: blended,
            times: vec![1; count],
        }
    }

    fn decode(bytes: Vec<u8>, def: Option<&Value>, decoded: &mut usize) -> Result<Self> {
        let mut decoder = png::Decoder::new(Cursor::new(bytes));
        decoder.set_transformations(png::Transformations::normalize_to_color8());
        decoder.set_ignore_text_chunk(true);
        decoder.set_ignore_iccp_chunk(true);
        let mut reader = decoder.read_info()?;
        let (width, height) = reader.info().size();
        ensure!(
            (1..=4096).contains(&width) && (1..=4096).contains(&height),
            "source dimensions exceed 4096px"
        );
        let (width, height) = (width as usize, height as usize);
        *decoded = decoded
            .checked_sub(width * height * 4)
            .context("decoded texture budget exceeded")?;
        let mut data = vec![0; reader.output_buffer_size().context("oversized PNG")?];
        let info = reader.next_frame(&mut data)?;
        ensure!(
            info.bit_depth == png::BitDepth::Eight
                && info.width as usize == width
                && info.height as usize == height,
            "expected a complete PNG image"
        );
        let channels = info.color_type.samples();
        ensure!(
            info.color_type != png::ColorType::Indexed && (1..=4).contains(&channels),
            "unsupported PNG channels"
        );
        let edge = width.min(height);
        let (sw, sh, available) = if def.is_some() {
            (edge, edge, height / edge)
        } else {
            (width, height, 1)
        };
        let scale = (MAX_TILE as f64 / sw.max(sh) as f64).min(1.);
        let [w, h] = [sw, sh].map(|size| ((size as f64 * scale).round() as usize).max(1));
        let sprite = Self::sample(w, h, available, def, |frame| {
            let mut tile = Vec::with_capacity(4 * w * h);
            for y in 0..h {
                let row = (frame * sh + y * sh / h) * width;
                for x in 0..w {
                    let i = (row + x * sw / w) * channels;
                    let rgba = match data[i..i + channels] {
                        [r, g, b, a] => [r, g, b, a],
                        [r, g, b] => [r, g, b, 255],
                        [g, a] => [g, g, g, a],
                        [g] => [g, g, g, 255],
                        _ => unreachable!(),
                    };
                    tile.extend_from_slice(&rgba);
                }
            }
            tile
        });
        Ok(sprite)
    }

    fn existing(atlas: &Atlas, rect: &Value, remaining: &mut usize) -> Result<Self> {
        let a = &rect["animation"];
        let entries = a["frames"]
            .as_array()
            .filter(|frames| !frames.is_empty())
            .map_or_else(|| std::slice::from_ref(rect), Vec::as_slice);
        ensure!(
            entries.len() <= MAX_FRAMES,
            "too many existing sprite frames"
        );
        let mut sprite = Self {
            w: 0,
            h: 0,
            frames: Vec::new(),
            times: Vec::new(),
        };
        for (i, frame) in entries.iter().enumerate() {
            let coord = |key: &str, n: u32| -> Result<usize> {
                let c = frame[key].as_f64().context("invalid atlas coordinate")?;
                ensure!((0.0..=1.0).contains(&c), "atlas coordinate outside texture");
                Ok((c * n as f64).round() as usize)
            };
            let (x, x1) = (coord("u0", atlas.width)?, coord("u1", atlas.width)?);
            let (y, y1) = (coord("v0", atlas.height)?, coord("v1", atlas.height)?);
            ensure!(x < x1 && y < y1, "empty sprite rectangle");
            let (w, h) = (x1 - x, y1 - y);
            ensure!(
                i == 0 || (w, h) == (sprite.w, sprite.h),
                "inconsistent animation frame sizes"
            );
            (sprite.w, sprite.h) = (w, h);
            *remaining = remaining
                .checked_sub(w * h)
                .context("atlas pixel budget exceeded")?;
            let mut tile = Vec::with_capacity(w * h * 4);
            for row in y..y1 {
                let start = 4 * (row * atlas.width as usize + x);
                tile.extend_from_slice(&atlas.pixels[start..start + 4 * w]);
            }
            sprite.frames.push(tile);
            sprite.times.push(integer(&a["times"][i], 1).clamp(1, 255));
        }
        Ok(sprite)
    }
}

fn pack(doc: &mut Value, sprites: BTreeMap<String, Arc<Sprite>>) -> Result<Atlas> {
    // Power-of-two shelves and edge padding mirror assetPack.ts. Keep the
    // placeholder first regardless of the namespace of any custom sprite.
    let order: Vec<_> = sprites
        .get_key_value("__missing__")
        .into_iter()
        .chain(
            sprites
                .iter()
                .filter(|(key, _)| key.as_str() != "__missing__"),
        )
        .collect();
    // Keep IDs and animation table order stable. Place the tallest frames
    // together so large entity skins don't waste a row of small block tiles.
    let mut tiles: Vec<_> = order
        .iter()
        .flat_map(|(_, s)| std::iter::repeat_n((s.w + 2 * PAD, s.h + 2 * PAD), s.frames.len()))
        .enumerate()
        .collect();
    tiles.sort_by_key(|&(_, (_, h))| std::cmp::Reverse(h));
    let mut size = 1usize;
    let mut placements = vec![(0usize, 0usize); tiles.len()];
    let height = loop {
        if size > 2048 {
            bail!("texture atlas exceeds the 2048 x 2048 pack budget");
        }
        let (mut x, mut y, mut row) = (0, 0, 0);
        for &(index, (w, h)) in &tiles {
            if w > size {
                y = size + 1;
                break;
            }
            if x + w > size {
                x = 0;
                y += row;
                row = 0;
            }
            placements[index] = (x, y);
            row = row.max(h);
            x += w;
        }
        if y + row <= size {
            // Avoid quadrupling storage when one new skin spills over
            // the edge of a square. Align rows for the first four mip levels.
            break (y + row).next_multiple_of(16);
        }
        size *= 2;
    };
    let mut pixels = vec![0; size * height * 4];
    let mut positions = placements.into_iter();
    let mut index = json!({});
    for (name, s) in order {
        let mut rects = Vec::new();
        for frame in &s.frames {
            let (x, y) = positions.next().context("incomplete atlas layout")?;
            // Copy whole scanlines. Replicate the two edge texels and the
            // padded top/bottom rows without clamping every output pixel.
            let width = 4 * (s.w + 2 * PAD);
            let start = |v: usize| 4 * ((y + v) * size + x);
            for (v, src) in frame.chunks_exact(4 * s.w).enumerate() {
                let from = start(v + PAD);
                let dest = &mut pixels[from..from + width];
                dest[..4 * PAD]
                    .as_chunks_mut::<4>()
                    .0
                    .fill(src[..4].try_into().unwrap());
                dest[4 * PAD..width - 4 * PAD].copy_from_slice(src);
                dest[width - 4 * PAD..]
                    .as_chunks_mut::<4>()
                    .0
                    .fill(src[src.len() - 4..].try_into().unwrap());
            }
            for v in 0..PAD {
                pixels.copy_within(start(PAD)..start(PAD) + width, start(v));
                let bottom = start(PAD + s.h - 1);
                pixels.copy_within(bottom..bottom + width, start(PAD + s.h + v));
            }
            let u = |n: usize| (n + PAD) as f64 / size as f64;
            let v = |n: usize| (n + PAD) as f64 / height as f64;
            rects.push(json!({"u0":u(x),"v0":v(y),"u1":u(x+s.w),"v1":v(y+s.h)}));
        }
        let mut rect = rects[0].clone();
        if rects.len() > 1 {
            rect["animation"] = json!({"frames":rects,"times":s.times});
        }
        index[name] = rect;
    }
    doc["atlas"] = index;
    Ok(Atlas {
        width: size as u32,
        height: height as u32,
        pixels,
        table: Vec::new(),
    })
}

pub(super) fn overlay(
    doc: &mut Value,
    atlas: &Atlas,
    files: &Sources,
    mut names: BTreeSet<String>,
    metadata: &AtomicU64,
    cache: &mut Cache,
) -> Result<Option<Atlas>> {
    let existing = doc["atlas"].as_object().context("missing atlas index")?;
    names.extend(existing.keys().cloned());
    names.insert("__missing__".to_owned());
    ensure!(names.len() <= 2049, "atlas sprite limit exceeded");
    ensure!(
        Atlas::valid_size(atlas.width, atlas.height)
            && atlas.pixels.len() == 4 * atlas.width as usize * atlas.height as usize,
        "invalid base atlas size"
    );
    let mut sprites = BTreeMap::new();
    let compressed = AtomicU64::new(32 * MIB as u64);
    let (mut decoded, mut remaining, mut frames) = (64 * MIB, 4 * MIB, 32768usize);
    // Bound I/O with a shared byte budget. Decode in order so each sprite
    // stays within the remaining decoded and atlas pixel limits.
    let sources: Vec<_> = names
        .into_par_iter()
        .map(|name| -> Result<_> {
            if let Some(tile) = cache.items.get(&name) {
                charge(tile.png_bytes as u64, &compressed)?;
                charge(tile.meta_bytes as u64, metadata)?;
                return Ok((name, None, None, Some(tile.clone())));
            }
            let (png, meta) = files.texture(&name)?;
            let png = png
                .map(|path| read(&path, &compressed).map(|bytes| (path, bytes)))
                .transpose()?;
            let animation = meta.map(|path| read_json(&path, metadata)).transpose()?;
            Ok((name, png, animation, None))
        })
        .collect::<Result<_>>()?;
    if sources.iter().all(|(name, png, meta, cached)| {
        cached.is_none() && png.is_none() && meta.is_none() && existing.contains_key(name)
    }) {
        return Ok(None);
    }
    object(doc, "textureHasAlpha")?;
    object(&mut doc["bundle"], "textureAnimations")?;
    for (name, png, meta, cached) in sources {
        let rect = &doc["atlas"][&name];
        let overridden = cached.is_some() || png.is_some() || meta.is_some() || rect.is_null();
        let mut def = meta.as_ref().and_then(|m| animation(&m.data));
        let sprite = if let Some(tile) = cached {
            cache.hits += 1;
            decoded = decoded
                .checked_sub(tile.decoded)
                .context("decoded texture budget exceeded")?;
            def = tile.animation.clone();
            tile.sprite.clone()
        } else if let Some((path, bytes)) = png {
            cache.misses += 1;
            let png_bytes = bytes.len();
            let meta_bytes = meta.as_ref().map_or(0, |m| m.size);
            let before = decoded;
            let image = Arc::new(
                Sprite::decode(bytes, def.as_ref(), &mut decoded)
                    .with_context(|| format!("decoding {}", path.display()))?,
            );
            let cost = name.len() + meta_bytes + (4 * image.w * image.h + 32) * image.frames.len();
            cache.insert(
                name.clone(),
                Arc::new(Tile {
                    sprite: image.clone(),
                    animation: def.clone(),
                    png_bytes,
                    meta_bytes,
                    decoded: before - decoded,
                }),
                cost,
            );
            image
        } else if rect.is_null() {
            // Keep one tile per missing resource ID. In particular, the air
            // model uses minecraft:missingno in addition to __missing__.
            Arc::new(Sprite::missing())
        } else {
            let mut unpack_budget = remaining;
            let old = Sprite::existing(atlas, rect, &mut unpack_budget)?;
            if let Some(ref animation) = def {
                ensure!(
                    old.w <= MAX_TILE && old.h <= MAX_TILE,
                    "oversized animated sprite"
                );
                let image = Sprite::sample(old.w, old.h, old.frames.len(), Some(animation), |i| {
                    old.frames[i].clone()
                });
                Arc::new(image)
            } else {
                Arc::new(old)
            }
        };
        remaining = remaining
            .checked_sub(sprite.w * sprite.h * sprite.frames.len())
            .context("atlas pixel budget exceeded")?;
        frames = frames
            .checked_sub(sprite.frames.len())
            .context("atlas frame budget exceeded")?;
        if overridden {
            let defs = object(&mut doc["bundle"], "textureAnimations")?;
            if let Some(def) = def {
                defs.insert(name.clone(), def);
            } else {
                defs.shift_remove(&name);
            }
            let alpha = sprite.frames[0]
                .as_chunks::<4>()
                .0
                .iter()
                .any(|c| c[3] < 250);
            doc["textureHasAlpha"][&name] = Value::Bool(alpha);
        }
        sprites.insert(name, sprite);
    }
    Ok(Some(pack(doc, sprites)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_vertical_rgb_strip_and_interpolate_mcmeta() -> Result<()> {
        let mut bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut bytes, 1, 2);
            encoder.set_color(png::ColorType::Rgb);
            encoder.set_depth(png::BitDepth::Eight);
            encoder
                .write_header()?
                .write_image_data(&[255, 0, 0, 0, 0, 255])?;
        }
        let def = animation(&json!({"animation":{
            "frametime":2,"frames":[1,{"index":0,"time":1}],"interpolate":true
        }}));
        let mut decoded = 8;
        let sprite = Sprite::decode(bytes, def.as_ref(), &mut decoded)?;
        assert_eq!(decoded, 0);
        assert_eq!((sprite.w, sprite.h), (1, 1));
        assert_eq!(
            sprite.frames,
            [
                vec![0, 0, 255, 255],
                vec![128, 0, 128, 255],
                vec![255, 0, 0, 255]
            ]
        );
        assert_eq!(sprite.times, [1, 1, 1]);
        Ok(())
    }

    #[test]
    fn repack_preserves_existing_animation_and_rejects_bad_rectangles() -> Result<()> {
        let atlas = Atlas {
            width: 2,
            height: 1,
            pixels: vec![1, 2, 3, 0, 4, 5, 6, 255],
            table: Vec::new(),
        };
        let rect = json!({"animation":{"frames":[
            {"u0":0,"u1":0.5,"v0":0,"v1":1},
            {"u0":0.5,"u1":1,"v0":0,"v1":1}
        ],"times":[3,2]}});
        let mut budget = 4;
        let old = Sprite::existing(&atlas, &rect, &mut budget)?;
        let new = Sprite {
            w: 1,
            h: 1,
            frames: vec![vec![7, 8, 9, 255]],
            times: vec![1],
        };
        let mut doc = json!({});
        let mut next = pack(
            &mut doc,
            BTreeMap::from([
                ("test:old".to_string(), Arc::new(old)),
                ("test:new".to_string(), Arc::new(new)),
            ]),
        )?;
        assert_eq!((next.width, next.height), (64, 32));
        let restored = Sprite::existing(&next, &doc["atlas"]["test:old"], &mut budget)?;
        assert_eq!(restored.frames, [vec![1, 2, 3, 0], vec![4, 5, 6, 255]]);
        assert_eq!(restored.times, [3, 2]);
        // "new" sorts before "old" in the packed atlas. An existing mesh
        // still addresses the animated tile at zero after registration.
        let (lookup, textures) = next.extend_index(
            &doc["atlas"],
            &json!({"test:old":true}),
            &std::collections::HashMap::from([("test:old".to_owned(), 0)]),
        )?;
        assert_eq!(lookup["test:old"], 0);
        assert_eq!(lookup["test:new"], 1);
        assert!(textures[0].animated && textures[0].alpha);
        assert!(!textures[1].animated && !textures[1].alpha);
        let start = next.table[0][0] as usize;
        assert_eq!(next.table[0][1], 5.);
        assert_eq!(next.table[start], next.table[start + 2]);
        assert_ne!(next.table[start + 2], next.table[start + 3]);
        assert_eq!(next.table[start + 3], next.table[start + 4]);
        assert_eq!(budget, 0);
        assert!(Sprite::existing(&atlas, &rect, &mut budget).is_err());
        let bad = json!({"u0":0.5,"u1":1.1,"v0":0,"v1":1});
        budget = 4;
        assert!(Sprite::existing(&atlas, &bad, &mut budget).is_err());
        Ok(())
    }
}
