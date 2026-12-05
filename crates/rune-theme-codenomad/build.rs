use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let manifest = "assets/catalogues.json";
    println!("cargo::rerun-if-changed={manifest}");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("Cargo output directory"));
    let index: serde_json::Value = serde_json::from_slice(&fs::read(manifest)?)?;
    let locales = index["locales"]
        .as_array()
        .ok_or("missing catalogue locales")?;
    let mut catalogues = Vec::new();
    for locale in locales {
        let locale = locale.as_str().ok_or("invalid catalogue locale")?;
        let path = format!("assets/catalogues/{locale}.json");
        println!("cargo::rerun-if-changed={path}");
        let source = fs::read(&path).map_err(|error| format!("{path}: {error}"))?;
        let messages: BTreeMap<String, String> = serde_json::from_slice(&source)?;
        catalogues.push((locale, messages));
    }

    // Share keys across locales. Each locale holds one indexed array; null preserves a
    // missing translation separately from an empty string.
    let keys: Vec<_> = catalogues
        .iter()
        .flat_map(|(_, messages)| messages.keys())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    fs::write(
        out.join("catalogue_keys.rs"),
        format!("pub(super) const KEYS: &[&str] = &{keys:?};\n"),
    )?;
    for (locale, messages) in &catalogues {
        let values: Vec<_> = keys.iter().map(|key| messages.get(*key)).collect();
        let packed = miniz_oxide::deflate::compress_to_vec(&serde_json::to_vec(&values)?, 9);
        fs::write(out.join(format!("{locale}.deflate")), packed)?;
    }
    Ok(())
}
