//! Embed the project's declarative renderer models in the executable. No npm
//! install, build-time asset server, or source checkout at runtime.
use std::{env, fs, path::Path};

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
fn main() {
    let base = Path::new("../../packages/resources/data-defaults/assets");
    println!("cargo:rerun-if-changed={}", base.display());
    let mut out = String::from("const DEFAULTS: &[(&str,&str)]=&[\n");
    visit(base, base, &mut out);
    out.push_str("];\n");
    fs::write(
        Path::new(&env::var_os("OUT_DIR").unwrap()).join("models.rs"),
        out,
    )
    .unwrap();
}
