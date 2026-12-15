use rune_style_policy::{Bindings, check_module};
use std::{collections::HashMap, fs, path::Path};

fn scan(path: &Path, parent: Option<&Bindings>) -> Result<usize, Box<dyn std::error::Error>> {
    let mut failures = 0;
    let mut entries = if path.is_dir() {
        fs::read_dir(path)?
            .map(|e| e.map(|e| e.path()))
            .collect::<Result<Vec<_>, _>>()?
    } else {
        vec![path.to_owned()]
    };
    // Load the containing module before its children, including foo.rs + foo/bar.rs.
    let root = |p: &Path| p.ends_with("mod.rs") || p.ends_with("main.rs") || p.ends_with("lib.rs");
    entries.sort_by_cached_key(|p| (p.is_dir(), !root(p), p.clone()));
    let mut modules = HashMap::new();
    let mut current = parent.cloned();
    for entry in entries {
        if entry.is_dir() {
            failures += scan(&entry, modules.get(&entry).or(current.as_ref()))?;
        } else if entry.extension().is_some_and(|s| s == "rs") {
            let (errors, scope) =
                check_module(&entry, &fs::read_to_string(&entry)?, current.as_ref())?;
            if root(&entry) {
                current = Some(scope);
            } else {
                modules.insert(entry.with_extension(""), scope);
            }
            for error in errors {
                eprintln!("{}:{}: {}", entry.display(), error.line, error.message);
                failures += 1;
            }
        }
    }
    Ok(failures)
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "packages/rune-app/src".into());
    let count = scan(Path::new(&path), None)?;
    if count != 0 {
        return Err(format!("{count} style policy violations").into());
    }
    Ok(())
}
