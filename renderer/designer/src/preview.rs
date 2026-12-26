//! Native rendering stays lazy. Projection is the last frame submitted
//! successfully, so several edits, an undo or a branch switch need one delta.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap},
    path::{Path, PathBuf},
    sync::Arc,
    time::Instant,
};
use violet_core::{atlas::Atlas, light::Lighting, ms, scene::Scene, source::Cache};
use violet_design::{Base, Projection, state_text};
use violet_gpu::gpu::Gpu;
use violet_renderer::{Request, discovery::Discovery, render, validate_frame};

struct Resident {
    world: Scene,
    gpu: Gpu,
    ids: HashMap<String, i32>,
    extra: Arc<BTreeSet<String>>,
    last: Projection,
}
pub struct Preview {
    scene: PathBuf,
    packs: Vec<PathBuf>,
    device: String,
    cache: Cache,
    extra: Arc<BTreeSet<String>>,
    before: Option<Arc<BTreeSet<String>>>,
    current: Option<Resident>,
}
impl Preview {
    pub fn new(
        scene: PathBuf,
        packs: Vec<PathBuf>,
        device: String,
        extra: BTreeSet<String>,
    ) -> Self {
        Self {
            scene,
            packs,
            device,
            extra: Arc::new(extra),
            before: None,
            current: None,
            cache: Cache::default(),
        }
    }
    pub fn begin(&mut self) {
        self.before = Some(self.extra.clone());
    }
    pub fn commit(&mut self) {
        self.before = None;
    }
    pub fn rollback(&mut self) {
        // A newly packed texture can shift UVs even for unchanged blocks.
        // Restore the old palette lazily, retaining the device and pack cache.
        if let Some(prior) = self.before.take() {
            self.extra = prior;
        }
    }
    fn open(&mut self, base: &Base, view: &Projection) -> Result<Resident> {
        let mut doc: Value =
            serde_json::from_slice(&std::fs::read(self.scene.join("scene.json"))?)?;
        let palette = doc["palette"].as_array_mut().context("no palette")?;
        let mut ids = HashMap::new();
        for (i, state) in palette.iter().enumerate() {
            ids.insert(state_text(state)?, i as i32);
        }
        // An invalid camera or an unavailable model must not poison the next
        // preview. Only the last successful draw contributes persistent IDs.
        let mut extra = (*self.extra).clone();
        for (_, block) in view.rows(base) {
            if !ids.contains_key(block) {
                extra.insert(block.to_owned());
            }
        }
        for block in &extra {
            if !ids.contains_key(block) {
                ensure!(
                    !self.packs.is_empty(),
                    "state {block} not present in snapshot, supply --jar to load its model"
                );
                ids.insert(block.clone(), palette.len() as i32);
                palette.push(violet_core::plan::parse_state(block)?);
            }
        }
        ensure!(palette.len() <= 65536, "scene palette overflow");
        let mut bytes = base.cells.clone();
        let [ox, oy, oz] = base.origin;
        let [w, _, d] = base.size;
        for ([x, y, z], block) in view.rows(base) {
            let i = 4 * ((x - ox) as usize + w * ((z - oz) as usize + d * (y - oy) as usize));
            bytes[i..i + 2].copy_from_slice(&(ids[block] as u16).to_le_bytes());
        }
        let atlas = if self.packs.is_empty() {
            Atlas::read(&self.scene.join("atlas.png"))?
        } else {
            self.cache.refresh_assets(&mut doc, &self.packs)?
        };
        let world = Scene::build_cached(&doc, &bytes, atlas, Lighting::World, &mut self.cache)?;
        let gpu = if let Some(old) = &self.current {
            old.gpu.for_scene(&world)?
        } else {
            let backend = if cfg!(target_os = "macos") {
                wgpu::Backends::METAL
            } else {
                wgpu::Backends::VULKAN
            };
            let (context, _, _) = Discovery::Auto.open(&self.device, backend)?;
            Gpu::new(context, &world)?
        };
        Ok(Resident {
            world,
            gpu,
            ids,
            extra: Arc::new(extra),
            last: view.clone(),
        })
    }
    pub fn draw(
        &mut self,
        base: &Base,
        view: &Projection,
        request: Request,
        path: Option<&Path>,
        full: bool,
    ) -> Result<Value> {
        let start = Instant::now();
        let mut writes = Vec::new();
        let mut rebuild = self
            .current
            .as_ref()
            .is_none_or(|r| !Arc::ptr_eq(&r.extra, &self.extra));
        if !rebuild && let Some(last) = &self.current {
            for ([x, y, z], block) in view.diff(base, &last.last)? {
                if let Some(&id) = last.ids.get(block) {
                    writes.push([x, y, z, id]);
                } else {
                    rebuild = true;
                    break;
                }
            }
        }
        let diff = Instant::now();
        let mut fresh = if rebuild {
            Some(self.open(base, view)?)
        } else {
            None
        };
        let resident = fresh.as_mut().or(self.current.as_mut()).unwrap();
        let mut plan = validate_frame(&resident.world, request)?;
        let ready = Instant::now();
        // open() has applied the entire projection. Even a valid prefix of
        // old IDs is meaningless after the palette has been rebuilt.
        if !rebuild {
            plan.ids = resident.world.set(&writes)?;
        }
        if rebuild || full {
            plan.ids = (0..resident.world.sections()).collect();
        }
        let mesh = Instant::now();
        plan.start = mesh;
        let frame = render(
            &resident.world,
            &mut resident.gpu,
            plan,
            path.and_then(Path::to_str),
        );
        let frame = match frame {
            Ok(f) => f,
            Err(e) => {
                // A failed readback must not leave a stale "last" projection.
                if !rebuild {
                    self.current = None;
                }
                return Err(e);
            }
        };
        let metadata = json!({
            "adapter":resident.gpu.info.name,"mode":if rebuild{"rebuild"}else if full{"full"}else{"incremental"},
            "changed":if rebuild{view.len()}else{writes.len()},"dirty":frame.dirty,"sections":resident.world.sections(),
            "diffMs":ms(start,diff),"prepareMs":ms(diff,ready),"relightMs":ms(ready,mesh),
            "times":frame.times,"totalMs":ms(start,Instant::now()),"image":path,"output":frame.output
        });
        resident.last = view.clone();
        if let Some(fresh) = fresh {
            self.extra = fresh.extra.clone();
            self.current = Some(fresh);
        }
        Ok(metadata)
    }
}
