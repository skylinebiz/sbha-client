//! Embeds every file below SBHA_PAYLOAD (prepared by scripts/build-release.sh).
//! Without it the installer still compiles, for tests, but refuses to install.
use std::{env, fs, path::Path};

fn walk(dir: &Path, base: &Path, out: &mut Vec<(String, String)>) {
    let mut items: Vec<_> = fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).collect();
    items.sort();
    for p in items {
        if p.is_dir() {
            walk(&p, base, out);
        } else {
            println!("cargo:rerun-if-changed={}", p.display());
            out.push((p.strip_prefix(base).unwrap().to_str().unwrap().replace('\\', "/"), p.to_str().unwrap().to_string()));
        }
    }
}

fn main() {
    println!("cargo:rerun-if-env-changed=SBHA_PAYLOAD");
    let mut files = vec![];
    if let Ok(dir) = env::var("SBHA_PAYLOAD") {
        println!("cargo:rerun-if-changed={dir}");
        walk(Path::new(&dir), Path::new(&dir), &mut files);
    }
    let rows: Vec<String> = files.iter().map(|(n, p)| format!("    ({n:?}, include_bytes!({p:?})),\n")).collect();
    let code = format!("pub static FILES: &[(&str, &[u8])] = &[\n{}];\n", rows.concat());
    fs::write(Path::new(&env::var("OUT_DIR").unwrap()).join("payload.rs"), code).unwrap();
}
