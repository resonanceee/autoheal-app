//! Embeds the English rule files (`rules/**/*.toml`) and every translation (`locales/<locale>/**/*.toml`) for
//! `i18n.rs`, so a new language is only new files: nothing lists them by hand.

use std::path::{Path, PathBuf};

fn tomls(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut es: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    es.sort();
    for p in es {
        if p.is_dir() {
            tomls(&p, out);
        } else if p.extension().is_some_and(|x| x == "toml") {
            out.push(p);
        }
    }
}

fn list(name: &str, root: &Path) -> String {
    // A directory: cargo re-runs this script when anything under it changes (new files too).
    println!("cargo:rerun-if-changed={}", root.display());
    let mut files = vec![];
    tomls(root, &mut files);
    let mut s = format!("pub const {name}: &[(&str, &str)] = &[\n");
    for f in files {
        let rel = f.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
        s += &format!("    ({rel:?}, include_str!({:?})),\n", f.display().to_string());
    }
    s + "];\n"
}

fn main() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let code = list("RULE_FILES", &repo.join("rules")) + &list("LOCALE_FILES", &repo.join("locales"));
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("i18n_files.rs");
    std::fs::write(out, code).unwrap();
}
