//! GPU-free read-only inspection of a scene or a construction volume.
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::{env, path::PathBuf, process::ExitCode};
use violet_design::inspect::{Input, Inspection, walk::coordinate};

const HELP: &str = "violet-inspect check DIR --plan FILE [--limit N] [--strict] [--connected]
violet-inspect walk DIR [--plan FILE] --point X,Y,Z --point X,Y,Z ... [--min-y Y] [--max-y Y] [--radius 0..4] [--path] [--max-step H] [--min-clearance H] [--no-jump] [--width W]
violet-inspect corridor DIR [--plan FILE] --point X,Y,Z --point X,Y,Z ... [--width W] [--height H] [--tolerance T] [--layers] [--flat-ends] [--errors-only]
violet-inspect verify BEFORE AFTER --plan FILE
violet-inspect batch DIR --queries FILE [--plan FILE]
The queries file maps names to inspection objects. Use - to read JSON from stdin.
DIR accepts a snapshot or volume. --scene DIR and --volume DIR are aliases.
Use absolute block coordinates. Feet Y accepts whole and half-block levels.
Reports are JSON. Exit 0 passed, 1 inspection failed, 2 input error.";

struct Args {
    dir: PathBuf,
    after: Option<PathBuf>,
    plan: Option<PathBuf>,
    inspection: Option<Inspection>,
}

fn path(slot: &mut Option<PathBuf>, arg: String) -> Result<()> {
    ensure!(
        slot.is_none() && !arg.is_empty(),
        "duplicate or empty path {arg:?}"
    );
    *slot = Some(arg.into());
    Ok(())
}

impl Args {
    fn parse(mut args: impl Iterator<Item = String>) -> Result<Self> {
        let op = args.next().context(HELP)?;
        let mut inspection = match op.as_str() {
            "check" => Some(Inspection::Check(Default::default())),
            "walk" => Some(Inspection::Walk(Default::default())),
            "corridor" => Some(Inspection::Corridor(Default::default())),
            "batch" => Some(Inspection::Batch {
                queries: Default::default(),
            }),
            "verify" => None,
            _ => bail!("unknown inspection {op:?}\n{HELP}"),
        };
        let (mut dir, mut after, mut plan) = (None, None, None);
        while let Some(token) = args.next() {
            let (key, mut inline) = if token.starts_with("--") {
                token
                    .split_once('=')
                    .map_or((token.as_str(), None), |(k, v)| (k, Some(v)))
            } else {
                (token.as_str(), None)
            };
            let mut next = || {
                inline
                    .take()
                    .map(str::to_owned)
                    .or_else(|| args.next())
                    .with_context(|| format!("missing value for {key}"))
            };
            match (key, &mut inspection) {
                ("--plan", _) => path(&mut plan, next()?)?,
                ("--queries", Some(Inspection::Batch { queries })) => {
                    ensure!(queries.is_empty(), "duplicate --queries");
                    let file = next()?;
                    let bytes = if file == "-" {
                        std::io::read_to_string(std::io::stdin().lock())?.into_bytes()
                    } else {
                        std::fs::read(&file).with_context(|| format!("opening {file}"))?
                    };
                    // Starlark enables serde_json's arbitrary_precision in a combined
                    // build. Resolve decimals before serde buffers the tagged enum.
                    let data: Value = serde_json::from_slice(
                        bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes),
                    )?;
                    *queries = serde_json::from_value(data)?;
                    ensure!(!queries.is_empty(), "empty query list");
                }
                ("--volume" | "--scene", _) | ("--before", None) => path(&mut dir, next()?)?,
                ("--after", None) => path(&mut after, next()?)?,
                ("--limit", Some(Inspection::Check(c))) => c.limit = next()?.parse()?,
                ("--strict", Some(Inspection::Check(c))) => c.strict = true,
                ("--connected", Some(Inspection::Check(c))) => c.connected = true,
                ("--point", Some(Inspection::Walk(w))) => w.points.push(coordinate(&next()?)?),
                ("--min-y", Some(Inspection::Walk(w))) => w.min_y = Some(next()?.parse()?),
                ("--max-y", Some(Inspection::Walk(w))) => w.max_y = Some(next()?.parse()?),
                ("--path", Some(Inspection::Walk(w))) => w.path = true,
                ("--max-step", Some(Inspection::Walk(w))) => w.max_step = Some(next()?.parse()?),
                ("--min-clearance", Some(Inspection::Walk(w))) => {
                    w.min_clearance = Some(next()?.parse()?)
                }
                ("--no-jump", Some(Inspection::Walk(w))) => w.allow_jump = Some(false),
                ("--width", Some(Inspection::Walk(w))) => w.width = Some(next()?.parse()?),
                ("--radius", Some(Inspection::Walk(w))) => w.radius = next()?.parse()?,
                ("--point", Some(Inspection::Corridor(c))) => c.points.push(coordinate(&next()?)?),
                ("--width", Some(Inspection::Corridor(c))) => c.width = next()?.parse()?,
                ("--height", Some(Inspection::Corridor(c))) => c.height = next()?.parse()?,
                ("--tolerance", Some(Inspection::Corridor(c))) => c.tolerance = next()?.parse()?,
                ("--layers", Some(Inspection::Corridor(c))) => c.layers = true,
                ("--flat-ends", Some(Inspection::Corridor(c))) => c.flat_ends = true,
                ("--errors-only", Some(Inspection::Corridor(c))) => c.errors_only = true,
                (p, _) if !p.starts_with('-') && dir.is_none() => path(&mut dir, p.to_owned())?,
                (p, None) if !p.starts_with('-') => path(&mut after, p.to_owned())?,
                _ => bail!("unexpected {op} argument {token}"),
            }
            ensure!(inline.is_none(), "{key} takes no value");
        }
        ensure!(
            op != "verify" || after.is_some(),
            "provide both original and exported grids"
        );
        ensure!(
            !matches!(&inspection, Some(Inspection::Batch{queries}) if queries.is_empty()),
            "batch requires --queries FILE"
        );
        ensure!(
            plan.is_some() || inspection.as_ref().is_some_and(|q| !q.needs_changes()),
            "{op} requires --plan FILE"
        );
        Ok(Self {
            dir: dir.context("missing input directory")?,
            after,
            plan,
            inspection,
        })
    }

    fn run(self) -> Result<(Value, bool)> {
        let mut source = Input::open(&self.dir)?;
        if let Some(plan) = self.plan {
            source = source.with_plan(&plan)?;
        }
        let (report, pass) = if let Some(spec) = self.inspection {
            let result = spec.run(&source)?;
            let passed = spec.passed(&result);
            (result, passed)
        } else {
            let result = source.verify(&Input::open(&self.after.context("missing target")?)?)?;
            let passed = result["equal"] == true;
            (result, passed)
        };
        Ok((report, pass))
    }
}

fn main() -> ExitCode {
    let args: Vec<_> = env::args().skip(1).collect();
    if args.iter().any(|a| matches!(a.as_str(), "--help" | "-h")) {
        println!("{HELP}");
        return ExitCode::SUCCESS;
    }
    match Args::parse(args.into_iter()).and_then(Args::run) {
        Ok((report, pass)) => {
            println!("{report}");
            if pass {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(error) => {
            eprintln!("violet-inspect: {error:#}");
            ExitCode::from(2)
        }
    }
}
