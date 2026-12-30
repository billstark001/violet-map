//! Snapshot-based command host. No GPU or Java process for generation/export.
mod materials;
mod overlay;
mod preview;
mod spatial;
use anyhow::{Context, Result, bail, ensure};
use preview::Preview;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{self, BufRead, BufWriter, Write},
    path::{Path, PathBuf},
    sync::Arc,
    time::Instant,
};
use violet_design::{Base, Book, ComponentCache, Design, Host, Projection, brushes::Tools};
use violet_designer::script::Program;
use violet_gpu::gpu::Style;
use violet_renderer::{output::outside, style::StyleOptions};

const USAGE:&str="violet-designer --scene SNAPSHOT [--script FILE.star] [--params JSON] [--project FILE] [--out PLAN.json [--bundle]] [--save-project FILE] [--serve] [--gpu NAME] [--jar CLIENT.jar] [--pack PATH] [--palette PLAN.json]
Use --serve for one JSON command per line. Projects reference the immutable snapshot and pin script contents. See designer/README.md.";

fn ms(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1000.
}
#[derive(Default)]
struct Args {
    scene: PathBuf,
    script: Option<PathBuf>,
    params: Option<Value>,
    project: Option<PathBuf>,
    out: Option<PathBuf>,
    save: Option<PathBuf>,
    serve: bool,
    bundle: bool,
    gpu: String,
    style: Style,
    jar: Option<PathBuf>,
    packs: Vec<PathBuf>,
    palettes: Vec<PathBuf>,
}
impl Args {
    fn parse(mut it: impl Iterator<Item = String>) -> Result<Self> {
        let mut a = Self {
            gpu: "auto".into(),
            ..Self::default()
        };
        let mut style = StyleOptions::default();
        while let Some(k) = it.next() {
            if style.consume(&k, &mut it)? {
                continue;
            }
            let mut next = || it.next().with_context(|| format!("missing {k} value"));
            match &*k {
                "--scene" => a.scene = next()?.into(),
                "--script" => a.script = Some(next()?.into()),
                "--project" => a.project = Some(next()?.into()),
                "--save-project" => a.save = Some(next()?.into()),
                "--params" => a.params = Some(serde_json::from_str(&next()?)?),
                "--bundle" => a.bundle = true,
                "--out" => a.out = Some(next()?.into()),
                "--serve" => a.serve = true,
                "--gpu" => a.gpu = next()?,
                "--jar" => a.jar = Some(next()?.into()),
                "--pack" => a.packs.push(next()?.into()),
                "--palette" => a.palettes.push(next()?.into()),
                "--help" | "-h" => {
                    println!("{USAGE}");
                    println!("{}", StyleOptions::HELP);
                    println!(
                        "Designer lighting and shading options require --serve and apply to preview commands."
                    );
                    std::process::exit(0)
                }
                _ => bail!("unrecognized argument {k}"),
            }
        }
        ensure!(a.scene.is_dir(), "{USAGE}");
        ensure!(!a.bundle || a.out.is_some(), "--bundle requires --out");
        ensure!(
            a.packs.is_empty() || a.jar.is_some(),
            "--pack requires --jar"
        );
        ensure!(
            a.params.is_none() || a.script.is_some(),
            "--params requires --script"
        );
        a.style = style.finish((!a.serve).then_some("Designer mode without --serve"))?;
        Ok(a)
    }
}

fn output<T>(
    path: &Path,
    base: &Path,
    write: impl FnOnce(&mut BufWriter<File>) -> Result<T>,
) -> Result<T> {
    outside(path, base)?;
    ensure!(
        !path.try_exists()?,
        "output already exists: {}",
        path.display()
    );
    let mut file = BufWriter::new(File::create_new(path)?);
    let result = write(&mut file).and_then(|v| {
        file.flush()?;
        Ok(v)
    });
    drop(file);
    if result.is_err() {
        let _ = fs::remove_file(path);
    }
    result
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Command {
    Begin,
    Commit {
        title: Option<String>,
    },
    Rollback,
    Undo,
    Redo,
    Branch {
        name: String,
    },
    Switch {
        name: String,
    },
    Merge {
        name: String,
    },
    History,
    Status,
    List,
    Diff {
        revision: Option<usize>,
        #[serde(default)]
        limit: usize,
    },
    Inspect(spatial::Inspect),
    Camera(Value),
    Probe(spatial::Probe),
    Validate {
        query: violet_design::inspect::Inspection,
    },
    Params {
        values: BTreeMap<String, Value>,
    },
    Brush {
        layer: Option<String>,
        group: Option<String>,
        command: Value,
    },
    Layer {
        name: String,
        group: String,
    },
    Remove {
        layer: String,
    },
    Set {
        layer: String,
        at: [i32; 3],
        #[serde(deserialize_with = "Option::deserialize")]
        state: Option<String>,
    },
    Flags {
        layer: Option<String>,
        group: Option<String>,
        visible: Option<bool>,
        locked: Option<bool>,
        tags: Option<BTreeSet<String>>,
    },
    Move {
        layer: String,
        group: Option<String>,
        index: Option<usize>,
    },
    Save {
        path: PathBuf,
    },
    Export {
        path: PathBuf,
        layer: Option<String>,
        group: Option<String>,
        tag: Option<String>,
        since: Option<usize>,
        #[serde(default)]
        bundle: bool,
    },
    Preview {
        path: Option<PathBuf>,
        frame: Option<Value>,
        view: Option<Value>,
        hide: Option<Value>,
        overlay: Option<overlay::Options>,
        #[serde(default)]
        compare: bool,
        #[serde(default)]
        full: bool,
    },
    // Read a precompiled plan into a new standalone layer for comparison.
    Import {
        path: PathBuf,
        layer: String,
    },
}
struct Editor {
    base: Arc<Base>,
    book: Book,
    program: Option<Program>,
    projection: Projection,
    preview: Preview,
    scene: PathBuf,
    components: ComponentCache,
    tools: Tools,
    prior_tools: Option<(Tools, spatial::Anchors)>,
    spatial: spatial::Spatial,
}

impl Editor {
    fn summary(&self) -> Value {
        let d = self.book.current();
        json!({"revision":self.book.head(),"transaction":self.book.editing(),"params":d.params,
            "layers":d.stack.layers.len(),"groups":d.stack.groups.len(),"changes":self.projection.len(),"sections":self.projection.sections()})
    }
    fn regenerate(&mut self, values: BTreeMap<String, Value>) -> Result<Value> {
        let program = self
            .program
            .as_ref()
            .context("load a --script to change parameters")?;
        let mut d = self.book.current().clone();
        ensure!(
            d.script.as_ref().is_none_or(|s| s == program.fingerprint()),
            "script or imported library differs from the saved project"
        );
        for (k, v) in values {
            if v.is_null() {
                ensure!(
                    d.params.remove(&k).is_some(),
                    "no override to reset for {k}"
                );
            } else {
                d.params.insert(k, v);
            }
        }
        let mut host = Host::with_cache(self.base.clone(), self.components.clone());
        let start = Instant::now();
        program.build(&json!(&d.params), &mut host)?;
        let eval = ms(start);
        let combine = Instant::now();
        let cache = host.cache();
        let hits = host.hits();
        let count = host.components();
        d.stack = d.stack.regenerate(host.stack)?;
        if d.stack.reserves != self.book.current().stack.reserves {
            d.stack.validate(&self.base)?;
        }
        d.script = Some(program.fingerprint().to_string());
        let mut reply = self.publish(d, "generate")?;
        self.components = cache;
        reply["componentHits"] = json!(hits);
        reply["components"] = json!(count);
        reply["evalMs"] = json!(eval);
        reply["composeMs"] = json!(ms(combine));
        Ok(reply)
    }
    fn publish(&mut self, d: Design, title: &str) -> Result<Value> {
        let (next, dirty) = self.projection.refresh(&self.base, &d.stack)?;
        let changed = next.diff(&self.base, &self.projection)?.len();
        self.book.publish(d, title)?;
        self.install_projection(next, changed);
        Ok(json!({"changed":changed,"recomposed":dirty}))
    }
    fn export(
        &self,
        path: &Path,
        layer: Option<&str>,
        group: Option<&str>,
        tag: Option<&str>,
        since: Option<usize>,
        bundle: bool,
    ) -> Result<Value> {
        ensure!(
            !bundle || since.is_none(),
            "construction bundle requires a plan against the original snapshot"
        );
        let get = |d: &Design| -> Result<Projection> {
            let stack = d.stack.selected(layer, group, tag)?;
            Ok(Projection::default().refresh(&self.base, &stack)?.0)
        };
        let view = if layer.is_none() && group.is_none() && tag.is_none() {
            self.projection.clone()
        } else {
            get(self.book.current())?
        };
        let old = if let Some(id) = since {
            get(self.book.revision(id)?)?
        } else {
            Projection::default()
        };
        let count = output(path, &self.scene, |file| {
            let n = view.export(&self.base, &old, &mut *file)?;
            if bundle {
                file.flush()?;
                let stack = self.book.current().stack.selected(layer, group, tag)?;
                violet_design::export_bundle(&self.base, &stack, &view, path)?;
            }
            Ok(n)
        })?;
        Ok(json!({"exported":count,"path":path}))
    }
    fn apply(&mut self, command: Command) -> Result<Value> {
        use Command::*;
        let current = self.book.current();
        match command {
            Begin => {
                self.book.begin()?;
                self.preview.begin();
                self.prior_tools = Some((self.tools.clone(), self.spatial.anchors.clone()));
                return Ok(json!({"changed":0,"recomposed":0}));
            }
            Commit { title } => {
                self.book.commit(title.as_deref().unwrap_or("edit"))?;
                self.preview.commit();
                self.prior_tools = None;
                return Ok(json!({"changed":0,"recomposed":0}));
            }
            Rollback => {
                self.book.rollback()?;
                self.preview.rollback(&self.base);
                (self.tools, self.spatial.anchors) = self.prior_tools.take().unwrap_or_default();
            }
            Undo => self.book.undo()?,
            Redo => self.book.redo()?,
            Branch { name } => self.book.branch(&name)?,
            Switch { name } => self.book.switch(&name)?,
            Merge { name } => {
                let program = self.program.as_ref();
                let current_params = current.params.clone();
                self.book.merge_checked(&name, &self.base, |d| {
                    if d.params != current_params
                        && let Some(fingerprint) = &d.script
                    {
                        let program = program
                            .context("load the matching --script to merge parameter changes")?;
                        ensure!(fingerprint == program.fingerprint(), "script mismatch");
                        let mut host = Host::with_cache(self.base.clone(), self.components.clone());
                        program.build(&json!(d.params), &mut host)?;
                        ensure!(
                            d.stack.regenerate(host.stack)? == d.stack,
                            "conflict: combined parameters change generated blocks"
                        );
                    }
                    Ok(())
                })?;
            }
            Status => return Ok(self.spatial.status(self.base.camera.as_ref())),
            History => return Ok(self.book.history()),
            List => {
                return Ok(json!({"groups":current.stack.groups,
                "layers":current.stack.layers.iter().map(|l|json!({"name":l.name,"group":l.group,"flags":l.flags,
                "visible":!current.stack.hidden(l),"locked":current.stack.locked(l),"writes":l.count(),"generated":l.generated})).collect::<Vec<_>>()}));
            }
            Validate { query } => {
                return query.on_projection(&self.base, &self.projection);
            }
            Inspect(query) => return self.inspect(query),
            Camera(options) => return self.camera(options),
            Probe(query) => return self.probe(query),
            Diff { revision, limit } => return self.diff(revision, limit),
            Params { values } => return self.regenerate(values),
            Flags {
                layer,
                group,
                visible,
                locked,
                tags,
            } => {
                let mut d = current.clone();
                let f = d.stack.flags_mut(layer.as_deref(), group.as_deref())?;
                if let Some(v) = visible {
                    f.hidden = !v;
                }
                if let Some(lock) = locked {
                    f.locked = lock;
                }
                if let Some(tags) = tags {
                    f.tags = tags;
                }
                return self.publish(d, "flags");
            }
            Move {
                layer,
                group,
                index,
            } => {
                let mut d = current.clone();
                d.stack.move_layer(&layer, group.as_deref(), index)?;
                return self.publish(d, "move");
            }
            Remove { layer } => {
                let mut d = current.clone();
                let i = d.stack.find(&layer)?;
                let item = &d.stack.layers[i];
                ensure!(
                    !item.generated,
                    "hide a generated layer or remove it in the script"
                );
                ensure!(!d.stack.locked(item), "locked layer {layer}");
                d.stack.layers.remove(i);
                return self.publish(d, "remove");
            }
            Set {
                ref layer,
                at,
                state: None,
            } => {
                let mut d = current.clone();
                d.stack.inherit(&self.base, layer, at)?;
                return self.publish(d, "inherit");
            }
            Brush { .. } | Set { .. } | Layer { .. } | Import { .. } => {
                let mut host = Host::edit(self.base.clone(), &current.stack, self.tools.clone());
                let mut d = current.clone();
                let mut report = Value::Null;
                match command {
                    Layer { name, group } => {
                        ensure!(host.stack.find(&name).is_err(), "layer exists");
                        host.layer(&name, &group)?;
                    }
                    Brush {
                        layer,
                        group,
                        command,
                    } => {
                        if violet_design::brushes::read_only(&command) {
                            let report = host.brush(command)?;
                            self.tools = host.into_edits().1;
                            return Ok(json!({"changed":0,"brush":report}));
                        }
                        let layer = layer.context("writing requires a layer")?;
                        let group = group
                            .or_else(|| {
                                host.stack
                                    .layers
                                    .iter()
                                    .find(|l| l.name == layer)
                                    .map(|l| l.group.clone())
                            })
                            .unwrap_or_default();
                        host.layer(&layer, &group)?;
                        report = host.brush(command)?;
                    }
                    Set {
                        layer,
                        at,
                        state: Some(state),
                    } => {
                        let group = host.stack.layers[host.stack.find(&layer)?].group.clone();
                        host.layer(&layer, &group)?;
                        host.put(at, &state)?;
                    }
                    Import { path, layer } => {
                        ensure!(
                            host.stack.find(&layer).is_err(),
                            "use a new layer for import"
                        );
                        host.layer(&layer, "")?;
                        for (p, s) in violet_core::plan::read(&path)? {
                            host.put(p, &violet_design::state_text(&s)?)?;
                        }
                    }
                    _ => unreachable!(),
                }
                let (stack, tools) = host.into_edits();
                d.stack = stack;
                let mut reply = self.publish(d, "edit")?;
                self.tools = tools;
                reply["brush"] = report;
                return Ok(reply);
            }
            Save { path } => {
                output(&path, &self.scene, |f| self.book.save(f))?;
                return Ok(json!({"saved":path}));
            }
            Export {
                path,
                layer,
                group,
                tag,
                since,
                bundle,
            } => {
                return self.export(
                    &path,
                    layer.as_deref(),
                    group.as_deref(),
                    tag.as_deref(),
                    since,
                    bundle,
                );
            }
            Preview {
                path,
                frame,
                full,
                view,
                hide,
                compare,
                overlay,
            } => {
                if let Some(p) = &path {
                    outside(p, &self.scene)?;
                }
                ensure!(
                    frame.as_ref().is_none_or(|f| f.get("angle").is_none()),
                    "frame.angle was removed, use view.orbit with yaw in degrees"
                );
                ensure!(
                    view.is_none() || frame.as_ref().is_none_or(|f| f.get("camera").is_none()),
                    "view excludes frame.camera"
                );
                let request: violet_renderer::Request =
                    serde_json::from_value(frame.unwrap_or_else(|| json!({})))?;
                ensure!(
                    request.mode == "view",
                    "preview accepts view settings only, use full:true to rebuild the meshes"
                );
                ensure!(
                    path.is_none() || request.encode,
                    "path requires PNG encoding"
                );
                return self.show(
                    request,
                    path.as_deref(),
                    full,
                    spatial::Display {
                        view,
                        hide,
                        compare,
                        overlay,
                    },
                );
            }
        }
        let (next, dirty) = self
            .projection
            .refresh(&self.base, &self.book.current().stack)?;
        let changed = next.diff(&self.base, &self.projection)?.len();
        self.install_projection(next, changed);
        Ok(json!({"changed":changed,"recomposed":dirty}))
    }
}

fn main() -> Result<()> {
    let start = Instant::now();
    let args = Args::parse(std::env::args().skip(1))?;
    let base = Arc::new(Base::read(&args.scene)?);
    let loaded = ms(start);
    let book = if let Some(p) = &args.project {
        Book::read(&base, File::open(p)?)?
    } else {
        Book::new(&base)
    };
    let projection = Projection::default()
        .refresh(&base, &book.current().stack)?
        .0;
    let mut extra = BTreeSet::new();
    for path in &args.palettes {
        for (_, v) in violet_core::plan::read(path)? {
            extra.insert(violet_design::state_text(&v)?);
        }
    }
    let packs = args.jar.into_iter().chain(args.packs).collect();
    let preview = Preview::new(args.scene.clone(), packs, args.gpu, args.style, extra);
    let compile = Instant::now();
    let program = args.script.as_deref().map(Program::load).transpose()?;
    let compile_ms = ms(compile);
    if let Some(program) = &program
        && let Some(id) = &book.current().script
    {
        ensure!(
            program.fingerprint() == id,
            "script or imported library differs from the saved project"
        );
    }
    let mut editor = Editor {
        base,
        book,
        projection,
        program,
        scene: args.scene,
        preview,
        components: ComponentCache::default(),
        tools: Tools::default(),
        prior_tools: None,
        spatial: spatial::Spatial::default(),
    };
    let mut init = if editor.program.is_some() && (args.project.is_none() || args.params.is_some())
    {
        editor.regenerate(serde_json::from_value(
            args.params.unwrap_or_else(|| json!({})),
        )?)?
    } else {
        json!({})
    };
    if let Some(p) = args.out {
        init["export"] = editor.export(&p, None, None, None, None, args.bundle)?;
    }
    if let Some(p) = args.save {
        editor.apply(Command::Save { path: p })?;
    }
    let mut out = io::BufWriter::new(io::stdout().lock());
    writeln!(
        out,
        "{}",
        json!({"ok":true,"init":init,"snapshotMs":loaded,"compileMs":compile_ms,"state":editor.summary(),"elapsedMs":ms(start)})
    )?;
    out.flush()?;
    if args.serve {
        for line in io::stdin().lock().lines() {
            let line = line?;
            let start = Instant::now();
            // Resolve arbitrary-precision JSON numbers before decoding tagged
            // commands, including fractional waypoints and tolerances.
            let result = editor
                .parse_command(&line)
                .and_then(|cmd| editor.apply(cmd));
            let reply = match result {
                Ok(v) => {
                    json!({"ok":true,"state":editor.summary(),"result":v,"elapsedMs":ms(start)})
                }
                Err(e) => json!({"ok":false,"state":editor.summary(),"error":format!("{e:#}")}),
            };
            writeln!(out, "{reply}")?;
            out.flush()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use violet_gpu::gpu::Filter;

    fn parse(args: &[&str]) -> Result<Args> {
        Args::parse(
            ["--scene", "."]
                .into_iter()
                .chain(args.iter().copied())
                .map(str::to_owned),
        )
    }

    #[test]
    fn preview_style_is_session_wide_and_keeps_gpu_setup_lazy() -> Result<()> {
        let args = parse(&[
            "--shadow-filter",
            "soft",
            "--serve",
            "--gpu",
            "intel",
            "--sun",
            "98,66",
            "--shadow-size",
            "1024",
        ])?;
        let sun = args.style.sun.unwrap();
        assert_eq!(
            (sun.azimuth, sun.elevation, sun.size, sun.filter),
            (98., 66., 1024, Filter::Soft)
        );
        assert_eq!(args.gpu, "intel");
        let shader = concat!(env!("CARGO_MANIFEST_DIR"), "/../gpu/src/lightmap.wgsl");
        let args = parse(&["--shader", shader, "--serve"])?;
        assert!(args.style.sun.is_none() && args.style.shader.is_some());
        assert!(parse(&["--serve", "--shadow-size", "0"]).is_err());
        Ok(())
    }

    #[test]
    fn export_only_mode_preserves_defaults_and_rejects_preview_options() -> Result<()> {
        let args = parse(&["--out", "plan.json"])?;
        assert!(args.style.sun.is_none() && args.style.shader.is_none());
        for opt in [["--sun", "98,66"], ["--shader", "missing.wgsl"]] {
            let err = parse(&opt).err().unwrap();
            assert!(err.to_string().contains("--serve"), "{err}");
        }
        Ok(())
    }
}
