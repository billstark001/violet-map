//! A session owns one device. Only activate a new scene after the requested
//! frame succeeds. Edits belong to each scene and are never silently evicted.
use crate::{
    Cull, Frame, Gpu, Lighting, Plan, Request, Scene, ms, prepare, render, sample, send,
    validate_frame,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::{BufRead, Write},
    path::PathBuf,
    time::Instant,
};
use violet_core::brushes::{History, Report, palette};
use violet_core::source::{Cache, Input};
use violet_gpu::gpu::{HEIGHT, WIDTH};

pub const INITIAL: &str = "initial";

pub struct Source {
    pub raw: Input,
    pub scene: Option<PathBuf>,
    pub packs: Vec<PathBuf>,
}

pub struct Loaded {
    pub world: Scene,
    pub source: Value,
    pub load_ms: f64,
}

impl Source {
    pub fn read(&self, light: Lighting, cache: &mut Option<Cache>) -> Result<Loaded> {
        let start = Instant::now();
        let mut source = Value::Null;
        let world = if self.raw.requested() {
            let mut temporary = Cache::default();
            let cache = cache.as_mut().unwrap_or(&mut temporary);
            let snap = self.raw.read_cached(&self.packs, cache)?;
            let world = Scene::build_cached(&snap.doc, &snap.bytes, snap.atlas, light, cache)?;
            source = snap.stats;
            source["cache"] = cache.stats();
            world
        } else if let Some(path) = &self.scene {
            Scene::load(path, light, &self.packs)
                .with_context(|| format!("Reading {}", path.display()))?
        } else {
            ensure!(
                light == Lighting::Stored && self.packs.is_empty(),
                "Light overrides and --pack require a scene"
            );
            sample::world()
        };
        Ok(Loaded {
            world,
            source,
            load_ms: ms(start, Instant::now()),
        })
    }
}

/// File paths are local to the renderer. A new scene inherits the launch
/// arguments, never the most recent load, so request order is irrelevant.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Load {
    id: String,
    save: Option<PathBuf>,
    jar: Option<PathBuf>,
    packs: Option<Vec<PathBuf>>,
    scene: Option<PathBuf>,
    region: Option<Value>,
    plan: Option<PathBuf>,
    #[serde(default)]
    tower: bool,
    #[serde(flatten)]
    view: Request,
}
impl Load {
    fn source(&self, defaults: &Source) -> Result<Source> {
        ensure!(
            usize::from(self.scene.is_some())
                + usize::from(self.region.is_some())
                + usize::from(self.tower)
                == 1,
            "load expects exactly one of region, scene or tower"
        );
        ensure!(
            (self.save.is_none() && self.plan.is_none()) || self.region.is_some(),
            "save and plan require region"
        );
        ensure!(
            self.scene.is_none() || self.jar.is_none(),
            "scene excludes jar"
        );
        let mut raw = Input::default();
        if self.scene.is_none() {
            raw.jar = self.jar.clone().or_else(|| defaults.raw.jar.clone());
            raw.tower = self.tower;
            if let Some(region) = &self.region {
                raw.plan = self.plan.clone();
                raw.save = self.save.clone().or_else(|| defaults.raw.save.clone());
                match region {
                    Value::String(path) => raw.region = Some(path.into()),
                    Value::Object(_) => raw.region_inline = Some(region.clone()),
                    _ => anyhow::bail!("expected region filename or JSON object"),
                }
            }
        }
        Ok(Source {
            raw,
            scene: self.scene.clone(),
            packs: self.packs.clone().unwrap_or_else(|| defaults.packs.clone()),
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Switch {
    id: String,
    #[serde(flatten)]
    view: Request,
}

#[derive(Deserialize)]
#[serde(tag = "mode", rename_all = "lowercase", deny_unknown_fields)]
enum Manage {
    List {},
    Palette {
        name: Option<String>,
    },
    Unload {
        id: String,
        #[serde(default)]
        discard: bool,
    },
}

struct Resident {
    world: Scene,
    gpu: Gpu,
    edited: bool,
    history: History,
}

pub fn stats(world: &Scene, gpu: &Gpu) -> Value {
    let (triangles, glass_sections, visibility) = gpu.counts();
    json!({
        "blocks":world.blocks(),"sections":world.sections(),"objects":world.instances.len(),
        "palette":world.states.len(),"textures":world.textures.len(),"triangles":triangles,
        "gpu":gpu.info.name,"vendor":gpu.info.vendor,"device":gpu.info.device,
        "backend":format!("{:?}",gpu.info.backend),"driver":gpu.info.driver,"driverInfo":gpu.info.driver_info,
        "width":WIDTH,"height":HEIGHT,"glassSections":glass_sections,"visibilitySum":visibility,
        "bins":16,"sceneGpuBytes":gpu.resident_bytes()
    })
}

#[derive(Serialize)]
struct Reply {
    id: String,
    #[serde(flatten)]
    frame: Frame,
    #[serde(skip_serializing_if = "Option::is_none")]
    stats: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    edit: Option<Report>,
}

impl Resident {
    fn plan(
        world: &mut Scene,
        mut view: Request,
        default_cull: Option<Cull>,
        mode: &str,
    ) -> Result<Plan> {
        view.mode = mode.into();
        view.cull = view.cull.or(default_cull);
        prepare(world, view)
    }
}

#[derive(Deserialize)]
struct Interaction {
    #[serde(flatten)]
    view: Request,
    #[serde(flatten)]
    command: serde_json::Map<String, Value>,
}

pub(super) fn interactive(
    world: &mut Scene,
    history: &mut History,
    input: Value,
    cull: Option<Cull>,
) -> Result<(Plan, Option<Report>)> {
    let Interaction {
        mut view,
        mut command,
    } = serde_json::from_value(input)?;
    view.cull = view.cull.or(cull);
    command.insert("mode".into(), Value::String(view.mode.clone()));
    let mut plan = validate_frame(world, view)?;
    let edit = history.apply(world, Value::Object(command))?;
    plan.ids = edit.dirty;
    Ok((plan, edit.report))
}

pub struct Session {
    pub defaults: Source,
    pub cache: Option<Cache>,
    pub light: Lighting,
    pub cull: Option<Cull>,
    pub limit: usize,
}

struct Scenes {
    settings: Session,
    active: String,
    entries: BTreeMap<String, Resident>,
}

impl Session {
    pub fn serve(
        self,
        world: Scene,
        gpu: Gpu,
        lines: impl BufRead,
        out: &mut impl Write,
    ) -> Result<()> {
        let first = Resident {
            world,
            gpu,
            edited: false,
            history: History::default(),
        };
        let mut scenes = Scenes {
            settings: self,
            active: INITIAL.into(),
            entries: BTreeMap::from([(INITIAL.into(), first)]),
        };
        for line in lines.lines() {
            let line = line?;
            let result = scenes.request(&line);
            match result {
                Ok(response) => send(out, &response)?,
                Err(error) => send(
                    out,
                    &json!({"error":format!("{error:#}"),"id":scenes.active}),
                )?,
            }
        }
        Ok(())
    }
}

#[derive(Serialize)]
#[serde(untagged)]
enum Response {
    Image(Reply),
    Status(Value),
}

impl Scenes {
    fn request(&mut self, line: &str) -> Result<Response> {
        let input: Value = serde_json::from_str(line).context("Invalid request JSON")?;
        match input["mode"].as_str() {
            Some("load") => self.load(serde_json::from_value(input)?),
            Some("switch") => self.switch(serde_json::from_value(input)?),
            Some("list" | "unload" | "palette") => self.manage(serde_json::from_value(input)?),
            _ => {
                let entry = self.entries.get_mut(&self.active).unwrap();
                let (plan, edit) = interactive(
                    &mut entry.world,
                    &mut entry.history,
                    input,
                    self.settings.cull,
                )?;
                entry.edited |= edit.as_ref().is_some_and(|e| e.changed != 0);
                let frame = render(&entry.world, &mut entry.gpu, plan, None)?;
                Ok(Response::Image(Reply {
                    id: self.active.clone(),
                    frame,
                    stats: None,
                    edit,
                }))
            }
        }
    }

    fn load(&mut self, request: Load) -> Result<Response> {
        ensure!(
            !request.id.trim().is_empty() && request.id.len() <= 128,
            "scene id must have 1..128 bytes"
        );
        ensure!(
            !self.entries.contains_key(&request.id),
            "id already loaded, use switch or unload"
        );
        ensure!(
            self.entries.len() < self.settings.limit,
            "scene limit reached, unload an inactive scene first"
        );
        let source = request.source(&self.settings.defaults)?;
        let mut loaded = source.read(self.settings.light, &mut self.settings.cache)?;
        // Validate before enqueuing any GPU writes. An invalid request must
        // not leave a deferred atlas upload in the shared queue.
        let mut plan = Resident::plan(&mut loaded.world, request.view, self.settings.cull, "full")?;
        let start = Instant::now();
        let gpu = self.entries[&self.active].gpu.for_scene(&loaded.world)?;
        let bind = ms(start, Instant::now());
        let mut entry = Resident {
            gpu,
            world: loaded.world,
            edited: false,
            history: History::default(),
        };
        plan.start += start.elapsed();
        let mut frame = render(&entry.world, &mut entry.gpu, plan, None)?;
        frame.mode = "load".into();
        let mut info = stats(&entry.world, &entry.gpu);
        info["source"] = loaded.source;
        info["loadMs"] = loaded.load_ms.into();
        info["bindMs"] = bind.into();
        info["residentHit"] = false.into();
        self.entries.insert(request.id.clone(), entry);
        self.active = request.id.clone();
        Ok(Response::Image(Reply {
            id: request.id,
            frame,
            stats: Some(info),
            edit: None,
        }))
    }

    fn switch(&mut self, request: Switch) -> Result<Response> {
        let entry = self
            .entries
            .get_mut(&request.id)
            .context("unknown scene id")?;
        let plan = Resident::plan(&mut entry.world, request.view, self.settings.cull, "view")?;
        let mut frame = render(&entry.world, &mut entry.gpu, plan, None)?;
        frame.mode = "switch".into();
        let mut info = stats(&entry.world, &entry.gpu);
        info["loadMs"] = 0.into();
        info["bindMs"] = 0.into();
        info["residentHit"] = true.into();
        self.active = request.id.clone();
        Ok(Response::Image(Reply {
            id: request.id,
            frame,
            stats: Some(info),
            edit: None,
        }))
    }

    fn manage(&mut self, op: Manage) -> Result<Response> {
        if let Manage::Palette { name } = op {
            let world = &self.entries[&self.active].world;
            return Ok(Response::Status(json!({
                "mode":"palette", "id":self.active, "origin":world.origin, "size":world.size,
                "states":palette(world, name.as_deref())
            })));
        }
        if let Manage::Unload { id, discard } = op {
            ensure!(id != self.active, "cannot unload the active scene");
            let entry = self.entries.get(&id).context("unknown scene id")?;
            ensure!(
                discard || !entry.edited,
                "scene has edits, pass discard=true to unload"
            );
            self.entries.remove(&id);
        }
        let items: Vec<_> = self
            .entries
            .iter()
            .map(|(id, s)| {
                json!({
                    "id":id,"edited":s.edited,"sceneGpuBytes":s.gpu.resident_bytes(),
                    "origin":s.world.origin,"size":s.world.size
                })
            })
            .collect();
        Ok(Response::Status(
            json!({"active":self.active,"limit":self.settings.limit,"scenes":items}),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scene_command_fields_are_checked_before_loading() {
        let load: Load = serde_json::from_value(json!({
            "id":"hall", "mode":"load", "region":"bench/sample-hall.json", "encode":false,
            "camera":{"eye":[-412,107,164],"target":[-450,70,236],"fov":48}
        }))
        .unwrap();
        assert!(!load.view.encode && load.view.camera.is_some());
        assert!(
            serde_json::from_value::<Load>(json!({"mode":"load","id":"oops","tower":true,"abc":3}))
                .is_err()
        );
        assert!(
            serde_json::from_value::<Switch>(json!({"mode":"switch","id":"a","packs":[]})).is_err()
        );
        assert!(
            serde_json::from_value::<Manage>(json!({"mode":"unload","id":"a","discad":true}))
                .is_err()
        );
    }

    #[test]
    fn inline_region_inherits_launch_paths_and_can_clear_overlays() {
        let defaults = Source {
            raw: Input {
                save: Some("world".into()),
                jar: Some("client.jar".into()),
                ..Default::default()
            },
            packs: vec!["pack".into()],
            scene: None,
        };
        let region = json!({"origin":[-16,0,48],"size":[16,32,48]});
        let load: Load =
            serde_json::from_value(json!({"mode":"load","id":"b","region":region,"packs":[]}))
                .unwrap();
        let src = load.source(&defaults).unwrap();
        assert!(src.raw.region.is_none() && src.packs.is_empty());
        assert_eq!(src.raw.region_inline, Some(region));
        assert_eq!(src.raw.save, defaults.raw.save);
        assert_eq!(src.raw.jar, defaults.raw.jar);
        let invalid: Load =
            serde_json::from_value(json!({"mode":"load","id":"b","tower":true,"scene":"file"}))
                .unwrap();
        assert!(invalid.source(&defaults).is_err());
    }
}
