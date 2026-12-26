//! Reuse a generated component only while all upstream reads still match.
use super::*;
use std::cell::RefCell;

#[derive(Clone, Default)]
pub struct ComponentCache {
    base: String,
    entries: HashMap<String, Arc<Entry>>,
}
struct Entry {
    key: String,
    layers: Vec<Layer>,
    reads: Grid,
    cost: usize,
}
struct Recording {
    name: String,
    key: String,
    start: usize,
    budget: usize,
    reads: RefCell<Grid>,
    written: HashSet<Point>,
}
#[derive(Default)]
pub(super) struct Memo {
    prior: ComponentCache,
    next: ComponentCache,
    active: Option<Recording>,
    hits: usize,
}
impl Memo {
    pub(super) fn read(&self, p: Point, state: &str) {
        if let Some(c) = &self.active
            && !c.written.contains(&p)
        {
            c.reads
                .borrow_mut()
                .entry(p)
                .or_insert_with(|| Arc::from(state));
        }
    }
    pub(super) fn write(&mut self, p: Point) {
        if let Some(c) = &mut self.active {
            c.written.insert(p);
        }
    }
    pub(super) fn check_layer(&self, i: usize, total: usize) -> Result<()> {
        ensure!(
            self.active
                .as_ref()
                .is_none_or(|c| i >= c.start && i + 1 == total),
            "component must write new layers in stack order"
        );
        Ok(())
    }
}
impl Host {
    pub fn with_cache(base: Arc<Base>, cache: ComponentCache) -> Self {
        let mut host = Self::new(base);
        if cache.base == host.base.fingerprint {
            let cells: usize = cache
                .entries
                .values()
                .flat_map(|e| &e.layers)
                .flat_map(|l| l.cells.values())
                .map(|s| s.len())
                .sum();
            host.grid.reserve(cells.min(1 << 20));
            host.memo.prior = cache;
        }
        host
    }
    pub fn cache(&self) -> ComponentCache {
        ComponentCache {
            base: self.base.fingerprint.clone(),
            entries: self.memo.next.entries.clone(),
        }
    }
    pub fn hits(&self) -> usize {
        self.memo.hits
    }
    pub fn components(&self) -> usize {
        self.memo.next.entries.len()
    }
    pub fn component_begin(&mut self, name: &str, key: &str) -> Result<bool> {
        ensure!(
            self.generating && self.memo.active.is_none(),
            "components cannot be nested"
        );
        ensure!(
            !name.trim().is_empty() && !self.memo.next.entries.contains_key(name),
            "empty or duplicate component {name}"
        );
        self.current = None;
        if let Some(entry) = self.memo.prior.entries.get(name).cloned()
            && entry.key == key
            && entry
                .reads
                .iter()
                .all(|(&p, v)| self.get(p).ok() == Some(v.as_ref()))
        {
            self.charge(entry.cost)?;
            for layer in &entry.layers {
                ensure!(
                    self.stack.find(&layer.name).is_err(),
                    "component layer conflict: {}",
                    layer.name
                );
                self.stack.register(&layer.group)?;
                for (&t, cells) in &layer.cells {
                    for (&i, v) in cells.iter() {
                        let p = self.base.point(t, i);
                        ensure!(!self.is_protected(p), "protected position {p:?}");
                        self.grid.insert(p, v.clone());
                    }
                }
                self.stack.layers.push(layer.clone());
            }
            self.memo.next.entries.insert(name.to_string(), entry);
            self.memo.hits += 1;
            return Ok(false);
        }
        self.memo.active = Some(Recording {
            name: name.to_owned(),
            key: key.to_owned(),
            start: self.stack.layers.len(),
            budget: self.budget,
            reads: RefCell::default(),
            written: HashSet::new(),
        });
        Ok(true)
    }
    pub fn component_end(&mut self) -> Result<()> {
        let c = self.memo.active.take().context("not in component")?;
        let entry = Entry {
            key: c.key,
            layers: self.stack.layers[c.start..].to_vec(),
            reads: c.reads.into_inner(),
            cost: c.budget - self.budget,
        };
        self.memo.next.entries.insert(c.name, Arc::new(entry));
        self.current = None;
        Ok(())
    }
}
