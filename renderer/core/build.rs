//! Compile the shared block registry and embed the native model defaults.
use std::{
    collections::{BTreeMap, HashSet},
    env,
    fmt::Write,
    fs,
    path::Path,
};

fn visit(dir: &Path, base: &Path, out: &mut String) {
    let mut files: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    files.sort_unstable();
    for path in files {
        if path.is_dir() {
            visit(&path, base, out);
        } else if path.extension().is_some_and(|s| s == "json") {
            let key = path
                .strip_prefix(base)
                .unwrap()
                .with_extension("")
                .to_string_lossy()
                .replace('\\', "/");
            let body = fs::read_to_string(&path).unwrap();
            out.push_str(&format!("({key:?},{body:?}),\n"));
        }
    }
}

fn flag(value: &str) -> bool {
    match value {
        "0" => false,
        "1" => true,
        _ => panic!("invalid block flag {value}"),
    }
}

fn lighting(text: &str) -> String {
    let mut parts = text.split('/');
    let emit: u8 = parts.next().unwrap().parse().unwrap();
    let filter: u8 = parts.next().unwrap().parse().unwrap();
    let flags: u8 = parts.next().unwrap().parse().unwrap();
    let shade: f32 = parts.next().unwrap().parse().unwrap();
    assert!(parts.next().is_none() && flags < 16 && shade.is_finite());
    format!("Properties::new({emit},{filter},{flags},{shade:?})")
}

// Compare complete records, including the order of state predicates. Shared
// definitions are immutable, with just the name index built on first use.
fn registry() -> String {
    let data = "../data/blocks.tsv";
    println!("cargo:rerun-if-changed={data}");
    let text = fs::read_to_string(data).unwrap();
    let mut groups = BTreeMap::<_, Vec<_>>::new();
    let mut names = HashSet::new();
    for line in text.lines().skip(1) {
        let (id, metadata) = line.split_once('\t').unwrap();
        assert!(
            !id.is_empty() && !id.contains(',') && names.insert(id),
            "invalid or duplicate block {id}"
        );
        groups.entry(metadata).or_default().push(id);
    }
    let mut out = format!(
        "const BLOCK_COUNT: usize = {};\nstatic GROUPS: &[(&str, Block)] = &[\n",
        names.len()
    );
    let mut terms = Vec::new();
    for (metadata, ids) in groups {
        let [layer, flags, overlay, wet, lights, defaults, cull, tint]: [&str; 8] =
            metadata.split('\t').collect::<Vec<_>>().try_into().unwrap();
        let (solid, flow) = flags.split_once('/').unwrap_or((flags, flags));
        let names = ids.join(",");
        let (solid, flow) = (flag(solid), flag(flow));
        let (overlay, wet, cull) = (flag(overlay), flag(wet), flag(cull));
        let mut rules = lights.split(';');
        let base = lighting(rules.next().unwrap());
        writeln!(
            out,
            "({names:?}, Block {{
            layer: {layer:?}, solid: {solid}, blocks_fluid_flow: {flow},
            water_overlay: {overlay}, always_wet: {wet}, base: {base},
            defaults: {defaults:?}, cull_same: {cull}, tint: {tint:?}, cases: &["
        )
        .unwrap();
        // Intern key/value pairs once. Multipart conditions can share many
        // terms, particularly the six orientations of vines and lichen.
        for rule in rules {
            let (conditions, value) = rule.split_once(':').unwrap();
            let mut indices = Vec::new();
            for term in conditions.split(',') {
                let pair = term.split_once('=').unwrap();
                let i = terms
                    .iter()
                    .position(|&item| item == pair)
                    .unwrap_or_else(|| {
                        terms.push(pair);
                        terms.len() - 1
                    });
                indices.push(u16::try_from(i).unwrap());
            }
            writeln!(out, "(&{indices:?}, {}),", lighting(value)).unwrap();
        }
        out.push_str("]}),\n");
    }
    out.push_str("];\n");
    writeln!(out, "static TERMS: &[(&str, &str)] = &{terms:?};").unwrap();
    out
}

fn main() {
    let dir = std::path::PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::write(dir.join("blocks.rs"), registry()).unwrap();
    let base = Path::new("../data/assets");
    println!("cargo:rerun-if-changed={}", base.display());
    let mut out = String::from("const DEFAULTS: &[(&str,&str)]=&[\n");
    visit(base, base, &mut out);
    out.push_str("];\n");
    fs::write(dir.join("models.rs"), out).unwrap();
}
