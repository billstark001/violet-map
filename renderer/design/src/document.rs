//! Versioned project state. History references immutable section snapshots,
//! not undo commands against GPU palette indices.
use super::*;
use serde_json::json;
use std::io::{Read, Write};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Design {
    pub stack: Stack,
    pub script: Option<String>,
    pub params: BTreeMap<String, Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Revision {
    parents: Vec<usize>,
    title: String,
    design: Design,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Branch {
    head: usize,
    redo: Vec<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Book {
    format: u32,
    base: String,
    revisions: Vec<Revision>,
    active: String,
    branches: BTreeMap<String, Branch>,
    #[serde(skip)]
    draft: Option<Design>,
}
/// A revision stores changed tiles plus references to its first parent's
/// unchanged tiles. Loading also restores the Arc identity used by refresh.
#[derive(Serialize, Deserialize)]
struct Archive {
    book: Book,
    inherited: Vec<Vec<(usize, bool, u32)>>,
}

impl Archive {
    fn pack(original: &Book) -> Self {
        let mut book = original.clone();
        let mut inherited = Vec::with_capacity(book.revisions.len());
        for revision in &mut book.revisions {
            let mut refs = Vec::new();
            if let Some(&parent) = revision.parents.first() {
                let previous = &original.revisions[parent].design.stack;
                for (index, layer) in revision.design.stack.layers.iter_mut().enumerate() {
                    let Ok(i) = previous.find(&layer.name) else {
                        continue;
                    };
                    let old = &previous.layers[i];
                    for (overrides, tiles, prior) in [
                        (false, &mut layer.cells, &old.cells),
                        (true, &mut layer.overrides, &old.overrides),
                    ] {
                        tiles.retain(|key, cells| {
                            if prior.get(key).is_some_and(|s| Arc::ptr_eq(s, cells)) {
                                refs.push((index, overrides, *key));
                                false
                            } else {
                                true
                            }
                        });
                    }
                }
            }
            inherited.push(refs);
        }
        Self { book, inherited }
    }
    fn unpack(mut self, base: &Base) -> Result<Book> {
        let book = &mut self.book;
        ensure!(
            book.format == 1 && book.base == base.fingerprint,
            "wrong project format or base snapshot"
        );
        let n = book.revisions.len();
        ensure!(
            self.inherited.len() == n && book.branches.contains_key(&book.active),
            "invalid project index"
        );
        for b in book.branches.values() {
            ensure!(
                b.head < n && b.redo.iter().all(|i| *i < n),
                "invalid revision"
            );
        }
        for (id, refs) in self.inherited.into_iter().enumerate() {
            let (prior, tail) = book.revisions.split_at_mut(id);
            let rev = &mut tail[0];
            ensure!(
                rev.parents.len() <= 2
                    && rev.parents.iter().all(|i| *i < id)
                    && (id == 0) == rev.parents.is_empty(),
                "invalid revision graph"
            );
            for (index, overrides, key) in refs {
                let old = &prior[*rev.parents.first().context("missing parent")?]
                    .design
                    .stack;
                let layer = rev
                    .design
                    .stack
                    .layers
                    .get_mut(index)
                    .context("bad inherited layer")?;
                let prev = &old.layers[old.find(&layer.name)?];
                let (tiles, parent) = if overrides {
                    (&mut layer.overrides, &prev.overrides)
                } else {
                    (&mut layer.cells, &prev.cells)
                };
                let cells = parent.get(&key).context("bad inherited section")?;
                ensure!(
                    tiles.insert(key, cells.clone()).is_none(),
                    "duplicate section"
                );
            }
            rev.design.stack.validate(base)?;
        }
        Ok(self.book)
    }
}
impl Book {
    pub fn new(base: &Base) -> Self {
        Self {
            format: 1,
            base: base.fingerprint.clone(),
            active: "main".into(),
            revisions: vec![Revision {
                title: "base".into(),
                parents: vec![],
                design: Design::default(),
            }],
            branches: BTreeMap::from([(
                "main".into(),
                Branch {
                    head: 0,
                    redo: vec![],
                },
            )]),
            draft: None,
        }
    }
    pub fn head(&self) -> usize {
        self.branches[&self.active].head
    }
    pub fn current(&self) -> &Design {
        self.draft
            .as_ref()
            .unwrap_or(&self.revisions[self.head()].design)
    }
    pub fn editing(&self) -> bool {
        self.draft.is_some()
    }
    pub fn revision(&self, id: usize) -> Result<&Design> {
        Ok(&self.revisions.get(id).context("unknown revision")?.design)
    }
    pub fn history(&self) -> Value {
        json!({"branch":self.active,"branches":self.branches,"head":self.head(),"transaction":self.editing(),
            "revisions":self.revisions.iter().enumerate().map(|(id,r)|json!({"id":id,"parents":r.parents,"title":r.title})).collect::<Vec<_>>()})
    }
    fn idle(&self) -> Result<()> {
        ensure!(
            !self.editing(),
            "commit or rollback the current transaction first"
        );
        Ok(())
    }
    pub fn begin(&mut self) -> Result<()> {
        self.idle()?;
        self.draft = Some(self.current().clone());
        Ok(())
    }
    pub fn rollback(&mut self) -> Result<()> {
        self.draft.take().context("no transaction")?;
        Ok(())
    }
    pub fn commit(&mut self, title: &str) -> Result<usize> {
        let design = self.draft.take().context("no transaction")?;
        self.record(design, title, None)
    }
    fn record(&mut self, design: Design, title: &str, merge: Option<usize>) -> Result<usize> {
        let head = self.head();
        if merge.is_none() && self.revisions[head].design == design {
            return Ok(head);
        }
        let id = self.revisions.len();
        let parents = std::iter::once(head).chain(merge).collect();
        self.revisions.push(Revision {
            parents,
            title: title.to_string(),
            design,
        });
        let branch = self.branches.get_mut(&self.active).unwrap();
        branch.head = id;
        branch.redo.clear();
        Ok(id)
    }
    /// Accept an already evaluated command. Failing commands never replace the draft.
    pub fn publish(&mut self, design: Design, title: &str) -> Result<usize> {
        if let Some(draft) = &mut self.draft {
            *draft = design;
            Ok(self.head())
        } else {
            self.record(design, title, None)
        }
    }
    pub fn branch(&mut self, name: &str) -> Result<()> {
        self.idle()?;
        ensure!(
            !name.trim().is_empty() && name.len() <= 128 && !self.branches.contains_key(name),
            "invalid or duplicate branch"
        );
        self.branches.insert(
            name.to_string(),
            Branch {
                head: self.head(),
                redo: vec![],
            },
        );
        self.active = name.to_string();
        Ok(())
    }
    pub fn switch(&mut self, name: &str) -> Result<()> {
        self.idle()?;
        ensure!(self.branches.contains_key(name), "unknown branch");
        self.active = name.to_string();
        Ok(())
    }
    pub fn undo(&mut self) -> Result<()> {
        self.idle()?;
        let head = self.head();
        let prev = *self.revisions[head].parents.first().context("no undo")?;
        let b = self.branches.get_mut(&self.active).unwrap();
        b.redo.push(head);
        b.head = prev;
        Ok(())
    }
    pub fn redo(&mut self) -> Result<()> {
        self.idle()?;
        let b = self.branches.get_mut(&self.active).unwrap();
        b.head = b.redo.pop().context("no redo")?;
        Ok(())
    }
    fn ancestors(&self, id: usize) -> BTreeSet<usize> {
        let mut result = BTreeSet::new();
        let mut pending = vec![id];
        while let Some(i) = pending.pop() {
            if result.insert(i) {
                pending.extend(self.revisions[i].parents.iter().copied())
            }
        }
        result
    }
    pub fn merge(&mut self, other: &str, base: &Base) -> Result<usize> {
        self.merge_checked(other, base, |_| Ok(()))
    }
    /// Let a generator check the combined parameter set before publishing.
    pub fn merge_checked(
        &mut self,
        other: &str,
        base: &Base,
        check: impl FnOnce(&Design) -> Result<()>,
    ) -> Result<usize> {
        self.idle()?;
        let right = self.branches.get(other).context("unknown branch")?.head;
        let left = self.head();
        let a = self.ancestors(left);
        if a.contains(&right) {
            return Ok(left);
        }
        let b = self.ancestors(right);
        let common = *a.intersection(&b).last().context("no ancestor")?;
        let ancestors = self.ancestors(common);
        ensure!(
            a.intersection(&b).all(|id| ancestors.contains(id)),
            "conflict: multiple merge bases"
        );
        let ancestor = &self.revisions[common].design;
        let ours = self.current();
        let theirs = &self.revisions[right].design;
        let combined = merge_design(base, ancestor, ours, theirs)?;
        combined.stack.validate(base)?;
        check(&combined)?;
        Projection::default().refresh(base, &combined.stack)?;
        self.record(combined, &format!("merge {other}"), Some(right))
    }
    pub fn save(&self, writer: impl Write) -> Result<()> {
        self.idle()?;
        let mut gzip = flate2::write::GzEncoder::new(writer, flate2::Compression::fast());
        serde_json::to_writer(&mut gzip, &Archive::pack(self))?;
        gzip.finish()?.flush()?;
        Ok(())
    }
    pub fn read(base: &Base, reader: impl Read) -> Result<Self> {
        let json = flate2::read::GzDecoder::new(reader);
        let archive: Archive =
            serde_json::from_reader(std::io::BufReader::new(json.take(512 << 20)))?;
        archive.unpack(base)
    }
}

fn choose<T: Clone + Eq>(a: &T, l: &T, r: &T, label: &str) -> Result<T> {
    if l == a {
        return Ok(r.clone());
    }
    ensure!(r == a || r == l, "conflict: {label}");
    Ok(l.clone())
}
fn merge_map<K: Ord + Clone + std::fmt::Debug, V: Clone + Eq>(
    a: &BTreeMap<K, V>,
    l: &BTreeMap<K, V>,
    r: &BTreeMap<K, V>,
    label: &str,
) -> Result<BTreeMap<K, V>> {
    let mut out = l.clone();
    for k in a.keys().chain(r.keys()) {
        if a.get(k) == r.get(k) {
            continue;
        }
        ensure!(
            l.get(k) == a.get(k) || l.get(k) == r.get(k),
            "conflict: {label} {k:?}"
        );
        if let Some(v) = r.get(k) {
            out.insert(k.clone(), v.clone());
        } else {
            out.remove(k);
        }
    }
    Ok(out)
}
fn merge_tiles(a: &Tiles, l: &Tiles, r: &Tiles, label: &str) -> Result<Tiles> {
    let mut out = l.clone();
    let empty = Section::new();
    for k in a.keys().chain(r.keys()) {
        if a.get(k) == r.get(k) {
            continue;
        }
        let combined = merge_map(
            a.get(k).map_or(&empty, AsRef::as_ref),
            l.get(k).map_or(&empty, AsRef::as_ref),
            r.get(k).map_or(&empty, AsRef::as_ref),
            label,
        )?;
        if combined.is_empty() {
            out.remove(k);
        } else {
            out.insert(*k, Arc::new(combined));
        }
    }
    Ok(out)
}
fn merge_design(base: &Base, a: &Design, l: &Design, r: &Design) -> Result<Design> {
    let mut d = Design {
        params: merge_map(&a.params, &l.params, &r.params, "parameter")?,
        script: choose(&a.script, &l.script, &r.script, "script")?,
        ..Design::default()
    };
    let (a, l, r) = (&a.stack, &l.stack, &r.stack);
    d.stack.groups = merge_map(&a.groups, &l.groups, &r.groups, "group")?;
    d.stack.reserves = choose(&a.reserves, &l.reserves, &r.reserves, "protection")?;
    let order = |s: &Stack| s.layers.iter().map(|x| x.name.clone()).collect::<Vec<_>>();
    let (old, left, right) = (order(a), order(l), order(r));
    let keys = if left.starts_with(&old) && right.starts_with(&old) {
        let mut keys = left;
        for name in &right[old.len()..] {
            if !keys.contains(name) {
                keys.push(name.clone())
            }
        }
        ensure!(
            keys.iter().filter(|n| right.contains(n)).eq(right.iter()),
            "conflict: insertion order"
        );
        keys
    } else {
        choose(&old, &left, &right, "layer order or removal")?
    };
    for layer in a.layers.iter().filter(|x| !keys.contains(&x.name)) {
        for side in [l, r] {
            if let Ok(i) = side.find(&layer.name) {
                ensure!(
                    &side.layers[i] == layer,
                    "conflict: removal of modified layer {}",
                    layer.name
                );
            }
        }
    }
    for name in keys {
        let find = |s: &Stack| s.layers.iter().find(|x| x.name == name).cloned();
        let layer = match (find(a), find(l), find(r)) {
            (Some(a), Some(l), Some(r)) => Layer {
                name: name.clone(),
                generated: choose(&a.generated, &l.generated, &r.generated, &name)?,
                flags: choose(&a.flags, &l.flags, &r.flags, &name)?,
                group: choose(&a.group, &l.group, &r.group, &name)?,
                cells: merge_tiles(&a.cells, &l.cells, &r.cells, &name)?,
                overrides: merge_tiles(&a.overrides, &l.overrides, &r.overrides, &name)?,
            },
            (a, l, r) => choose(&a, &l, &r, &name)?.context("layer removal conflict")?,
        };
        d.stack.layers.push(layer);
    }
    // A change to another layer can still occupy the same physical block.
    let (old, left, right, merged) = (a.raw(base), l.raw(base), r.raw(base), d.stack.raw(base));
    for pos in old
        .keys()
        .chain(left.keys())
        .chain(right.keys())
        .chain(merged.keys())
    {
        let (b, x, y) = (old.get(pos), left.get(pos), right.get(pos));
        let expected = if x == b {
            y
        } else if y == b || x == y {
            x
        } else {
            anyhow::bail!("spatial conflict at {pos:?}")
        };
        ensure!(merged.get(pos) == expected, "layer interference at {pos:?}");
    }
    for layer in l.layers.iter().filter(|q| l.locked(q)) {
        ensure!(
            d.stack.layers.iter().any(|v| v == layer),
            "merge affects locked layer {}",
            layer.name
        );
    }
    for layer in &d.stack.layers {
        if l.locked(layer) {
            ensure!(
                l.layers.contains(layer),
                "merge writes locked group {}",
                layer.group
            );
        }
    }
    Ok(d)
}
