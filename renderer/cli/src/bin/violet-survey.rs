//! Read-only inspection of a world-space box. No client JAR or GPU required.
use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    env, fs,
    io::{self, BufWriter, Write},
    path::PathBuf,
};
use violet_core::mca;

#[path = "survey/map.rs"]
mod map;
#[path = "../output.rs"]
mod output;

const HELP: &str = r#"violet-survey --save WORLD --min X,Y,Z --max X,Y,Z [options]
Coordinates are inclusive. Bounds default to the extent of the requested points.
  --point X,Y,Z      Inspect a block, repeatable
  --slice AXIS=N     Return a plane of palette IDs (x, y or z), repeatable
  --surface          Include [worldY, paletteId] rows from north to south
  --ignore FILTER    Exclude from surface only (foliage,water or block globs)
  --find FILTER      List non-air blocks matching comma-separated globs
  --limit N          Limit returned matches (default 16384). Count stays exact
  --png FILE         North-up terrain map outside the save
  --scale N          Pixels per block (default 1)
  --json FILE        Write report to a new file outside the save (default stdout)
  --help             Show this usage"#;
type Point = [i32; 3];
type Surface = Vec<Vec<Option<(i32, u16)>>>;

#[derive(Default)]
struct Options {
    save: PathBuf,
    min: Point,
    max: Point,
    points: Vec<Point>,
    slices: Vec<(usize, i32)>,
    ignore: Vec<String>,
    find: Vec<String>,
    limit: usize,
    surface: bool,
    scale: usize,
    png: Option<PathBuf>,
    json: Option<PathBuf>,
}

fn point(value: &str) -> Result<Point> {
    let mut components = value.split(',');
    let mut result = [0; 3];
    for dst in &mut result {
        *dst = components.next().context("expected X,Y,Z")?.parse()?;
    }
    ensure!(components.next().is_none(), "expected X,Y,Z");
    Ok(result)
}

impl Options {
    fn parse(mut args: impl Iterator<Item = String>) -> Result<Self> {
        let mut opts = Self {
            scale: 1,
            limit: 16_384,
            ..Default::default()
        };
        let (mut min, mut max) = (None, None);
        while let Some(arg) = args.next() {
            let mut value = || {
                args.next()
                    .with_context(|| format!("missing value for {arg}"))
            };
            match arg.as_str() {
                "--save" => opts.save = value()?.into(),
                "--min" => min = Some(point(&value()?)?),
                "--max" => max = Some(point(&value()?)?),
                "--point" => opts.points.push(point(&value()?)?),
                "--surface" => opts.surface = true,
                "--ignore" => opts.ignore.extend(value()?.split(',').map(str::to_owned)),
                "--find" => opts.find.extend(value()?.split(',').map(str::to_owned)),
                "--limit" => opts.limit = value()?.parse()?,
                "--png" => opts.png = Some(value()?.into()),
                "--json" => opts.json = Some(value()?.into()),
                "--scale" => opts.scale = value()?.parse()?,
                "--slice" => {
                    let spec = value()?;
                    let (axis, n) = spec.split_once('=').context("expected x=N, y=N or z=N")?;
                    let axis = ["x", "y", "z"]
                        .iter()
                        .position(|&k| k == axis)
                        .context("unknown slice axis")?;
                    opts.slices.push((axis, n.parse()?));
                }
                _ => bail!("unknown flag {arg}\n{HELP}"),
            }
        }
        ensure!(!opts.save.as_os_str().is_empty(), "--save is required");
        (opts.min, opts.max) = match (min, max) {
            (Some(lo), Some(hi)) => (lo, hi),
            (None, None) if !opts.points.is_empty() => (
                std::array::from_fn(|a| opts.points.iter().map(|p| p[a]).min().unwrap()),
                std::array::from_fn(|a| opts.points.iter().map(|p| p[a]).max().unwrap()),
            ),
            _ => bail!("provide both --min and --max or one or more --point coordinates"),
        };
        for a in 0..3 {
            ensure!(opts.min[a] <= opts.max[a], "reversed bounds");
            let valid = |n| (opts.min[a]..=opts.max[a]).contains(&n);
            ensure!(
                opts.points.iter().all(|p| valid(p[a]))
                    && opts.slices.iter().all(|&(axis, n)| a != axis || valid(n)),
                "point or slice outside requested bounds"
            );
        }
        ensure!(
            opts.ignore
                .iter()
                .chain(&opts.find)
                .all(|name| !name.is_empty()),
            "empty filter"
        );
        ensure!(opts.limit <= 1 << 20, "too many requested matches");
        ensure!((1..=64).contains(&opts.scale), "expected scale 1..64");
        Ok(opts)
    }

    fn extent(&self) -> Result<(Point, [usize; 3])> {
        let origin = self.min.map(|n| n & !15);
        let mut size = [0; 3];
        for a in 0..3 {
            let end = (self.max[a] | 15)
                .checked_add(1)
                .context("upper bound overflow")?;
            size[a] = end.checked_sub(origin[a]).context("extent overflow")? as usize;
        }
        let [x, y, z] = size;
        let area = x.saturating_mul(z);
        ensure!(
            area <= 4 << 20 && area.saturating_mul(y) <= 128 << 20,
            "selection too large"
        );
        let slice_area = self
            .slices
            .iter()
            .fold(0usize, |n, &(a, _)| n.saturating_add(x * y * z / size[a]));
        ensure!(slice_area <= 16 << 20, "too many slice cells");
        Ok((origin, size))
    }
}

#[derive(Serialize)]
struct Slice {
    axis: &'static str,
    coordinate: i32,
    columns: &'static str,
    rows: &'static str,
    ids: Vec<Vec<u16>>,
}

#[derive(Serialize)]
struct Sample<'a> {
    position: Point,
    state: &'a Value,
}

#[derive(Serialize)]
struct Search<'a> {
    patterns: &'a [String],
    count: usize,
    matches: Vec<Sample<'a>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Survey<'a> {
    min: Point,
    max: Point,
    world_data_version: &'a Value,
    palette: &'a [Value],
    materials: BTreeMap<&'a str, usize>,
    surface_materials: BTreeMap<&'a str, usize>,
    surface_y: BTreeMap<i32, usize>,
    ignore: &'a [String],
    #[serde(skip_serializing_if = "Option::is_none")]
    surface: Option<Surface>,
    points: Vec<Sample<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    find: Option<Search<'a>>,
    slices: Vec<Slice>,
    block_entities: Vec<&'a Value>,
    entities: Vec<&'a Value>,
    containers: Vec<Sample<'a>>,
}

struct Grid<'a> {
    origin: Point,
    size: [usize; 3],
    cells: &'a [u8],
}

impl Grid<'_> {
    fn get(&self, [x, y, z]: Point) -> u16 {
        let [ox, oy, oz] = self.origin;
        let [sx, _, sz] = self.size;
        let i = 4 * ((x - ox) as usize + sx * ((z - oz) as usize + sz * (y - oy) as usize));
        u16::from_le_bytes([self.cells[i], self.cells[i + 1]])
    }

    fn slice(&self, opts: &Options, axis: usize, coordinate: i32) -> Slice {
        let (col, row) = [(2, 1), (0, 2), (0, 1)][axis];
        let mut ids = Vec::new();
        for offset in 0..=opts.max[row] - opts.min[row] {
            let mut p = opts.min;
            p[axis] = coordinate;
            p[row] = if row == 1 {
                opts.max[row] - offset
            } else {
                opts.min[row] + offset
            };
            ids.push(
                (opts.min[col]..=opts.max[col])
                    .map(|n| {
                        p[col] = n;
                        self.get(p)
                    })
                    .collect(),
            );
        }
        Slice {
            axis: ["x", "y", "z"][axis],
            coordinate,
            columns: if col == 0 { "+x" } else { "+z" },
            rows: if row == 1 { "-y" } else { "+z" },
            ids,
        }
    }
}

fn inspect<'a>(opts: &'a Options, doc: &'a Value, grid: &Grid<'_>) -> Result<Survey<'a>> {
    let palette = doc["palette"].as_array().context("missing palette")?;
    let styles = map::styles(palette, &opts.ignore, &opts.find)?;
    let mut counts = vec![0; palette.len()];
    let mut tops = counts.clone();
    let mut surface_y = BTreeMap::new();
    let mut containers = Vec::new();
    let mut search = Search {
        patterns: &opts.find,
        count: 0,
        matches: Vec::new(),
    };
    let mut surface = Vec::new();
    let [x0, y0, z0] = opts.min;
    let [x1, y1, z1] = opts.max;
    for z in z0..=z1 {
        let mut row = Vec::new();
        for x in x0..=x1 {
            let mut top = None;
            for y in (y0..=y1).rev() {
                let id = grid.get([x, y, z]);
                let i = id as usize;
                if id == 0 {
                    continue;
                }
                counts[i] += 1;
                if top.is_none() && !styles[i].skip {
                    top = Some((y, id));
                    tops[i] += 1;
                    *surface_y.entry(y).or_default() += 1;
                }
                if styles[i].matched {
                    search.count += 1;
                    if search.matches.len() < opts.limit {
                        search.matches.push(Sample {
                            position: [x, y, z],
                            state: &palette[i],
                        });
                    }
                }
                if styles[i].container {
                    ensure!(
                        containers.len() < 1 << 20,
                        "too many containers, reduce bounds"
                    );
                    containers.push(Sample {
                        position: [x, y, z],
                        state: &palette[i],
                    });
                }
            }
            row.push(top);
        }
        surface.push(row);
    }
    if let Some(output) = &opts.png {
        map::write(output, &surface, &styles, opts.scale)?;
    }
    let totals = |counts: Vec<usize>| {
        let mut result = BTreeMap::new();
        for (state, n) in palette.iter().zip(counts) {
            if n > 0 {
                *result.entry(state["name"].as_str().unwrap()).or_default() += n;
            }
        }
        result
    };
    let entities = |key: &str| {
        doc[key]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|v| {
                (0..3).all(|i| {
                    let p = v["position"][i].as_f64().unwrap_or(f64::NAN);
                    p >= opts.min[i] as f64 && p < opts.max[i] as f64 + 1.
                })
            })
            .collect()
    };
    Ok(Survey {
        min: opts.min,
        max: opts.max,
        world_data_version: &doc["worldDataVersion"],
        palette,
        materials: totals(counts),
        surface_materials: totals(tops),
        surface_y,
        ignore: &opts.ignore,
        find: (!opts.find.is_empty()).then_some(search),
        surface: opts.surface.then_some(surface),
        points: opts
            .points
            .iter()
            .map(|&position| Sample {
                position,
                state: &palette[grid.get(position) as usize],
            })
            .collect(),
        slices: opts
            .slices
            .iter()
            .map(|&(a, n)| grid.slice(opts, a, n))
            .collect(),
        block_entities: entities("blockEntities"),
        entities: entities("entities"),
        containers,
    })
}

fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    if args.is_empty() || args.iter().any(|s| s == "--help") {
        println!("{HELP}");
        return Ok(());
    }
    let opts = Options::parse(args.into_iter())?;
    let save = opts.save.canonicalize()?;
    let root = save
        .ancestors()
        .find(|p| p.join("level.dat").is_file())
        .unwrap_or(&save);
    for path in opts.png.iter().chain(&opts.json) {
        output::outside(path, root)?;
        ensure!(
            !path.try_exists()?,
            "output already exists {}",
            path.display()
        );
    }
    ensure!(
        opts.png.is_none() || opts.json != opts.png,
        "outputs must be distinct"
    );
    let (origin, size) = opts.extent()?;
    let (mut doc, cells) = mca::read(&save, origin, size)?;
    for state in doc["palette"].as_array_mut().context("missing palette")? {
        violet_core::resources::fill_defaults(state)?;
    }
    let report = inspect(
        &opts,
        &doc,
        &Grid {
            origin,
            size,
            cells: &cells,
        },
    )?;
    let out: Box<dyn Write> = match opts.json {
        Some(ref file) => Box::new(fs::File::create_new(file)?),
        None => Box::new(io::stdout().lock()),
    };
    let mut writer = BufWriter::new(out);
    serde_json::to_writer(&mut writer, &report)?;
    writeln!(writer)?;
    writer.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn opts(args: &str) -> Result<Options> {
        Options::parse(
            "--save world"
                .split_whitespace()
                .chain(args.split_whitespace())
                .map(str::to_owned),
        )
    }

    #[test]
    fn checked_extents_use_world_coordinates_and_include_both_endpoints() -> Result<()> {
        let points = opts("--point 4,17,32 --point -1,-1,27")?;
        assert_eq!(points.extent()?, ([-16, -16, 16], [32, 48, 32]));
        for invalid in [
            "--min 0,0,0 --max 0,0,-1",
            "--point 1,2,3 --slice y=4",
            "--point 1,2,3 --slice a=3",
            "--min 0,0,0 --max 1,1,1 --point 1,2,3",
            "--min -2000000000,0,0 --max 2000000000,0,0",
            "--min 0,0,0 --max 4096,4096,4096",
            "--point 0,0,0 --find ,chest",
        ] {
            assert!(opts(invalid).and_then(|o| o.extent()).is_err(), "{invalid}");
        }
        Ok(())
    }

    #[test]
    fn clipping_filtering_slices_and_container_warnings_are_independent() -> Result<()> {
        let args = opts(
            "--min -1,4,2 --max 0,5,3 --point -1,4,2 --slice y=4 --slice x=-1 --slice z=2 --ignore foliage,water --surface --find *_leaves,chest --limit 1",
        )?;
        let doc = json!({
            "palette":[{"name":"minecraft:air"},{"name":"minecraft:oak_leaves"},{"name":"minecraft:water"},{"name":"minecraft:chest","properties":{"facing":"west"}},{"name":"minecraft:stone"}],
            "entities":[{"position":[0.9,4.0,3.5]},{"position":[1,4,3]}],
            "blockEntities":[{"position":[-1,4,2]},{"position":[0,3,3]}]
        });
        let cells = [3u8, 4, 3, 4, 0, 3, 1, 2, 3, 0, 0, 3]
            .map(|v| [v, 0, 0, 0])
            .concat();
        let report = inspect(
            &args,
            &doc,
            &Grid {
                origin: [-1, 4, 2],
                size: [3, 2, 2],
                cells: &cells,
            },
        )?;
        assert_eq!(report.materials["minecraft:chest"], 1);
        assert_eq!(report.containers.len(), 1);
        assert_eq!(report.block_entities.len(), 1);
        assert_eq!(report.entities.len(), 1);
        assert_eq!(report.points[0].state["properties"]["facing"], "west");
        assert_eq!(
            report.surface.unwrap(),
            vec![vec![Some((4, 3)), Some((4, 4))], vec![Some((4, 4)), None]]
        );
        assert_eq!(report.slices[0].ids, vec![vec![3, 4], vec![4, 0]]);
        assert_eq!(report.slices[1].ids, vec![vec![1, 0], vec![3, 4]]);
        assert_eq!(report.slices[2].ids, vec![vec![1, 2], vec![3, 4]]);
        let search = report.find.unwrap();
        assert_eq!(search.count, 2);
        assert_eq!(search.matches.len(), 1);
        assert_eq!(search.matches[0].position, [-1, 5, 2]);
        Ok(())
    }
}
