//! Keep numeric IDs stable for the lifetime of resident meshes. Only the
//! first atlas replaced inside a transaction needs to survive for rollback.
use anyhow::{Context, Result};
use std::{
    collections::{BTreeSet, HashMap},
    path::PathBuf,
};
use violet_core::{
    scene::Scene,
    source::{Cache, SpriteIndex, SpriteSet},
};
use violet_design::{Base, Projection};
use violet_gpu::gpu::{AtlasBinding, Gpu};

struct Checkpoint {
    states: usize,
    water: bool,
    previous: Option<(SpriteSet, AtlasBinding)>,
    before: Projection,
}

pub struct Resident {
    pub world: Scene,
    pub gpu: Gpu,
    pub ids: HashMap<String, i32>,
    pub last: Projection,
    index: SpriteIndex,
    checkpoint: Option<Checkpoint>,
    /// CPU cells have reverted but the next preview must still replace the
    /// affected meshes. Keep these even if its camera or model fails validation.
    pending: Vec<usize>,
    pub displayed: Option<Projection>,
    pub reverted: bool,
    remesh: bool,
}

impl Resident {
    pub fn new(
        world: Scene,
        gpu: Gpu,
        ids: HashMap<String, i32>,
        index: SpriteIndex,
        view: &Projection,
    ) -> Self {
        Self {
            world,
            gpu,
            ids,
            index,
            last: view.clone(),
            checkpoint: None,
            pending: vec![],
            displayed: None,
            reverted: false,
            remesh: false,
        }
    }

    pub fn register(
        &mut self,
        cache: &mut Cache,
        packs: &[PathBuf],
        names: BTreeSet<&str>,
        in_transaction: bool,
    ) -> Result<bool> {
        if names.is_empty() {
            return Ok(false);
        }
        let palette = names
            .iter()
            .map(|s| violet_core::plan::parse_state(s))
            .collect::<Result<Vec<_>>>()?;
        let addition = cache.prepare_addition(packs, &self.world, &self.index, palette)?;
        let changed = addition.sprites.is_some();
        let prior = if let Some(set) = addition.sprites {
            let old_gpu = self.gpu.replace_atlas(&set.atlas)?;
            // Extremely long animations can exhaust the atlas tick budget.
            // In that case a former animated tile may become mergeable.
            self.remesh |= !set.textures.starts_with(&self.world.textures);
            Some((set.install(&mut self.world, &mut self.index), old_gpu))
        } else {
            None
        };
        if in_transaction {
            let checkpoint = self.checkpoint.get_or_insert_with(|| Checkpoint {
                states: self.world.states.len(),
                water: self.world.water.is_some(),
                previous: None,
                before: self.last.clone(),
            });
            if checkpoint.previous.is_none() {
                checkpoint.previous = prior;
            }
        }
        if self.world.water.is_none() {
            self.world.water = addition.water;
        }
        for (name, state) in names.into_iter().zip(addition.states) {
            self.ids
                .insert(name.to_owned(), self.world.states.len() as i32);
            self.world.states.push(state);
        }
        Ok(changed)
    }
    pub fn commit(&mut self) {
        self.checkpoint = None;
    }
    pub fn rollback(&mut self, base: &Base) -> Result<()> {
        let Some(saved) = self.checkpoint.take() else {
            return Ok(());
        };
        // Relighting needs access to both old and new state definitions.
        // Restore the last projection using only the original prefix BEFORE
        // discarding any temporary IDs. Further edits can then reuse the IDs.
        let writes = saved
            .before
            .diff(base, &self.last)?
            .into_iter()
            .map(|([x, y, z], s)| {
                let id = *self
                    .ids
                    .get(s)
                    .filter(|&&id| (id as usize) < saved.states)
                    .context("checkpoint palette mismatch")?;
                Ok([x, y, z, id])
            })
            .collect::<Result<Vec<_>>>()?;
        self.pending = self.world.set(&writes)?;
        self.displayed = Some(std::mem::replace(&mut self.last, saved.before));
        self.ids.retain(|_, id| (*id as usize) < saved.states);
        self.world.states.truncate(saved.states);
        if !saved.water {
            self.world.water = None;
        }
        if let Some((set, binding)) = saved.previous {
            self.remesh |= !self.world.textures.starts_with(&set.textures);
            set.install(&mut self.world, &mut self.index);
            self.gpu.restore_atlas(binding);
            self.reverted = true;
        }
        Ok(())
    }
    pub fn dirty(&mut self, mut ids: Vec<usize>, full: bool) -> Vec<usize> {
        if full || self.remesh {
            self.remesh = false;
            self.pending.clear();
            return (0..self.world.sections()).collect();
        }
        if !self.pending.is_empty() {
            ids.append(&mut self.pending);
            ids.sort_unstable();
            ids.dedup();
        }
        ids
    }
}
