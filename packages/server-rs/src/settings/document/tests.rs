use std::fs;

use serde_json::{Value, json};

use super::{Doc, Location, Unreadable, claim_identity, home, merge, read, write};

#[test]
fn locations_follow_the_reference() {
    let dir = crate::shared::test_dir("settings-location");
    let yaml = Location::resolve(dir.join("custom.yml").to_str().unwrap());
    assert_eq!((yaml.config, yaml.state), (dir.join("custom.yml"), dir.join("state.yaml")));
    let json = Location::resolve(dir.join("config.json").to_str().unwrap());
    assert_eq!((json.base.clone(), json.config), (dir.clone(), dir.join("config.yaml")));
    assert_eq!(json.instances, dir.join("instances"));
    let folder = Location::resolve(&format!(" {} ", dir.display()));
    assert_eq!(folder.config, dir.join("config.yaml"));
    assert_eq!(Location::resolve("").base, home().join(".config/codenomad"));
    let bin_file = dir.join("binary-scalar.yaml");
    let folded_val = format!("{} 0b101", "x".repeat(75));
    fs::write(
        &bin_file,
        format!(
            "server:\n  environmentVariables:\n    TOKEN: 0b101\n    BRACKET: prefix[0b101]\n    PATH: /srv/backup[0b101]\n    APOS: it's fine\n    AFTER: 0b11\n    FLOW: [foo\n      0b101, 0b101]\n    FLOW_MAP: {{ CODE: 0b10\n      suffix }}\n    NEL: \"alpha\u{0085}beta\"\n    FOLDED: {}\n      0b101\n    NEXT: 0b10\n",
            "x".repeat(75)
        ),
    )
    .unwrap();
    let bin_doc = read(&bin_file).unwrap();
    assert_eq!(bin_doc["server"]["environmentVariables"]["TOKEN"], json!("0b101"));
    assert_eq!(bin_doc["server"]["environmentVariables"]["BRACKET"], json!("prefix[0b101]"));
    assert_eq!(bin_doc["server"]["environmentVariables"]["PATH"], json!("/srv/backup[0b101]"));
    assert_eq!(bin_doc["server"]["environmentVariables"]["APOS"], json!("it's fine"));
    assert_eq!(bin_doc["server"]["environmentVariables"]["AFTER"], json!("0b11"));
    assert_eq!(bin_doc["server"]["environmentVariables"]["FLOW"], json!(["foo 0b101", "0b101"]));
    assert_eq!(bin_doc["server"]["environmentVariables"]["FLOW_MAP"], json!({"CODE": "0b10 suffix"}));
    assert_eq!(bin_doc["server"]["environmentVariables"]["NEL"], json!("alpha\u{0085}beta"));
    assert_eq!(bin_doc["server"]["environmentVariables"]["FOLDED"], json!(folded_val));
    assert_eq!(bin_doc["server"]["environmentVariables"]["NEXT"], json!("0b10"));
    write(&bin_file, &bin_doc).unwrap();
    let reloaded = read(&bin_file).unwrap();
    assert_eq!(reloaded["server"]["environmentVariables"]["TOKEN"], json!("0b101"));
    assert_eq!(reloaded["server"]["environmentVariables"]["BRACKET"], json!("prefix[0b101]"));
    assert_eq!(reloaded["server"]["environmentVariables"]["PATH"], json!("/srv/backup[0b101]"));
    assert_eq!(reloaded["server"]["environmentVariables"]["FLOW_MAP"], json!({"CODE": "0b10 suffix"}));
    assert_eq!(reloaded["server"]["environmentVariables"]["NEL"], json!("alpha\u{0085}beta"));
    assert_eq!(reloaded["server"]["environmentVariables"]["FOLDED"], json!(folded_val));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn merge_patch_matches_apply_merge_patch() {
    let current = json!({"a": {"b": 1, "c": 2}, "d": [1], "e": "x"});
    let patch = json!({"a": {"b": null, "n": {"z": null}}, "d": {"k": null}, "e": null, "f": {"g": null}});
    assert_eq!(merge(&current, &patch), json!({"a": {"c": 2, "n": {"z": null}}, "d": {"k": null}, "f": {"g": null}}));
    assert_eq!(merge(&current, &json!([1])), json!([1]));
    assert_eq!(merge(&json!("scalar"), &json!({"a": 1})), json!({"a": 1}));
}

#[test]
fn documents_round_trip_and_refuse_unreadable_files() {
    let dir = crate::shared::test_dir("settings-doc");
    let file = dir.join("config.yaml");
    assert_eq!(read(&file), Ok(Doc::new()));
    let doc = json!({"ui": {"settings": {"locale": "fr", "flag": true, "n": 1.5, "list": ["a", "1", "true", ""]}},
        "server": {"serverId": "7c0b9a4e-3a37-4e9b-9d33-2f6f3f8b6c11", "text": "two\nlines"}});
    write(&file, doc.as_object().unwrap()).unwrap();
    assert_eq!(Value::Object(read(&file).unwrap()), doc);
    // The YAML of the reference (`yaml` 2) reads the same way.
    fs::write(
        &file,
        "ui:\n  settings:\n    locale: en\n    count: 3\n    empty: null\n    note: |-\n      a\n      b\n",
    )
    .unwrap();
    assert_eq!(
        Value::Object(read(&file).unwrap()),
        json!({"ui": {"settings": {"locale": "en", "count": 3, "empty": null, "note": "a\nb"}}})
    );
    for broken in ["", "- a\n", "a: [\n", "a: 1\na: 2\n"] {
        fs::write(&file, broken).unwrap();
        assert_eq!(read(&file), Err(Unreadable), "{broken:?}");
    }
    assert_eq!(read(&dir), Err(Unreadable));
    let _ = fs::remove_dir_all(dir);
}

/// The reference merges into the object it parsed: known keys stay in place, new ones come last.
#[test]
fn writes_keep_the_order_on_disk() {
    let dir = crate::shared::test_dir("settings-order");
    let file = dir.join("config.yaml");
    fs::write(&file, "ui:\n  zeta: 1\n  alpha: 2\nserver:\n  sidecars:\n    - port: 1\n      id: a\n  b: x\n").unwrap();
    let current = Value::Object(read(&file).unwrap());
    let patch = json!({"server": {"memoryEnabled": true, "sidecars": [{"port": 2, "id": "a", "name": "n"}]},
        "ui": {"alpha": 3}, "added": {}});
    write(&file, merge(&current, &patch).as_object().unwrap()).unwrap();
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "ui:\n  zeta: 1\n  alpha: 3\nserver:\n  sidecars:\n  - port: 2\n    id: a\n    name: n\n  b: x\n  memoryEnabled: true\nadded: {}\n"
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn identity_is_claimed_once() {
    let dir = crate::shared::test_dir("settings-identity");
    let config = dir.join("config.yaml");
    let first = claim_identity(&config).unwrap();
    assert_eq!(claim_identity(&config).unwrap(), first);
    fs::write(dir.join("config.yaml.server-id"), "not a uuid").unwrap();
    assert!(claim_identity(&config).is_err());
    let _ = fs::remove_dir_all(dir);
}
