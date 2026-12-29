//! Minimal host surface. All edits, including the bulk brush API, pass through
//! the same transaction. World reads consult previously staged writes.
use super::{Host, Invocation};
use anyhow::{Context, Result, ensure};
use serde_json::Value as Json;
use starlark::{
    environment::{Globals, GlobalsBuilder},
    eval::Evaluator,
    starlark_module,
    values::{Value, dict::DictRef, list::ListRef, none::NoneType, tuple::TupleRef},
};

type Point = [i32; 3];

use violet_design::materials::{AIR, GROUND, PLANTS};

pub(super) fn globals() -> Globals {
    let mut builder = GlobalsBuilder::standard().with(violet);
    builder.set("AIR", AIR.to_vec());
    builder.set("PLANTS", PLANTS.to_vec());
    builder.set("GROUND", GROUND.to_vec());
    builder.set("SOFT", [AIR, PLANTS, GROUND, &["water"]].concat());
    builder.build()
}

fn invocation<'a, 'e>(eval: &'a mut Evaluator<'_, '_, 'e>) -> Result<&'a mut Invocation<'e>> {
    eval.extra_mut
        .as_deref_mut()
        .and_then(|ctx| ctx.downcast_mut::<Invocation<'e>>())
        .context("host functions can only run inside build()")
}

// Cached components can only depend on their explicit arguments and reads
// tracked by the Host. Keep globals and clipboard effects outside this scope.
fn outer<'a, 'e>(eval: &'a mut Evaluator<'_, '_, 'e>) -> Result<&'a mut Invocation<'e>> {
    let ctx = invocation(eval)?;
    ensure!(
        !ctx.in_component,
        "operation unavailable in a cached component"
    );
    Ok(ctx)
}

fn sequence<'v>(value: Value<'v>) -> Result<&'v [Value<'v>]> {
    if let Some(list) = ListRef::from_value(value) {
        Ok(list.content())
    } else {
        Ok(TupleRef::from_value(value)
            .context("expected list or tuple")?
            .content())
    }
}

// Starlark lists can share children and form cycles. Bound their expanded
// JSON tree before serde allocates it, including repeated string payloads.
fn command_data(host: &mut Host, value: Value) -> Result<Json> {
    fn check(host: &mut Host, value: Value, depth: u8) -> Result<()> {
        ensure!(depth < 64, "excessive command nesting or cyclic data");
        host.charge(16)?;
        if let Some(text) = value.unpack_str() {
            host.charge(text.len())?;
        } else if let Some(dictionary) = DictRef::from_value(value) {
            for (key, item) in dictionary.iter() {
                host.charge(key.unpack_str().context("expected a string key")?.len())?;
                check(host, item, depth + 1)?;
            }
        } else if let Some(list) = ListRef::from_value(value) {
            for item in list.content() {
                check(host, *item, depth + 1)?;
            }
        } else if let Some(tuple) = TupleRef::from_value(value) {
            for item in tuple.content() {
                check(host, *item, depth + 1)?;
            }
        }
        Ok(())
    }
    check(host, value, 0)?;
    value.to_json_value()
}

fn coordinates<const N: usize>(value: Value) -> Result<[i32; N]> {
    let entries = sequence(value)?;
    ensure!(entries.len() == N, "expected {N} coordinates");
    let mut result = [0; N];
    for (slot, x) in result.iter_mut().zip(entries) {
        *slot = x
            .unpack_i32()
            .context("coordinates must be 32-bit integers")?;
    }
    Ok(result)
}

fn point(value: Value) -> Result<Point> {
    coordinates(value)
}

fn only_names<'v>(value: Value<'v>) -> Result<Option<&'v [Value<'v>]>> {
    if value.is_none() {
        return Ok(None);
    }
    let names = sequence(value)?;
    ensure!(names.len() <= 512, "use a named mask for large filters");
    ensure!(
        names.iter().all(|v| v.unpack_str().is_some()),
        "only requires block names"
    );
    Ok(Some(names))
}

fn name(state: &str) -> &str {
    violet_design::connections::Block::new(state).kind
}

fn write(host: &mut Host, at: Point, material: &str, only: Option<&[Value]>) -> Result<bool> {
    if let Some(names) = only {
        host.charge(1)?;
        let key = name(host.get(at)?);
        if !names.iter().any(|item| item.unpack_str() == Some(key)) {
            return Ok(false);
        }
    }
    host.put(at, material)?;
    Ok(true)
}

fn base_is_soft(key: &str) -> bool {
    AIR.contains(&key) || PLANTS.contains(&key) || key == "water"
}

fn support(host: &mut Host, x: i32, y: i32, z: i32, material: &str, limit: i32) -> Result<()> {
    ensure!((0..=4096).contains(&limit), "invalid foundation depth");
    for offset in 0..=limit {
        let p = [
            x,
            y.checked_sub(offset).context("foundation Y overflow")?,
            z,
        ];
        if !base_is_soft(name(host.get(p)?)) {
            return Ok(());
        }
        host.put(p, material)?;
    }
    anyhow::bail!("no bearing surface under {x},{y},{z}")
}

#[starlark_module]
fn violet(builder: &mut GlobalsBuilder) {
    fn param<'v>(
        key: &str,
        #[starlark(default = NoneType)] default: Value<'v>,
        eval: &mut Evaluator<'v, '_, '_>,
    ) -> anyhow::Result<Value<'v>> {
        let heap = eval.heap();
        let ctx = outer(eval)?;
        ctx.unread.remove(key);
        Ok(ctx.params.get(key).map_or(default, |v| heap.alloc(v)))
    }

    fn component<'v>(
        name: &str,
        function: Value<'v>,
        args: Value<'v>,
        eval: &mut Evaluator<'v, '_, '_>,
    ) -> anyhow::Result<NoneType> {
        let ctx = outer(eval)?;
        let (id, _) = ctx
            .program
            .functions
            .iter()
            .find(|(_, f)| f.value().ptr_eq(function))
            .context("component requires a public module-level function")?;
        // Always call with a copy of the JSON data used for the key. This
        // prevents mutation of the caller's data on cache misses only.
        let data = command_data(ctx.host, args)?;
        let values = data
            .as_array()
            .context("component arguments must be a list or tuple")?;
        let key = serde_json::to_string(&(ctx.program.fingerprint(), id, &data))?;
        if ctx.host.component_begin(name, &key)? {
            ctx.in_component = true;
            let positional: Vec<_> = values.iter().map(|v| eval.heap().alloc(v)).collect();
            eval.eval_function(function, &positional, &[])
                .map_err(|err| err.into_anyhow())?;
            let ctx = invocation(eval)?;
            ctx.in_component = false;
            ctx.host.component_end()?;
        }
        Ok(NoneType)
    }

    fn layer(
        name: &str,
        #[starlark(default = "")] group: &str,
        eval: &mut Evaluator,
    ) -> anyhow::Result<NoneType> {
        invocation(eval)?.host.layer(name, group)?;
        Ok(NoneType)
    }

    fn protect(label: &str, a: Value, b: Value, eval: &mut Evaluator) -> anyhow::Result<NoneType> {
        outer(eval)?.host.protect(label, point(a)?, point(b)?)?;
        Ok(NoneType)
    }

    fn put(
        x: i32,
        y: i32,
        z: i32,
        material: &str,
        #[starlark(default = NoneType)] only: Value,
        eval: &mut Evaluator,
    ) -> anyhow::Result<bool> {
        write(
            invocation(eval)?.host,
            [x, y, z],
            material,
            only_names(only)?,
        )
    }

    fn r#box(
        a: Value,
        b: Value,
        material: &str,
        #[starlark(default = NoneType)] only: Value,
        eval: &mut Evaluator,
    ) -> anyhow::Result<NoneType> {
        let a = point(a)?;
        let b = point(b)?;
        let only = only_names(only)?;
        let host = &mut *invocation(eval)?.host;
        let range = |i: usize| a[i].min(b[i])..=a[i].max(b[i]);
        for x in range(0) {
            for y in range(1) {
                for z in range(2) {
                    write(host, [x, y, z], material, only)?;
                }
            }
        }
        Ok(NoneType)
    }

    fn at(x: i32, y: i32, z: i32, eval: &mut Evaluator) -> anyhow::Result<String> {
        Ok(name(invocation(eval)?.host.get([x, y, z])?).to_owned())
    }

    fn get(x: i32, y: i32, z: i32, eval: &mut Evaluator) -> anyhow::Result<String> {
        Ok(invocation(eval)?.host.get([x, y, z])?.to_owned())
    }

    fn original(x: i32, y: i32, z: i32, eval: &mut Evaluator) -> anyhow::Result<String> {
        Ok(invocation(eval)?.host.original([x, y, z])?.to_owned())
    }

    fn changed(x: i32, y: i32, z: i32, eval: &mut Evaluator) -> anyhow::Result<bool> {
        invocation(eval)?.host.changed([x, y, z])
    }

    fn changed_positions(eval: &mut Evaluator) -> anyhow::Result<Vec<(i32, i32, i32)>> {
        let host = &mut *outer(eval)?.host;
        let mut positions: Vec<_> = host.changes().map(|([x, y, z], _)| (x, y, z)).collect();
        host.charge(positions.len())?;
        positions.sort_unstable();
        Ok(positions)
    }

    fn validate_site(
        center: Value,
        radius: u32,
        allowed: Value,
        exceptions: Value,
        eval: &mut Evaluator,
    ) -> anyhow::Result<NoneType> {
        let [cx, cz] = coordinates(center)?;
        let names = only_names(allowed)?.context("expected allowed block names")?;
        let names: std::collections::HashSet<_> =
            names.iter().filter_map(|item| item.unpack_str()).collect();
        let boxes = sequence(exceptions)?;
        ensure!(boxes.len() <= 128, "too many site exceptions");
        let mut zones = Vec::with_capacity(boxes.len());
        for zone in boxes {
            let [a, b] = sequence(*zone)? else {
                anyhow::bail!("expected a pair of XYZ points per exception")
            };
            zones.push((point(*a)?, point(*b)?));
        }
        let host = &mut *outer(eval)?.host;
        let mut count = 0;
        let square = |n: u32| u128::from(n).pow(2);
        for (p, _) in host.changes() {
            count += 1;
            ensure!(
                square(p[0].abs_diff(cx)) + square(p[2].abs_diff(cz)) <= square(radius),
                "outside the site at {p:?}"
            );
            if zones
                .iter()
                .any(|(a, b)| (0..3).all(|i| (a[i].min(b[i])..=a[i].max(b[i])).contains(&p[i])))
            {
                continue;
            }
            let old = name(host.original(p)?);
            ensure!(names.contains(old), "existing block {old} at {p:?}");
        }
        host.charge(count)?;
        Ok(NoneType)
    }

    fn footing(
        x: i32,
        y: i32,
        z: i32,
        #[starlark(default = "cobblestone")] material: &str,
        #[starlark(default = 16)] limit: i32,
        eval: &mut Evaluator,
    ) -> anyhow::Result<NoneType> {
        support(invocation(eval)?.host, x, y, z, material, limit)?;
        Ok(NoneType)
    }

    fn grade(
        x: i32,
        y: i32,
        z: i32,
        material: &str,
        #[starlark(default = 3)] headroom: i32,
        #[starlark(default = "cobblestone")] foundation: &str,
        eval: &mut Evaluator,
    ) -> anyhow::Result<NoneType> {
        let host = &mut *invocation(eval)?.host;
        ensure!((0..=4096).contains(&headroom), "invalid headroom");
        support(
            host,
            x,
            y.checked_sub(1).context("foundation Y overflow")?,
            z,
            foundation,
            16,
        )?;
        host.charge(headroom as usize)?;
        for h in 1..=headroom {
            let p = [x, y.checked_add(h).context("headroom Y overflow")?, z];
            let k = name(host.get(p)?);
            if !AIR.contains(&k) && (base_is_soft(k) || GROUND.contains(&k)) {
                host.put(p, "air")?;
            }
        }
        host.put([x, y, z], material)?;
        Ok(NoneType)
    }

    fn surface(
        x: i32,
        z: i32,
        start: i32,
        #[starlark(default = NoneType)] ignore: Value,
        eval: &mut Evaluator,
    ) -> anyhow::Result<i32> {
        let ignore = only_names(ignore)?;
        let host = &mut *invocation(eval)?.host;
        for offset in 0..4096 {
            let y = start.checked_sub(offset).context("surface Y overflow")?;
            host.charge(1)?;
            let key = name(host.get([x, y, z])?);
            let skip = match ignore {
                Some(names) => names.iter().any(|v| v.unpack_str() == Some(key)),
                None => AIR.contains(&key) || PLANTS.contains(&key),
            };
            if !skip {
                return Ok(y);
            }
        }
        anyhow::bail!("no surface under {x},{start},{z}")
    }

    fn brush(spec: Value, eval: &mut Evaluator) -> anyhow::Result<Json> {
        let host = &mut *outer(eval)?.host;
        let data = command_data(host, spec)?;
        host.brush(data)
    }

    fn normalize_state(block: &str, eval: &mut Evaluator) -> anyhow::Result<String> {
        invocation(eval)?.host.charge(block.len())?;
        Host::normalize(block)
    }

    // The result depends on the complete stack, including changes made by
    // other components. Evaluate it outside individually cached callbacks.
    fn inspect(query: Value, eval: &mut Evaluator) -> anyhow::Result<Json> {
        let host = &mut *outer(eval)?.host;
        let request = serde_json::from_value(command_data(host, query)?)?;
        host.inspect(request)
    }
}
