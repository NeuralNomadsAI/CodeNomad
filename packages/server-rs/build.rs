fn main() {
    println!("cargo::rerun-if-env-changed=CNRS_BUILD_VERSION");
    println!("cargo::rerun-if-env-changed=TAURI_UPDATER_PUBKEY");
    pairing_page();
}

fn pairing_page() {
    use serde_json::{Map, Value};
    use std::{fs, path::Path};

    fn read(path: impl AsRef<Path>) -> String {
        let path = path.as_ref();
        println!("cargo::rerun-if-changed={}", path.display());
        fs::read_to_string(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
    }

    let catalogue = Path::new("../../crates/rune-theme-codenomad/assets");
    let index: Value = serde_json::from_str(&read(catalogue.join("catalogues.json"))).unwrap();
    let scripts = Path::new("../../scripts/rune");
    let keys: Map<String, Value> = serde_json::from_str(&read(scripts.join("web-pair-keys.json"))).unwrap();
    let mut messages = Map::new();
    for locale in index["locales"].as_array().unwrap().iter().map(|locale| locale.as_str().unwrap()) {
        let strings: Value = serde_json::from_str(&read(catalogue.join(format!("catalogues/{locale}.json")))).unwrap();
        let mut localized = Map::new();
        localized.insert("direction".into(), index["directions"][locale].clone());
        for (name, key) in &keys {
            let key = key.as_str().unwrap();
            let value = strings[key].as_str().unwrap_or_else(|| panic!("Missing {locale} message {key}"));
            localized.insert(name.clone(), Value::String(value.to_owned()));
        }
        messages.insert(locale.to_owned(), Value::Object(localized));
    }
    let script = read(scripts.join("web-pair.mjs"))
        .replace("__RUNE_WEB_PAIR_MESSAGES__", &Value::Object(messages).to_string().replace('<', "\\u003c"));
    let html = read("src/auth/pages/remote-pair.html").replace("<!--PAIR_SCRIPT-->", &script);
    fs::write(Path::new(&std::env::var_os("OUT_DIR").unwrap()).join("remote-pair.html"), html).unwrap();
}
