use super::*;
use crate::settings::Settings;
use serde_json::json;

struct Profile(PathBuf);

impl Profile {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("cnrs-migrate-{}", Uuid::new_v4()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn location(&self, name: &str) -> Location {
        Location::resolve(self.0.join(name).to_str().unwrap())
    }
}

impl Drop for Profile {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn yaml_migrates_all_legacy_fields_without_replacing_existing_owners() {
    let profile = Profile::new();
    let config = "\
preferences:
  environmentVariables: {MIGRATION_VARIABLE: '0123', SHARED_KEY: legacy}
  lastUsedBinary: custom-opencode
  listeningMode: local
  logLevel: WARN
  locale: fr
  showThinkingBlocks: false
  modelRecents: [{providerId: test, modelId: recent}]
  modelFavorites: []
  modelThinkingSelections: {test: high}
theme: dark
opencodeBinaries: [{path: custom-opencode, lastUsed: 1}]
recentFolders: [{path: older}]
server:
  logLevel: INFO
  environmentVariables: {SHARED_KEY: canonical, CURRENT_KEY: keep}
  voiceConversation: {geminiLive: {apiKey: fixture-only}}
ui:
  theme: light
  settings: {locale: en, existingNull: null}
app: {keep: true}
feature: {keep: true}
legacy: {unknown: {keep: true}}
";
    let state = "\
recentFolders: [{path: newer}]
ui:
  models:
    favorites: [{providerId: test, modelId: keep}]
    thinkingSelections: {existing: low}
  remoteProjectHistory: {z: {}, a: {}}
sessionFavorites: {keep: true}
sessionPermissionBlocks: {keep: null}
";
    fs::write(profile.0.join("config.yaml"), config).unwrap();
    fs::write(profile.0.join("state.yaml"), state).unwrap();
    fs::write(profile.0.join("config.yaml.bak"), "prior backup").unwrap();

    let opened = Settings::open(profile.location("config.yaml")).unwrap();
    let cfg = Value::Object(document::read(&opened.location.config).unwrap());
    assert_eq!(
        cfg,
        json!({
            "server": {
                "environmentVariables": {"MIGRATION_VARIABLE": "0123", "SHARED_KEY": "canonical", "CURRENT_KEY": "keep"},
                "listeningMode": "local",
                "logLevel": "INFO",
                "opencodeBinary": "custom-opencode",
                "voiceConversation": {"geminiLive": {"apiKey": "fixture-only"}}
            },
            "ui": {"theme": "light", "settings": {"locale": "en", "existingNull": null, "showThinkingBlocks": false}},
            "app": {"keep": true},
            "feature": {"keep": true},
            "legacy": {"unknown": {"keep": true}}
        })
    );
    let (state_doc, history_order) = document::read_with_history_order(&opened.location.state).unwrap();
    assert_eq!(history_order, ["z", "a"]);
    assert_eq!(
        Value::Object(state_doc),
        json!({
            "ui": {
                "models": {
                    "favorites": [{"providerId": "test", "modelId": "keep"}],
                    "recents": [{"providerId": "test", "modelId": "recent"}],
                    "thinkingSelections": {"existing": "low", "test": "high"}
                },
                "recentFolders": [{"path": "newer"}],
                "opencodeBinaries": [{"path": "custom-opencode", "lastUsed": 1}],
                "remoteProjectHistory": {"a": {}, "z": {}}
            },
            "sessionFavorites": {"keep": true},
            "sessionPermissionBlocks": {"keep": null}
        })
    );
    assert_eq!(fs::read_to_string(profile.0.join("config.yaml.bak")).unwrap(), "prior backup");
    let backups = || {
        fs::read_dir(&profile.0)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|file| file.file_name().unwrap().to_string_lossy().contains(".bak"))
            .collect::<std::collections::BTreeSet<_>>()
    };
    let first_backups = backups();
    assert_eq!(first_backups.len(), 3);
    assert!(first_backups.iter().any(|file| fs::read_to_string(file).unwrap() == config));
    assert_eq!(fs::read_to_string(profile.0.join("state.yaml.bak")).unwrap(), state);
    let yaml = fs::read(&opened.location.config).unwrap();
    let state_yaml = fs::read(&opened.location.state).unwrap();
    let restarted = Settings::open(profile.location("config.yaml")).unwrap();
    assert_eq!(fs::read(&restarted.location.config).unwrap(), yaml);
    assert_eq!(fs::read(&restarted.location.state).unwrap(), state_yaml);
    assert_eq!(backups(), first_backups);
}

#[test]
fn yaml_without_environment_variables_and_unknown_fields_migrates() {
    let profile = Profile::new();
    let location = profile.location("custom.yml");
    fs::write(&location.config, "preferences: {locale: fr}\nunknown: {keep: true}\n").unwrap();
    let settings = Settings::open(location).unwrap();
    assert_eq!(
        Value::Object(document::read(&settings.location.config).unwrap()),
        json!({"ui": {"settings": {"locale": "fr"}}, "legacy": {"unknown": {"unknown": {"keep": true}}}})
    );
    assert!(!settings.location.state.exists());
}

#[test]
fn explicit_legacy_json_migrates_once_into_yaml_and_merges_existing_state() {
    let profile = Profile::new();
    let location = profile.location("old-profile.JSON");
    let legacy = json!({
        "preferences": {
            "environmentVariables": {"OPENCODE_DB": "/legacy/db", "MIGRATION_VARIABLE": "yes"},
            "locale": "fr"
        },
        "recentFolders": [{"path": "json"}],
        "opencodeBinaries": [{"path": "custom-opencode", "lastUsed": 1}],
        "server": {"voiceConversation": {"geminiLive": {"apiKey": "fixture-only"}}}
    });
    fs::write(&location.legacy_json, legacy.to_string()).unwrap();
    fs::write(&location.state, "ui:\n  recentFolders: [{path: canonical}]\n").unwrap();
    let settings = Settings::open(location).unwrap();
    let config_text = fs::read_to_string(&settings.location.config).unwrap();
    let state_text = fs::read_to_string(&settings.location.state).unwrap();
    let cfg = Value::Object(document::read(&settings.location.config).unwrap());
    assert_eq!(cfg["server"]["environmentVariables"], legacy["preferences"]["environmentVariables"]);
    assert_eq!(cfg["server"]["voiceConversation"], legacy["server"]["voiceConversation"]);
    assert_eq!(cfg["ui"]["settings"]["locale"], "fr");
    assert!(cfg.get("preferences").is_none());
    let state = Value::Object(document::read(&settings.location.state).unwrap());
    assert_eq!(
        state,
        json!({"ui": {"recentFolders": [{"path": "canonical"}], "opencodeBinaries": legacy["opencodeBinaries"]}})
    );
    assert!(!settings.location.legacy_json.exists());
    assert_eq!(fs::read_to_string(profile.0.join("old-profile.JSON.bak")).unwrap(), legacy.to_string());

    fs::write(&settings.location.legacy_json, "ignored even if invalid").unwrap();
    let restarted = Settings::open(profile.location("old-profile.JSON")).unwrap();
    assert_eq!(fs::read_to_string(&restarted.location.config).unwrap(), config_text);
    assert_eq!(fs::read_to_string(&restarted.location.state).unwrap(), state_text);
}

#[test]
fn yaml_keeps_explicit_scalar_types_and_uses_config_recents_when_state_is_null() {
    let profile = Profile::new();
    let location = profile.location("config.yaml");
    fs::write(
        &location.config,
        "\
%TAG !b! tag:yaml.org,2002:
---
preferences:
  environmentVariables:
    PLAIN: 0012
    QUOTED: '0012'
    TAGGED_STRING: !b!str 0012
    BINARY: !!binary YQ==
    BINARY_BLOCK: &encoded !<tag:yaml.org,2002:binary> |-
      Yg==
    BINARY_ALIAS: *encoded
    BINARY_HANDLE: !b!binary >-
      Yw==
    FLOW: {\"TEST\":!!binary ZA==}
  extra: {!!int 0012: integer, 0013: implicit, '0014': quoted, !!binary YQ==: binary}
recentFolders: [{path: from-config}]
opencodeBinaries: [{path: custom-opencode, lastUsed: !!int 0012}]
",
    )
    .unwrap();
    fs::write(&location.state, "recentFolders: null\n").unwrap();
    let opened = Settings::open(location).unwrap();
    let config = document::read(&opened.location.config).unwrap();
    let env = &config["server"]["environmentVariables"];
    assert_eq!(env["PLAIN"].as_f64(), Some(12.0));
    assert_eq!(env["QUOTED"], "0012");
    assert_eq!(env["TAGGED_STRING"], "0012");
    assert_eq!(env["BINARY"], json!({"type": "Buffer", "data": [97]}));
    assert_eq!(env["BINARY_BLOCK"], json!({"type": "Buffer", "data": [98]}));
    assert_eq!(env["BINARY_ALIAS"], env["BINARY_BLOCK"]);
    assert_eq!(env["BINARY_HANDLE"], json!({"type": "Buffer", "data": [99]}));
    assert_eq!(env["FLOW"]["TEST"], json!({"type": "Buffer", "data": [100]}));
    assert_eq!(config["ui"]["settings"]["extra"], json!({"12":"integer","13":"implicit","0014":"quoted","a":"binary"}));
    let state = document::read(&opened.location.state).unwrap();
    assert_eq!(state["ui"]["recentFolders"], json!([{"path": "from-config"}]));
    assert_eq!(state["ui"]["opencodeBinaries"][0]["lastUsed"].as_f64(), Some(12.0));
}

#[test]
fn restart_finishes_archiving_json_after_yaml_was_published() {
    let profile = Profile::new();
    let location = profile.location("config.json");
    let json = r#"{"preferences":{"environmentVariables":{"MIGRATION_VARIABLE":"from-json"}}}"#;
    let yaml = "server:\n  environmentVariables:\n    MIGRATION_VARIABLE: from-json\n";
    fs::write(&location.legacy_json, json).unwrap();
    fs::write(&location.config, yaml).unwrap();
    fs::write(profile.0.join("config.json.bak"), "older backup").unwrap();
    backup(&location.legacy_json, json).unwrap();
    record_archive(&location, json, yaml).unwrap();
    let [older_backup, migration_backup] = backup_paths(&location.legacy_json, json);

    let settings = Settings::open(location).unwrap();
    assert_eq!(fs::read_to_string(&settings.location.config).unwrap(), yaml);
    assert!(!settings.location.legacy_json.exists());
    assert!(!archive_receipt(&settings.location).exists());
    assert_eq!(fs::read_to_string(older_backup).unwrap(), "older backup");
    assert_eq!(fs::read_to_string(migration_backup).unwrap(), json);
    fs::remove_file(settings.location.config).unwrap();
    let restarted = Settings::open(profile.location("config.json")).unwrap();
    assert!(!restarted.location.config.exists());
}

#[test]
fn prepared_json_backup_does_not_authorize_another_yaml_profile_to_retire_it() {
    let profile = Profile::new();
    let pending = profile.location("pending.yaml");
    let other = profile.location("other.yaml");
    let json = r#"{"preferences":{"locale":"fr"}}"#;
    let yaml = "ui:\n  settings:\n    locale: fr\n";
    fs::write(&pending.legacy_json, json).unwrap();
    fs::write(&other.config, yaml).unwrap();
    backup(&pending.legacy_json, json).unwrap();
    record_archive(&pending, json, yaml).unwrap();

    Settings::open(other).unwrap();
    assert_eq!(fs::read_to_string(&pending.legacy_json).unwrap(), json);
    let pending = Settings::open(pending).unwrap();
    assert_eq!(document::read(&pending.location.config).unwrap()["ui"]["settings"]["locale"], "fr");
    assert!(!pending.location.legacy_json.exists());
}

#[test]
fn unreadable_state_does_not_consume_legacy_config() {
    let profile = Profile::new();
    let location = profile.location("config.yaml");
    let config = "preferences: {modelFavorites: []}\n";
    let broken_state = "ui: [";
    fs::write(&location.config, config).unwrap();
    fs::write(&location.state, broken_state).unwrap();
    assert!(Settings::open(location).is_err());
    assert_eq!(fs::read_to_string(profile.0.join("config.yaml")).unwrap(), config);
    assert_eq!(fs::read_to_string(profile.0.join("state.yaml")).unwrap(), broken_state);
}

#[test]
fn malformed_owner_shape_does_not_consume_legacy_model_settings() {
    let profile = Profile::new();
    let location = profile.location("config.yaml");
    let config = "preferences: {modelFavorites: [{providerId: test, modelId: favorite}]}\n";
    let state = "ui: {models: []}\n";
    fs::write(&location.config, config).unwrap();
    fs::write(&location.state, state).unwrap();
    assert!(Settings::open(location).is_err());
    assert_eq!(fs::read_to_string(profile.0.join("config.yaml")).unwrap(), config);
    assert_eq!(fs::read_to_string(profile.0.join("state.yaml")).unwrap(), state);
}
