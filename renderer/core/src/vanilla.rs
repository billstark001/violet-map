//! Offline snapshot of the client's BlockState queries. Resolve only when
//! interning a palette entry, never in the mesh or light propagation loops.
use serde_json::Value;
use std::{collections::HashMap, sync::LazyLock};

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Properties {
    pub emit: u8,
    pub filter: u8,
    pub solid_render: bool,
    pub light_permeable: bool,
    pub collision_full: bool,
    pub emissive: bool,
    pub shade: f32,
}

impl Properties {
    const fn new(emit: u8, filter: u8, flags: u8, shade: f32) -> Self {
        Self {
            emit,
            filter,
            solid_render: flags & 1 != 0,
            light_permeable: flags & 2 != 0,
            collision_full: flags & 4 != 0,
            emissive: flags & 8 != 0,
            shade,
        }
    }
}

pub(crate) struct Block {
    pub layer: &'static str,
    pub solid: bool,
    pub blocks_fluid_flow: bool,
    pub water_overlay: bool,
    pub always_wet: bool,
    pub base: Properties,
    pub defaults: &'static str,
    pub cull_same: bool,
    pub tint: &'static str,
    cases: &'static [(&'static [u16], Properties)],
}

include!(concat!(env!("OUT_DIR"), "/blocks.rs"));

pub(crate) static BLOCKS: LazyLock<HashMap<&str, &Block>> = LazyLock::new(|| {
    let mut blocks = HashMap::with_capacity(BLOCK_COUNT);
    for (names, block) in GROUPS {
        for name in names.split(',') {
            blocks.insert(name, block);
        }
    }
    blocks
});

pub(crate) fn block(name: &str) -> Option<&'static Block> {
    BLOCKS.get(name.strip_prefix("minecraft:")?).copied()
}

pub(crate) fn holds_water(name: &str, props: &Value) -> bool {
    props["waterlogged"] == "true" || block(name).is_some_and(|b| b.always_wet)
}

impl Block {
    fn resolve(&self, props: &Value) -> Properties {
        for (conditions, result) in self.cases {
            if conditions.iter().all(|&i| {
                let (key, value) = TERMS[i as usize];
                props[key] == value
            }) {
                return *result;
            }
        }
        self.base
    }
}

pub(crate) fn resolve(name: &str, props: &Value, meta: &Value) -> Properties {
    let level = |k: &str| meta[k].as_u64().map(|n| n.min(15) as u8);
    if let Some(block) = block(name) {
        let mut resolved = block.resolve(props);
        // Resource-pack overrides replace the client value when the supplied
        // metadata differs from the block's default. Unchanged defaults must
        // not flatten state-dependent lighting (e.g. lit lamps).
        if let Some(v) = level("emit").filter(|&v| v != block.base.emit) {
            resolved.emit = v;
        }
        if let Some(v) = level("filter").filter(|&v| v != block.base.filter) {
            resolved.filter = v;
        }
        if let Some(v) = meta["occludes"]
            .as_bool()
            .filter(|&v| v != block.base.solid_render)
        {
            resolved.solid_render = v;
        }
        return resolved;
    }
    let filter = level("filter").unwrap_or_default();
    let full = meta["occludes"] == true && filter == 15;
    Properties {
        emit: level("emit").unwrap_or_default(),
        filter,
        solid_render: full,
        light_permeable: !full,
        collision_full: full,
        emissive: false,
        shade: if full { 0.2 } else { 1. },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn compiled_registry_matches_every_source_record() {
        fn check_light(light: Properties, text: &str) {
            let flags = u8::from(light.solid_render)
                | (u8::from(light.light_permeable) << 1)
                | (u8::from(light.collision_full) << 2)
                | (u8::from(light.emissive) << 3);
            let mut parts = text.split('/');
            for actual in [light.emit, light.filter, flags] {
                assert_eq!(actual, parts.next().unwrap().parse::<u8>().unwrap());
            }
            assert_eq!(light.shade, parts.next().unwrap().parse::<f32>().unwrap());
            assert!(parts.next().is_none());
        }

        let rows = include_str!("../../data/blocks.tsv").lines().skip(1);
        assert_eq!(BLOCKS.len(), rows.clone().count());
        for row in rows {
            let cols: Vec<_> = row.split('\t').collect();
            let b = BLOCKS[cols[0]];
            assert_eq!(b.layer, cols[1]);
            let mut solid = cols[2].split('/');
            assert_eq!(b.solid, solid.next() == Some("1"));
            assert_eq!(
                b.blocks_fluid_flow,
                solid.next().map_or(b.solid, |s| s == "1")
            );
            assert_eq!(b.water_overlay, cols[3] == "1");
            assert_eq!(b.always_wet, cols[4] == "1");
            assert_eq!(b.defaults, cols[6]);
            assert_eq!(b.cull_same, cols[7] == "1");
            assert_eq!(b.tint, cols[8]);
            let mut rules = cols[5].split(';');
            check_light(b.base, rules.next().unwrap());
            for &(indices, result) in b.cases {
                let (when, light) = rules.next().unwrap().split_once(':').unwrap();
                let terms = indices.iter().map(|&i| TERMS[i as usize]);
                assert!(terms.eq(when.split(',').map(|term| term.split_once('=').unwrap())));
                check_light(result, light);
            }
            assert!(
                rules.next().is_none(),
                "lost lighting rules for {}",
                cols[0]
            );
        }
    }

    #[test]
    fn lighting_and_water_are_state_queries() {
        let read = |name, props| resolve(name, &props, &Value::Null);
        assert_eq!(
            read("minecraft:redstone_lamp", json!({"lit":"true"})).emit,
            15
        );
        assert_eq!(
            read(
                "minecraft:campfire",
                json!({"lit":"false","waterlogged":"false"})
            )
            .emit,
            0
        );
        assert_eq!(
            read("minecraft:light", json!({"level":"7","waterlogged":"true"})).emit,
            7
        );
        assert!(
            read(
                "minecraft:poplar_slab",
                json!({"type":"double","waterlogged":"false"})
            )
            .solid_render
        );
        assert!(holds_water("minecraft:bubble_column", &Value::Null));
        assert!(!holds_water(
            "minecraft:conduit",
            &json!({"waterlogged":"false"})
        ));
    }
}
