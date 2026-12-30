//! Native rendering stays lazy. Projection is the last frame submitted
//! successfully, so several edits, an undo or a branch switch need one delta.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap},
    path::{Path, PathBuf},
    time::Instant,
};
use violet_core::{
    atlas::Atlas,
    light::Lighting,
    ms,
    scene::Scene,
    source::{Cache, SpriteIndex},
};
use violet_design::{Base, Projection, state_text};
use violet_gpu::gpu::{Gpu, Style};
use violet_renderer::{Request, discovery::Discovery, render_pixels, validate_frame};

use crate::materials::Resident;

pub struct Preview {
    scene: PathBuf,
    packs: Vec<PathBuf>,
    device: String,
    style: Style,
    cache: Cache,
    extra: BTreeSet<String>,
    transaction: bool,
    opened_in_transaction: bool,
    current: Option<Resident>,
}
impl Preview {
    pub fn displayed(&self) -> Result<(&Scene, &Projection)> {
        let resident = self.current.as_ref().context("render a preview first")?;
        Ok((&resident.world, &resident.last))
    }

    pub fn new(
        scene: PathBuf,
        packs: Vec<PathBuf>,
        device: String,
        style: Style,
        extra: BTreeSet<String>,
    ) -> Self {
        Self {
            scene,
            packs,
            device,
            style,
            extra,
            transaction: false,
            opened_in_transaction: false,
            current: None,
            cache: Cache::default(),
        }
    }
    pub fn begin(&mut self) {
        self.transaction = true;
    }
    pub fn commit(&mut self) {
        if let Some(scene) = &mut self.current {
            scene.commit();
        }
        self.transaction = false;
        self.opened_in_transaction = false;
    }
    pub fn rollback(&mut self, base: &Base) {
        // A transaction that was itself the first draw has no prior atlas.
        // A broken checkpoint can always be discarded: the Book owns edits.
        if self.opened_in_transaction
            || self
                .current
                .as_mut()
                .is_some_and(|scene| scene.rollback(base).is_err())
        {
            self.current = None;
        }
        self.transaction = false;
        self.opened_in_transaction = false;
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
        let mut extra = self.extra.clone();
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
        let index = SpriteIndex::from_document(&doc)?;
        let backend = if cfg!(target_os = "macos") {
            wgpu::Backends::METAL
        } else {
            wgpu::Backends::VULKAN
        };
        let (context, _, _) = Discovery::Auto.open(&self.device, backend)?;
        // A rollback can drop the resident scene. Reopening must use the
        // original source even if the shader file has changed on disk.
        let gpu = Gpu::with_style(context, &world, self.style.clone())?;
        Ok(Resident::new(world, gpu, ids, index, view))
    }
    pub fn draw(
        &mut self,
        base: &Base,
        view: &Projection,
        request: Request,
        path: Option<&Path>,
        full: bool,
    ) -> Result<(Value, Vec<u8>)> {
        let start = Instant::now();
        let rebuild = self.current.is_none();
        let mut fresh = if rebuild {
            Some(self.open(base, view)?)
        } else {
            None
        };
        let resident = fresh.as_mut().or(self.current.as_mut()).unwrap();
        let mut plan = validate_frame(&resident.world, request)?;
        let prepared = Instant::now();
        let changes = if rebuild {
            vec![]
        } else {
            view.diff(base, &resident.last)?
        };
        // A deferred rollback may already have reverted CPU cells while the
        // GPU and the client still refer to the previous successful frame.
        let changed = if rebuild {
            view.len()
        } else if let Some(previous) = &resident.displayed {
            view.diff(base, previous)?.len()
        } else {
            changes.len()
        };
        let missing = changes
            .iter()
            .filter_map(|&(_, s)| (!resident.ids.contains_key(s)).then_some(s))
            .collect::<BTreeSet<_>>();
        let registered = missing.len();
        let diff = Instant::now();
        let atlas_changed =
            resident.register(&mut self.cache, &self.packs, missing, self.transaction)?;
        let ready = Instant::now();
        let writes = changes
            .into_iter()
            .map(|([x, y, z], s)| [x, y, z, resident.ids[s]])
            .collect::<Vec<_>>();
        let dirty = resident.world.set(&writes)?;
        plan.ids = resident.dirty(dirty, rebuild || full);
        let mesh = Instant::now();
        plan.start = mesh;
        let frame = render_pixels(
            &resident.world,
            &mut resident.gpu,
            plan,
            path.and_then(Path::to_str),
        );
        let (frame, pixels) = match frame {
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
            "changed":changed,"dirty":frame.dirty,"sections":resident.world.sections(),
            "registered":registered,"atlasChanged":atlas_changed || resident.reverted,
            "diffMs":ms(prepared,diff),"prepareMs":ms(start,prepared),"materialMs":ms(diff,ready),"relightMs":ms(ready,mesh),
            "times":frame.times,"totalMs":ms(start,Instant::now()),"image":path,"output":frame.output
        });
        resident.last = view.clone();
        resident.displayed = None;
        resident.reverted = false;
        if let Some(fresh) = fresh {
            self.opened_in_transaction = self.transaction;
            self.current = Some(fresh);
        }
        Ok((metadata, pixels))
    }
}
