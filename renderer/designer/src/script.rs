//! Compile an immutable set of Starlark modules once. Each build gets an
//! independent heap and the transaction's scratch Host, never the live scene.
use anyhow::{Context, Result, ensure};
use serde_json::Value as Json;
use starlark::{
    any::ProvidesStaticType,
    environment::{FrozenModule, Globals, Module},
    eval::{Evaluator, ReturnFileLoader},
    syntax::{AstModule, Dialect},
    values::{FrozenHeapName, OwnedFrozenValue},
};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    fs,
    path::{Component, Path, PathBuf},
};
use violet_design::Host;

mod bindings;
#[cfg(test)]
mod tests;

const MAX_MODULES: usize = 64;
const MAX_DEPTH: usize = 16;
const SOURCE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_TICKS: u64 = 8_000_000;
const HEAP_BYTES: usize = 96 * 1024 * 1024;
const OPS: &str = "@violet/ops.star";

#[derive(ProvidesStaticType)]
struct Invocation<'a> {
    host: &'a mut Host,
    params: &'a Json,
    unread: BTreeSet<&'a str>,
    program: &'a Program,
    in_component: bool,
}

fn evaluator_limits(eval: &mut Evaluator, ticks: u64, bytes: usize) -> Result<()> {
    eval.set_max_tick_count(ticks)?;
    eval.set_max_heap_size(bytes)?;
    eval.set_max_callstack_size(128)?;
    Ok(())
}

/// Compiled script and all its transitive imports. Reload explicitly to pick
/// up source changes. The frozen entry point cannot retain a Host reference.
pub struct Program {
    entry: FrozenModule,
    fingerprint: String,
    functions: Vec<(String, OwnedFrozenValue)>,
}

impl Program {
    pub fn load(path: &Path) -> Result<Self> {
        let path = path
            .canonicalize()
            .with_context(|| format!("opening {}", path.display()))?;
        let root = path.parent().context("design path must be a file")?;
        let mut loader = Loader {
            root,
            globals: bindings::globals(),
            modules: HashMap::new(),
            loading: HashSet::new(),
            bytes_left: SOURCE_BYTES,
            ticks_left: MAX_TICKS,
            digest: blake3::Hasher::new(),
            functions: Vec::new(),
        };
        let entry = loader.compile(&path)?;
        let build = entry
            .get("build")
            .context("design must export def build()")?;
        ensure!(
            build.value().function_name().is_some(),
            "build must be a function"
        );
        Ok(Self {
            entry,
            fingerprint: loader.digest.finalize().to_hex().to_string(),
            functions: loader.functions,
        })
    }

    /// Stable across moves of the entire script tree.
    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    pub fn build(&self, params: &Json, host: &mut Host) -> Result<()> {
        let keys = params
            .as_object()
            .context("design parameters must be a JSON object")?
            .keys();
        let mut invocation = Invocation {
            host,
            params,
            unread: keys.map(String::as_str).collect(),
            program: self,
            in_component: false,
        };
        Module::with_temp_heap(|module| -> Result<()> {
            let entry = self.entry.get("build")?;
            let function = module.heap().access_owned_frozen_value(&entry);
            let mut eval = Evaluator::new(&module);
            evaluator_limits(&mut eval, MAX_TICKS, HEAP_BYTES)?;
            eval.extra_mut = Some(&mut invocation);
            eval.eval_function(function, &[], &[])
                .map_err(|err| err.into_anyhow())?;
            Ok(())
        })?;
        ensure!(
            invocation.unread.is_empty(),
            "unused design parameters: {:?}",
            invocation.unread
        );
        Ok(())
    }
}

/// Evaluate on a fresh, unpublished Host. A failed build must not be committed.
pub fn run(path: &Path, params: &Json, host: &mut Host) -> Result<()> {
    Program::load(path)?.build(params, host)
}

struct Loader<'a> {
    root: &'a Path,
    globals: Globals,
    modules: HashMap<PathBuf, FrozenModule>,
    loading: HashSet<PathBuf>,
    bytes_left: u64,
    ticks_left: u64,
    digest: blake3::Hasher,
    functions: Vec<(String, OwnedFrozenValue)>,
}

impl Loader<'_> {
    fn resolve(&self, parent: &Path, request: &str) -> Result<PathBuf> {
        // Disk modules always use canonical absolute paths. The embedded
        // library uses a reserved virtual path and cannot be shadowed.
        if request == OPS {
            return Ok(PathBuf::from(OPS));
        }
        let rel = Path::new(request);
        ensure!(
            !request.contains([':', '\\'])
                && rel.components().all(|c| matches!(c, Component::Normal(_))),
            "load requires a relative .star path without .."
        );
        let path = parent
            .join(rel)
            .canonicalize()
            .with_context(|| format!("resolving load({request:?})"))?;
        ensure!(
            path.starts_with(self.root),
            "module outside design directory"
        );
        Ok(path)
    }

    fn compile(&mut self, path: &Path) -> Result<FrozenModule> {
        if let Some(module) = self.modules.get(path) {
            return Ok(module.clone());
        }
        ensure!(
            path.extension().is_some_and(|s| s == "star"),
            "expected a .star file"
        );
        ensure!(self.loading.len() < MAX_DEPTH, "too many nested loads");
        ensure!(
            self.modules.len() + self.loading.len() < MAX_MODULES,
            "too many modules"
        );
        ensure!(
            self.loading.insert(path.to_owned()),
            "cyclic load at {}",
            path.display()
        );
        let (name, src) = if path == Path::new(OPS) {
            (OPS.to_owned(), include_str!("script/ops.star").to_owned())
        } else {
            let meta = fs::metadata(path)?;
            ensure!(
                meta.is_file() && meta.len() <= self.bytes_left,
                "script is not a regular file or exceeds source budget"
            );
            let name = path
                .strip_prefix(self.root)?
                .to_str()
                .context("script path must be UTF-8")?
                .replace('\\', "/");
            (name, fs::read_to_string(path)?)
        };
        self.bytes_left = self
            .bytes_left
            .checked_sub(src.len() as u64)
            .context("source budget exceeded")?;
        for field in [name.as_bytes(), src.as_bytes()] {
            self.digest.update(&(field.len() as u64).to_le_bytes());
            self.digest.update(field);
        }
        let ast =
            AstModule::parse(&name, src, &Dialect::Standard).map_err(|err| err.into_anyhow())?;
        let mut imports = Vec::new();
        for dependency in ast.loads() {
            let file = self.resolve(
                path.parent().context("no parent module")?,
                dependency.module_id,
            )?;
            imports.push((dependency.module_id.to_owned(), self.compile(&file)?));
        }
        let modules = imports
            .iter()
            .map(|(key, value)| (key.as_str(), value))
            .collect();
        let loader = ReturnFileLoader { modules: &modules };
        let frozen = Module::with_temp_heap(|module| -> Result<FrozenModule> {
            {
                let mut eval = Evaluator::new(&module);
                eval.set_loader(&loader);
                evaluator_limits(&mut eval, self.ticks_left, 8 * 1024 * 1024)?;
                eval.eval_module(ast, &self.globals)
                    .map_err(|err| err.into_anyhow())?;
                self.ticks_left = self
                    .ticks_left
                    .checked_sub(eval.get_total_tick_count())
                    .context("module evaluation budget exceeded")?;
            }
            Ok(module.freeze_named(FrozenHeapName::User(Box::new(name.clone())))?)
        })?;
        // A component's identity must distinguish same-named functions from
        // different modules, even if the caller re-exports them under an alias.
        for export in frozen.names() {
            let function = frozen.get(export.as_str())?;
            if function.value().function_name().is_some() {
                self.functions.push((format!("{name}#{export}"), function));
            }
        }
        self.loading.remove(path);
        self.modules.insert(path.to_owned(), frozen.clone());
        Ok(frozen)
    }
}
