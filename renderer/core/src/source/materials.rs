//! Resolve additional palette entries without reloading the volume. Scene and
//! GPU mutation are deferred until all models and textures have been checked.
use super::*;
use crate::{
    atlas::Texture,
    model::Baker,
    scene::{Fluid, Scene, State},
};

pub struct SpriteIndex(HashMap<String, u32>);

impl SpriteIndex {
    /// Same order as Atlas::index on the initial scene document.
    pub fn from_document(doc: &Value) -> Result<Self> {
        let keys = doc["atlas"].as_object().context("missing atlas index")?;
        ensure!((1..=65536).contains(&keys.len()), "invalid atlas length");
        Ok(Self(
            keys.keys()
                .enumerate()
                .map(|(i, name)| (name.clone(), i as u32))
                .collect(),
        ))
    }
}

pub struct SpriteSet {
    pub atlas: Atlas,
    pub textures: Vec<Texture>,
    pub index: SpriteIndex,
}

impl SpriteSet {
    pub fn install(self, scene: &mut Scene, index: &mut SpriteIndex) -> Self {
        Self {
            atlas: std::mem::replace(&mut scene.atlas, self.atlas),
            textures: std::mem::replace(&mut scene.textures, self.textures),
            index: std::mem::replace(index, self.index),
        }
    }
}

pub struct MaterialAddition {
    pub states: Vec<State>,
    pub water: Option<Fluid>,
    pub sprites: Option<SpriteSet>,
}

impl Cache {
    /// Only a pack-backed selection can register new states. Like a scene
    /// load, charge all cached assets against pack resource limits.
    pub fn prepare_addition(
        &mut self,
        paths: &[PathBuf],
        scene: &Scene,
        index: &SpriteIndex,
        palette: Vec<Value>,
    ) -> Result<MaterialAddition> {
        ensure!(
            !palette.is_empty() && palette.len() <= 65536 - scene.states.len(),
            "invalid palette extension"
        );
        ensure!(
            !paths.is_empty(),
            "new states require --jar to load their models"
        );
        ensure!(
            self.stamp.as_ref() == Some(&pack::Stamp::read(paths)?),
            "resource pack changed since the preview was opened, reopen the project"
        );
        ensure!(
            index.0.len() == scene.textures.len(),
            "sprite index belongs to a different scene"
        );
        self.assets.begin();
        self.models.begin();
        // Existing terrain, object renderers and biome colours are immutable.
        // Only resolve dependencies of the new states, including fluids.
        let mut doc = json!({"biomeNames":[], "entities":[], "blockEntities":[]});
        doc["palette"] = Value::Array(palette);
        self.resources.prepare(&mut doc, &self.packs)?;
        let repack = self
            .packs
            .extend_cached(&mut doc, &index.0, &mut self.assets)?;
        let sprites = if let Some(mut atlas) = repack {
            let (ids, textures) =
                atlas.extend_index(&doc["atlas"], &doc["textureHasAlpha"], &index.0)?;
            Some(SpriteSet {
                atlas,
                textures,
                index: SpriteIndex(ids),
            })
        } else {
            None
        };
        let ids = sprites.as_ref().map_or(&index.0, |s| &s.index.0);
        let mut baker = Baker::new(&doc["bundle"], ids).with_cache(&mut self.models);
        let states = doc["palette"]
            .as_array()
            .context("expected palette")?
            .iter()
            .map(|p| State::parse(p, &doc["blockInfo"], ids, &mut baker, false))
            .collect::<Result<_>>()?;
        let water = Fluid::parse(&doc["blockInfo"]["minecraft:water"]["fluid"], ids);
        Ok(MaterialAddition {
            states,
            water,
            sprites,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{light::Lighting, plan::parse_state, sample};
    use std::time::{SystemTime, UNIX_EPOCH};

    // A directory pack exercises the real source resolver on CI without
    // requiring a Minecraft install, an active GPU or prerecorded worlds.
    #[test]
    fn extend_a_dry_world_and_keep_its_existing_mesh_ids() -> Result<()> {
        let root = std::env::temp_dir().join(format!(
            "violet-addition-{}-{}",
            std::process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
        ));
        let dir = root.join("assets/minecraft");
        fs::create_dir_all(dir.join("blockstates"))?;
        fs::create_dir_all(dir.join("models/block"))?;
        fs::write(
            root.join("version.json"),
            br#"{"id":"test","world_version":1}"#,
        )?;
        for (id, material) in [("bricks", "z"), ("acacia_planks", "a"), ("oak_log", "z")] {
            fs::write(
                dir.join(format!("blockstates/{id}.json")),
                json!({"variants":{"":{"model":format!("block/{id}")}}}).to_string(),
            )?;
            fs::write(
                dir.join(format!("models/block/{id}.json")),
                json!({
                    "textures":{"top":format!("block/{material}")},
                    "elements":[{"from":[0,0,0],"to":[16,16,16],"faces":{"up":{"texture":"#top"}}}]
                })
                .to_string(),
            )?;
        }
        let paths = std::slice::from_ref(&root);
        let (mut doc, cells) = sample::tower();
        let mut cache = Cache::default();
        let atlas = cache.refresh_assets(&mut doc, paths)?;
        let mut index = SpriteIndex::from_document(&doc)?;
        let mut scene = Scene::build_cached(&doc, &cells, atlas, Lighting::Stored, &mut cache)?;
        assert!(scene.water.is_none());
        let old_id = index.0["minecraft:block/z"];
        let old_table = scene.atlas.table.clone();
        let before = scene.states[1].variants.clone();
        let log = parse_state("oak_log[axis=x]")?;
        let extra = cache.prepare_addition(paths, &scene, &index, vec![log.clone()])?;
        assert!(extra.sprites.is_none());
        assert_eq!(extra.states[0].variants[0].quads[0].texture, old_id);
        let mut material = vec![
            parse_state("acacia_planks")?,
            parse_state("oak_stairs[waterlogged=true]")?,
        ];
        let extra = cache.prepare_addition(paths, &scene, &index, material.clone())?;
        assert!(extra.water.is_some());
        let prior = extra.sprites.unwrap().install(&mut scene, &mut index);
        assert_eq!(index.0["minecraft:block/z"], old_id);
        assert_eq!(scene.states[1].variants, before);
        assert_eq!(
            extra.states[0].variants[0].quads[0].texture,
            index.0["minecraft:block/a"]
        );

        // A cold load sorts 'a' before 'z'. The resident headers still
        // address exactly the same frames in the sorted physical atlas.
        let (mut cold, _) = sample::tower();
        material.push(log);
        cold["palette"].as_array_mut().unwrap().extend(material);
        let mut reference = Cache::default().refresh_assets(&mut cold, paths)?;
        let (lookup, _) = reference.index(&cold["atlas"], &cold["textureHasAlpha"])?;
        assert_eq!(scene.atlas.pixels, reference.pixels);
        assert_ne!(old_id, lookup["minecraft:block/z"]);
        for (key, &i) in &lookup {
            assert_eq!(
                scene.atlas.table[index.0[key] as usize],
                reference.table[i as usize]
            );
        }
        prior.install(&mut scene, &mut index);
        assert_eq!(scene.atlas.table, old_table);
        assert!(!index.0.contains_key("minecraft:block/a"));
        fs::write(root.join("version.json"), b"{}")?;
        let rejected = cache.prepare_addition(paths, &scene, &index, vec![parse_state("stone")?]);
        assert!(rejected.is_err());
        fs::remove_dir_all(root)?;
        Ok(())
    }
}
