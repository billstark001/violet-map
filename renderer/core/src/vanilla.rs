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

fn lighting(s: &str) -> Properties {
    let mut values = s.split('/');
    let emit = values.next().unwrap().parse().unwrap();
    let filter = values.next().unwrap().parse().unwrap();
    let flags: u8 = values.next().unwrap().parse().unwrap();
    Properties {
        emit,
        filter,
        solid_render: flags & 1 != 0,
        light_permeable: flags & 2 != 0,
        collision_full: flags & 4 != 0,
        emissive: flags & 8 != 0,
        shade: values.next().unwrap().parse().unwrap(),
    }
}

pub(crate) struct Block {
    pub layer: &'static str,
    pub solid: bool,
    pub water_overlay: bool,
    pub always_wet: bool,
    pub base: Properties,
    pub defaults: &'static str,
    pub cull_same: bool,
    pub tint: &'static str,
    cases: Vec<(&'static str, Properties)>,
}

pub(crate) static BLOCKS: LazyLock<HashMap<&str, Block>> = LazyLock::new(|| {
    include_str!("../../data/blocks.tsv")
        .lines()
        .skip(1)
        .map(|line| {
            let mut cols = line.split('\t');
            let id = cols.next().unwrap();
            let layer = cols.next().unwrap();
            let solid = cols.next() == Some("1");
            let water_overlay = cols.next() == Some("1");
            let always_wet = cols.next() == Some("1");
            let mut rules = cols.next().unwrap().split(';');
            let base = lighting(rules.next().unwrap());
            let cases = rules
                .map(|rule| {
                    let (key, value) = rule.split_once(':').unwrap();
                    (key, lighting(value))
                })
                .collect();
            (
                id,
                Block {
                    layer,
                    solid,
                    water_overlay,
                    always_wet,
                    base,
                    cases,
                    defaults: cols.next().unwrap(),
                    cull_same: cols.next() == Some("1"),
                    tint: cols.next().unwrap(),
                },
            )
        })
        .collect()
});

pub(crate) fn block(name: &str) -> Option<&'static Block> {
    BLOCKS.get(name.strip_prefix("minecraft:")?)
}

pub(crate) fn holds_water(name: &str, props: &Value) -> bool {
    props["waterlogged"] == "true" || block(name).is_some_and(|b| b.always_wet)
}

impl Block {
    fn resolve(&self, props: &Value) -> Properties {
        for (conditions, result) in &self.cases {
            if conditions.split(',').all(|term| {
                let (key, value) = term.split_once('=').unwrap();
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
