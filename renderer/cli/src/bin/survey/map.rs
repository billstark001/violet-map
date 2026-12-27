//! Schematic colors. These group related materials, without guessing a
//! resource pack or requiring a client installation.
use super::{Surface, output};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::Value;
use std::path::Path;

#[derive(Deserialize)]
struct Rules {
    foliage: String,
    water: String,
    containers: String,
    colors: serde_json::Map<String, Value>,
}

pub struct Style {
    pub skip: bool,
    pub matched: bool,
    pub container: bool,
    color: [u8; 3],
}

fn matches(name: &str, pattern: &str) -> bool {
    let value = if pattern.contains(':') {
        name
    } else {
        let Some(local) = name.strip_prefix("minecraft:") else {
            return false;
        };
        local
    };
    violet_core::resources::matches(pattern, value)
}

pub fn styles(palette: &[Value], ignore: &[String], find: &[String]) -> Result<Vec<Style>> {
    let rules: Rules = serde_json::from_str(include_str!("style.json"))?;
    palette
        .iter()
        .map(|state| {
            let name = state["name"].as_str().context("invalid block name")?;
            let any = |s: &str| s.split_whitespace().any(|p| matches(name, p));
            let skip = ignore.iter().any(|p| match p.as_str() {
                "foliage" => any(&rules.foliage),
                "water" => any(&rules.water),
                _ => matches(name, p),
            });
            let color = rules
                .colors
                .iter()
                .find(|(s, _)| any(s))
                .map(|(_, v)| serde_json::from_value(v.clone()))
                .transpose()?
                .unwrap_or([161, 137, 162]);
            Ok(Style {
                skip,
                matched: find.iter().any(|p| matches(name, p)),
                container: any(&rules.containers),
                color,
            })
        })
        .collect()
}

pub fn write(path: &Path, surface: &Surface, styles: &[Style], scale: usize) -> Result<()> {
    let w = surface[0].len() * scale;
    let h = surface.len() * scale;
    ensure!(
        w.saturating_mul(h) <= 32 << 20,
        "PNG too large, reduce --scale"
    );
    let mut data = Vec::<u8>::with_capacity(w * h * 3);
    for (z, row) in surface.iter().enumerate() {
        let start = data.len();
        for (x, &cell) in row.iter().enumerate() {
            let rgb = if let Some((y, id)) = cell {
                let north = surface[z.saturating_sub(1)][x].map_or(y, |p| p.0);
                let west = row[x.saturating_sub(1)].map_or(y, |p| p.0);
                let shade = 14 * (y - north).clamp(-2, 2) + 9 * (y - west).clamp(-2, 2);
                styles[id as usize]
                    .color
                    .map(|v| (i32::from(v) + shade).clamp(0, 255) as u8)
            } else {
                [23, 28, 38]
            };
            for _ in 0..scale {
                data.extend(rgb);
            }
        }
        for _ in 1..scale {
            data.extend_from_within(start..start + w * 3);
        }
    }
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, w as u32, h as u32);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(&data)?;
    writer.finish()?;
    output::write_png(path, &bytes)
}
