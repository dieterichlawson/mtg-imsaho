//! What lets a proof of the engine built for Kani speak of the engine a
//! game runs, where the two builds differ and no proof can hold both sides
//! (`scripts/kani/differences.tsv` lists every line that differs and what
//! accounts for it).

use std::path::{Path, PathBuf};

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("a source directory").flatten() {
        let path = entry.path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// The proofs' build does not drop the values the engine builds to read
/// once and throw away (`cards::transient`, `cards::discard`): it leaves
/// them, where every other build frees them. That changes nothing a game
/// does only if dropping a value of the engine's does nothing but free
/// its memory, which is so exactly when no type of the engine or of the
/// kernel under it has a destructor of its own. None has: no `impl Drop`
/// is written in either crate.
#[test]
fn no_type_of_the_engine_has_a_destructor_of_its_own() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("the workspace").to_path_buf();
    let mut files = Vec::new();
    sources(&root.join("mtg-engine/src"), &mut files);
    sources(&root.join("mtg-kernel/src"), &mut files);
    assert!(files.len() > 100, "the engine's sources were found: {}", files.len());
    let mut written = Vec::new();
    for path in files {
        let text = std::fs::read_to_string(&path).expect("a readable source");
        for (i, line) in text.lines().enumerate() {
            let code = line.split("//").next().unwrap_or("");
            if code.contains("Drop for ") || code.contains("Drop for<") {
                written.push(format!("{}:{}: {}", path.display(), i + 1, line.trim()));
            }
        }
    }
    assert!(written.is_empty(),
        "a type of the engine has a destructor of its own, which the proofs' build does not run \
         for a value passed to `cards::transient` or `cards::discard`:\n{}", written.join("\n"));
}
