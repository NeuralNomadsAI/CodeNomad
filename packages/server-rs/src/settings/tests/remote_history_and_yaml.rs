use super::super::*;

pub(super) fn assert_remote_history_and_yaml_parity(dir: &std::path::Path, env_settings: &Settings) {
    // Remote project history compaction matches TS: out-of-order access, profile purge, legacy delete.
    let rh_settings = Settings::new(Location::resolve(dir.join("remote-history.yaml").to_str().unwrap()));
    let first_p = json!({"id": "first", "baseUrl": "https://first.example", "skipTlsVerify": false});
    let second_p =
        json!({"id": "second", "baseUrl": "https://second.example", "skipTlsVerify": true, "ssh": {"host": "remote"}});
    let key_first =
        serde_json::to_string(&json!(["first", "https://first.example", false, null, "/canonical"])).unwrap();
    let key_legacy = serde_json::to_string(&json!(["first", "https://first.example", false, null, "/legacy"])).unwrap();
    let _ = rh_settings
        .patch(
            Kind::State,
            "ui",
            &json!({
                "remoteServers": [
                    {"id": "first", "name": "first", "baseUrl": "https://first.example", "skipTlsVerify": false},
                    {"id": "second", "name": "second", "baseUrl": "https://second.example", "skipTlsVerify": true, "ssh": {"host": "remote"}}
                ],
                "remoteProjectRecents": [
                    {"policy": first_p, "path": "/legacy", "lastAccessed": 50}
                ]
            }),
        )
        .ok()
        .unwrap();
    let after_legacy_del = rh_settings
        .patch(Kind::State, "ui", &json!({"remoteProjectHistory": {key_legacy.clone(): null}}))
        .ok()
        .unwrap();
    assert_eq!(after_legacy_del["remoteProjectHistory"], json!({}));
    assert!(after_legacy_del.get("remoteProjectRecents").is_none());
    let _ = rh_settings
        .patch(
            Kind::State,
            "ui",
            &json!({"remoteProjectHistory": {key_first.clone(): {"policy": first_p, "path": "/canonical", "lastAccessed": 300}}}),
        )
        .ok()
        .unwrap();
    let after_older = rh_settings
        .patch(
            Kind::State,
            "ui",
            &json!({"remoteProjectHistory": {key_first.clone(): {"policy": first_p, "path": "/canonical", "lastAccessed": 100}}}),
        )
        .ok()
        .unwrap();
    assert_eq!(after_older["remoteProjectHistory"][&key_first]["lastAccessed"], 300);
    // Removing a profile purges its history entries.
    let after_profile_drop = rh_settings
        .patch(
            Kind::State,
            "ui",
            &json!({"remoteServers": [{"id": "second", "name": "second", "baseUrl": "https://second.example", "skipTlsVerify": true, "ssh": {"host": "remote"}}]}),
        )
        .ok()
        .unwrap();
    assert_eq!(after_profile_drop["remoteProjectHistory"], json!({}));

    // Equal-timestamp tie-breaking at the 20-entry limit matches JS wire insertion order (/z first, /a20 evicted).
    let mut raw_entries = Vec::new();
    let z_key = serde_json::to_string(&json!(["second", "https://second.example", true, "remote", "/z"])).unwrap();
    raw_entries.push(format!(
        "{}:{}",
        serde_json::to_string(&z_key).unwrap(),
        json!({"policy": second_p, "path": "/z", "lastAccessed": 500})
    ));
    for i in 1..=20usize {
        let path = format!("/a{i:02}");
        let key = serde_json::to_string(&json!(["second", "https://second.example", true, "remote", path])).unwrap();
        raw_entries.push(format!(
            "{}:{}",
            serde_json::to_string(&key).unwrap(),
            json!({"policy": second_p, "path": path, "lastAccessed": 500})
        ));
    }
    let raw_json = format!(r#"{{"remoteProjectHistory":{{{}}}}}"#, raw_entries.join(","));
    let wire_order = remote_project_history::json_history_key_order(raw_json.as_bytes());
    let parsed: Value = serde_json::from_str(&raw_json).unwrap();
    let (after_tied, tied_order) =
        rh_settings.patch_checked_with_order(Kind::State, "ui", &parsed, &wire_order, |_, _| Ok(())).ok().unwrap();
    let wire_reply =
        serde_json::to_string(&remote_project_history::OrderedStateOwner(after_tied.as_object().unwrap(), &tied_order))
            .unwrap();
    assert!(
        wire_reply.find("/z").unwrap() < wire_reply.find("/a01").unwrap(),
        "JSON wire response must preserve /z before /a01"
    );
    let kept = after_tied["remoteProjectHistory"].as_object().unwrap();
    assert_eq!(kept.len(), 20);
    assert!(kept.contains_key(&z_key), "first wire-order entry /z must survive equal-timestamp compaction");
    let dropped_key =
        serde_json::to_string(&json!(["second", "https://second.example", true, "remote", "/a20"])).unwrap();
    assert!(!kept.contains_key(&dropped_key), "21st wire-order entry /a20 must be deterministically evicted");
    // Subsequent PATCH adding a newer entry reads persisted YAML order (/z first, /a19 last) and evicts /a19, not /z.
    let newer_key =
        serde_json::to_string(&json!(["second", "https://second.example", true, "remote", "/newer"])).unwrap();
    let after_newer = rh_settings
        .patch(
            Kind::State,
            "ui",
            &json!({"remoteProjectHistory": {newer_key.clone(): {"policy": second_p, "path": "/newer", "lastAccessed": 600}}}),
        )
        .ok()
        .unwrap();
    let kept2 = after_newer["remoteProjectHistory"].as_object().unwrap();
    let a19_key = serde_json::to_string(&json!(["second", "https://second.example", true, "remote", "/a19"])).unwrap();
    assert!(kept2.contains_key(&z_key), "persisted YAML order must keep /z on subsequent eviction");
    assert!(kept2.contains_key(&newer_key));
    assert!(!kept2.contains_key(&a19_key), "persisted YAML order must evict /a19 on subsequent newer entry");

    // Legacy remoteProjectRecents order is preserved across its first migration + newer entry,
    // and Windows paths under 4096 UTF-16 code units (>4096 UTF-8 bytes) survive compaction.
    let legacy_recents_path = dir.join("legacy-recents-state.yaml");
    let legacy_recents_settings = Settings::new(Location::resolve(legacy_recents_path.to_str().unwrap()));
    let mut legacy_items = vec![json!({"policy": second_p, "path": "/z", "lastAccessed": 500})];
    for i in 1..=19usize {
        legacy_items.push(json!({"policy": second_p, "path": format!("/a{i:02}"), "lastAccessed": 500}));
    }
    let mut legacy_doc = Doc::new();
    legacy_doc.insert(
        "ui".into(),
        json!({
            "remoteServers": [{"id": "second", "name": "second", "baseUrl": "https://second.example", "skipTlsVerify": true, "ssh": {"host": "remote"}}],
            "remoteProjectRecents": legacy_items,
        }),
    );
    document::write(&legacy_recents_settings.location.state, &legacy_doc).unwrap();
    let after_legacy_newer = legacy_recents_settings
        .patch(
            Kind::State,
            "ui",
            &json!({"remoteProjectHistory": {newer_key.clone(): {"policy": second_p, "path": "/newer", "lastAccessed": 600}}}),
        )
        .ok()
        .unwrap();
    let kept_legacy = after_legacy_newer["remoteProjectHistory"].as_object().unwrap();
    assert!(kept_legacy.contains_key(&z_key), "legacy remoteProjectRecents order must keep /z");
    assert!(!kept_legacy.contains_key(&a19_key), "legacy remoteProjectRecents order must evict /a19");

    let unicode_win_path = format!("C:\\{}", std::iter::repeat_n("界".repeat(160), 10).collect::<Vec<_>>().join("\\"));
    assert!(unicode_win_path.len() > 4096 && unicode_win_path.encode_utf16().count() < 4096);
    let unicode_win_key = serde_json::to_string(&json!([
        "second",
        "https://second.example",
        true,
        "remote",
        unicode_win_path.replace('\\', "/").to_lowercase()
    ]))
    .unwrap();
    let after_utf16 = legacy_recents_settings
        .patch(
            Kind::State,
            "ui",
            &json!({"remoteProjectHistory": {unicode_win_key.clone(): {"policy": second_p, "path": unicode_win_path, "lastAccessed": 700}}}),
        )
        .ok()
        .unwrap();
    assert!(
        after_utf16["remoteProjectHistory"].as_object().unwrap().contains_key(&unicode_win_key),
        "Windows Unicode path under 4096 UTF-16 units must survive compaction"
    );

    // Empty query (`?`) and legacy truthy `skipTlsVerify: "true"` match JS selection-policy.ts.
    let query_policy = json!({"id": "q", "baseUrl": "https://example.test/?", "skipTlsVerify": true});
    let query_key = serde_json::to_string(&json!(["q", "https://example.test/?", true, null, "/q"])).unwrap();
    let mut q_doc = Doc::new();
    q_doc.insert(
        "ui".into(),
        json!({
            "remoteServers": [{"id": "q", "name": "q", "baseUrl": "https://example.test/?", "skipTlsVerify": "true"}],
            "remoteProjectHistory": {
                query_key.clone(): {"policy": query_policy, "path": "/q", "lastAccessed": 100}
            }
        }),
    );
    let q_settings = Settings::new(Location::resolve(dir.join("query-policy.yaml").to_str().unwrap()));
    document::write(&q_settings.location.state, &q_doc).unwrap();
    let after_q = q_settings.patch(Kind::State, "ui", &json!({"recentFolders": []})).ok().unwrap();
    assert!(
        after_q["remoteProjectHistory"].as_object().unwrap().contains_key(&query_key),
        "empty `?` baseUrl and legacy truthy skipTlsVerify must survive compaction"
    );

    // Unicode case-folding in secureEnvVarsMask matches Solid's toUpperCase().
    let unicode_env = Settings::new(Location::resolve(dir.join("unicode-env.yaml").to_str().unwrap()));
    let saved_u = unicode_env
        .patch(
            Kind::Config,
            "server",
            &json!({"environmentVariables": {"É_TOKEN": "1", "é_TOKEN": "2"}, "secureEnvVars": ["É_TOKEN"]}),
        )
        .ok()
        .unwrap();
    assert_eq!(saved_u["secureEnvVars"], json!(["É_TOKEN"]));
    let after_del_one = unicode_env
        .patch(
            Kind::Config,
            "server",
            &json!({"environmentVariables": {"é_TOKEN": null}, "secureEnvVarsMask": {"é_TOKEN": false}}),
        )
        .ok()
        .unwrap();
    assert_eq!(after_del_one["secureEnvVars"], json!(["É_TOKEN"]));
    let after_del_last = unicode_env
        .patch(
            Kind::Config,
            "server",
            &json!({"environmentVariables": {"É_TOKEN": null}, "secureEnvVarsMask": {"É_TOKEN": false}}),
        )
        .ok()
        .unwrap();
    assert_eq!(after_del_last["secureEnvVars"], json!([]));

    // Deleting a notification category, environment variable, or state/ui field on first creation leaves it absent.
    let deleted_cat_settings = Settings::new(Location::resolve(dir.join("deleted-cat.yaml").to_str().unwrap()));
    let deleted_cat = deleted_cat_settings
        .patch(Kind::Config, "ui", &json!({"settings": {"notificationRouting": {"sessionDone": null}}}))
        .ok()
        .unwrap();
    assert!(deleted_cat["settings"]["notificationRouting"].get("sessionDone").is_none());
    assert!(deleted_cat["settings"]["notificationRouting"].get("needsInput").is_some());

    let deleted_env_settings = Settings::new(Location::resolve(dir.join("deleted-env.yaml").to_str().unwrap()));
    let deleted_env = deleted_env_settings
        .patch(Kind::Config, "server", &json!({"environmentVariables": {"TOKEN": null}}))
        .ok()
        .unwrap();
    assert_eq!(deleted_env["environmentVariables"], json!({}));

    let deleted_state_settings = Settings::new(Location::resolve(dir.join("deleted-state.yaml").to_str().unwrap()));
    let deleted_state = deleted_state_settings
        .patch(
            Kind::State,
            "ui",
            &json!({"appearancePreferences": {"light": {"presetId": null, "scheme": {"id": "linen"}}}}),
        )
        .ok()
        .unwrap();
    assert!(deleted_state["appearancePreferences"]["light"].get("presetId").is_none());
    assert_eq!(deleted_state["appearancePreferences"]["light"]["scheme"]["id"], "linen");

    // JS trim parity (`\u{0085}` is non-whitespace in ECMAScript), exact float_roundtrip
    // (`1700000000000.0003` vs `.0004`), and replace_private_state compacting legacy recents.
    let nel_settings = Settings::new(Location::resolve(dir.join("nel-float.yaml").to_str().unwrap()));
    let nel_policy = json!({"id": "nel", "baseUrl": "https://nel.example", "skipTlsVerify": false});
    let nel_key_old = serde_json::to_string(&json!(["nel", "https://nel.example", false, null, "/old"])).unwrap();
    let nel_key_new = serde_json::to_string(&json!(["nel", "https://nel.example", false, null, "/new"])).unwrap();
    let mut nel_doc = Doc::new();
    nel_doc.insert(
        "ui".into(),
        json!({
            "remoteServers": [{"id": "nel", "name": "\u{0085}", "baseUrl": "https://nel.example", "skipTlsVerify": false}],
            "remoteProjectRecents": [{"policy": nel_policy, "path": "/legacy", "lastAccessed": 100}]
        }),
    );
    document::write(&nel_settings.location.state, &nel_doc).unwrap();
    assert!(
        nel_settings
            .replace_private_state("sessionPermissionBlocks", "ses-1", None, Some(json!({"blocked": true})))
            .unwrap()
    );
    let after_private = document::read(&nel_settings.location.state).unwrap();
    assert!(
        after_private["ui"].get("remoteProjectRecents").is_none()
            && after_private["ui"]["remoteProjectHistory"].as_object().is_some_and(|m| m.len() == 1),
        "replace_private_state must compact legacy remoteProjectRecents and keep \\u{{0085}} profile"
    );
    let mut float_entries = vec![
        format!(
            "{}:{}",
            serde_json::to_string(&nel_key_old).unwrap(),
            r#"{"policy":{"id":"nel","baseUrl":"https://nel.example","skipTlsVerify":false},"path":"/old","lastAccessed":1700000000000.0003}"#
        ),
        format!(
            "{}:{}",
            serde_json::to_string(&nel_key_new).unwrap(),
            r#"{"policy":{"id":"nel","baseUrl":"https://nel.example","skipTlsVerify":false},"path":"/new","lastAccessed":1700000000000.0004}"#
        ),
    ];
    for i in 1..=19usize {
        let path = format!("/p{i:02}");
        let key = serde_json::to_string(&json!(["nel", "https://nel.example", false, null, path])).unwrap();
        float_entries.push(format!(
            "{}:{}",
            serde_json::to_string(&key).unwrap(),
            json!({"policy": nel_policy, "path": path, "lastAccessed": 1700000000001.0 + i as f64})
        ));
    }
    let float_json = format!(r#"{{"remoteProjectHistory":{{{}}}}}"#, float_entries.join(","));
    let float_order = remote_project_history::json_history_key_order(float_json.as_bytes());
    let float_patch: Value = serde_json::from_str(&float_json).unwrap();
    let (after_float, _) = nel_settings
        .patch_checked_with_order(Kind::State, "ui", &float_patch, &float_order, |_, _| Ok(()))
        .ok()
        .unwrap();
    let kept_float = after_float["remoteProjectHistory"].as_object().unwrap();
    assert!(kept_float.contains_key(&nel_key_new), "float_roundtrip must keep .0004 over .0003");
    assert!(!kept_float.contains_key(&nel_key_old), "float_roundtrip must evict .0003");

    // Large JS integer timestamps (>= 2^64) written by TS as unquoted YAML integers must remain
    // readable by Rust and never saturate to u64::MAX on direct Rust PATCH.
    let big_ts_settings = Settings::new(Location::resolve(dir.join("big-ts.yaml").to_str().unwrap()));
    let big_key = serde_json::to_string(&json!(["nel", "https://nel.example", false, null, "/big"])).unwrap();
    let big_yaml = format!(
        "ui:\n  remoteServers:\n    - id: nel\n      name: nel\n      baseUrl: https://nel.example\n      skipTlsVerify: false\n  remoteProjectHistory:\n    {}: \n      policy:\n        id: nel\n        baseUrl: https://nel.example\n        skipTlsVerify: false\n      path: /big\n      lastAccessed: 18446744073709552000\n",
        serde_json::to_string(&big_key).unwrap()
    );
    std::fs::write(&big_ts_settings.location.state, big_yaml).unwrap();
    let read_big = big_ts_settings.private_state_owner("ui").unwrap();
    assert_eq!(read_big["remoteProjectHistory"][&big_key]["lastAccessed"].as_f64(), Some(18446744073709551616.0));
    let patched_big = big_ts_settings
        .patch(
            Kind::State,
            "ui",
            &json!({"remoteProjectHistory": {big_key.clone(): {"policy": nel_policy, "path": "/big", "lastAccessed": 18446744073709551616.0}}}),
        )
        .ok()
        .unwrap();
    assert_eq!(
        patched_big["remoteProjectHistory"][&big_key]["lastAccessed"].as_f64(),
        Some(18446744073709551616.0),
        "2^64 lastAccessed must not saturate to u64::MAX"
    );

    // Non-finite YAML floats (.nan / .inf) in an invalid history entry must only drop that
    // entry instead of failing authoritative reads with 503.
    let nan_settings = Settings::new(Location::resolve(dir.join("nan-state.yaml").to_str().unwrap()));
    let nan_yaml = format!(
        "ui:\n  keep: true\n  note: !keep exemple\n  123: old\n  \"123\": note\n  remoteServers:\n    - id: nel\n      name: nel\n      baseUrl: https://nel.example\n      skipTlsVerify: false\n  remoteProjectHistory:\n    {}:\n      policy:\n        id: nel\n        baseUrl: https://nel.example\n        skipTlsVerify: false\n      path: /big\n      lastAccessed: .nan\n",
        serde_json::to_string(&big_key).unwrap()
    );
    std::fs::write(&nan_settings.location.state, nan_yaml).unwrap();
    let read_nan = nan_settings.private_state_owner("ui").unwrap();
    assert_eq!(read_nan["keep"], true);
    assert_eq!(read_nan["note"], "exemple");
    assert_eq!(read_nan["123"], "note");
    assert_eq!(read_nan["remoteProjectHistory"], json!({}));

    // Invalid non-boolean secureEnvVarsMask is rejected cleanly without saving the secret unmasked.
    assert!(
        env_settings
            .patch(
                Kind::Config,
                "server",
                &json!({"environmentVariables": {"BAD_MASK": "secret"}, "secureEnvVarsMask": {"BAD_MASK": "true"}}),
            )
            .is_err()
    );
    // Duplicate remoteProjectHistory JSON key where the first is a non-object still preserves the last map's wire order.
    let dup_json = br#"{"remoteProjectHistory":[1],"remoteProjectHistory":{"/z":{},"a":{}}}"#;
    assert_eq!(remote_project_history::json_history_key_order(dup_json), vec!["/z", "a"]);

    // Corrupt config.yaml and non-object server owner fail authoritative reads and patches.
    let corrupt_path = dir.join("corrupt-server.yaml");
    std::fs::write(&corrupt_path, "server: [unclosed").unwrap();
    let corrupt_settings = Settings::new(Location::resolve(corrupt_path.to_str().unwrap()));
    assert!(corrupt_settings.raw_config_owner("server").is_err());
    let list_server_path = dir.join("list-server.yaml");
    std::fs::write(&list_server_path, "server:\n  - a\n  - b\n").unwrap();
    let list_server = Settings::new(Location::resolve(list_server_path.to_str().unwrap()));
    assert!(list_server.patch(Kind::Config, "server", &json!({"logLevel": "INFO"})).is_err());
    assert_eq!(std::fs::read_to_string(&list_server_path).unwrap(), "server:\n  - a\n  - b\n");

    // Indented blank line inside a multi-line plain scalar starting with 0b10, literal U+2028/U+2029
    // inside double-quoted scalars, and ECMAScript js_trim on logLevel (BOM trimmed, NEL kept).
    let yaml_edge_path = dir.join("yaml-edge.yaml");
    std::fs::write(
        &yaml_edge_path,
        "server:\n  environmentVariables:\n    CODE: 0b10\n      \n      suffix\n    LS: \"a\u{2028}b\"\n    PS: \"c\u{2029}d\"\n",
    )
    .unwrap();
    let yaml_edge = Settings::new(Location::resolve(yaml_edge_path.to_str().unwrap()));
    let read_edge = yaml_edge.raw_config_owner("server").unwrap();
    assert_eq!(read_edge["environmentVariables"]["CODE"], "0b10\nsuffix");
    assert_eq!(read_edge["environmentVariables"]["LS"], "a\u{2028}b");
    assert_eq!(read_edge["environmentVariables"]["PS"], "c\u{2029}d");
    let bom_level = yaml_edge.patch(Kind::Config, "server", &json!({"logLevel": "\u{feff}INFO"})).ok().unwrap();
    assert_eq!(bom_level["logLevel"], "INFO");
    let nel_level = yaml_edge.patch(Kind::Config, "server", &json!({"logLevel": "\u{0085}INFO"})).ok().unwrap();
    assert_eq!(nel_level["logLevel"], "DEBUG");

    // Scientific float keys (1e-7) and integers above 2^53 match ECMAScript Number::toString.
    let sci_path = dir.join("sci-keys.yaml");
    std::fs::write(
        &sci_path,
        "ui:\n  1e-7: keep1\n  \"0.0000001\": keep2\n  1e21: keep3\n  -0.0: keep4\n  9007199254740993: keep5\n",
    )
    .unwrap();
    let sci_settings = Settings::new(Location::resolve(sci_path.to_str().unwrap()));
    let after_sci =
        sci_settings.patch(Kind::Config, "ui", &json!({"settings": {"showThinkingBlocks": true}})).ok().unwrap();
    assert_eq!(after_sci["1e-7"], "keep1");
    assert_eq!(after_sci["0.0000001"], "keep2");
    assert_eq!(after_sci["1e+21"], "keep3");
    assert_eq!(after_sci["0"], "keep4");
    assert_eq!(after_sci["9007199254740992"], "keep5");
}
