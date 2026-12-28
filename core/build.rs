//! Names this build after its own source, so that Evolve can tell whether results came from
//! the same agent. The app and the command line of one version get the same name.

use std::path::{Path, PathBuf};

fn main() {
    let mut files = vec![];
    for dir in ["src", "profiles"] {
        println!("cargo:rerun-if-changed={dir}");
        walk(Path::new(dir), &mut files);
    }
    files.sort();
    // FNV-1a, as for the tasks: it only has to notice changes.
    let mut h: u64 = 0xcbf29ce484222325;
    for f in files {
        let name = f.to_string_lossy().replace('\\', "/");
        for b in name.bytes().chain([0]).chain(std::fs::read(&f).unwrap_or_default()) {
            h = (h ^ b as u64).wrapping_mul(0x100000001b3);
        }
    }
    println!("cargo:rustc-env=TELAR_BUILD={h:016x}");
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() { walk(&p, out) } else { out.push(p) }
    }
}
