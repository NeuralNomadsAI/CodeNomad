use super::*;
use crate::subagent_depth::document::DocError;
use crate::subagent_depth::jsonc::{string, utf16};
use axum::http::header;

fn golden() -> Value {
    serde_json::from_str(include_str!("../../tests/fixtures/depth-golden.json")).unwrap()
}
fn document(spec: &Value, target: &str) -> Document {
    Document {
        requested: target.into(),
        write: target.into(),
        exists: spec["exists"].as_bool().unwrap(),
        mode: spec["mode"].as_u64().unwrap() as u32,
        text: utf16(spec["text"].as_str().unwrap()),
        bom: spec["bom"].as_bool().unwrap(),
    }
}
fn outcome(r: Result<String, DocError>) -> Value {
    match r {
        Ok(t) => json!({"text": t}),
        Err(DocError::Plain) => json!({"error": {"plain": true}}),
        Err(DocError::Invalid(m)) => json!({"error": {"kind": "invalid", "message": m}}),
        Err(DocError::Conflict(m)) => json!({"error": {"kind": "conflict", "message": m}}),
        Err(DocError::Filesystem(m)) => json!({"error": {"kind": "filesystem", "message": m}}),
    }
}
fn exposed(v: &Value) -> Option<bool> {
    v.as_bool()
}

#[test]
fn audit_prefs_depth_preserves_inherited_media_storage() {
    let g = golden();
    let path = g["target"].as_str().unwrap();
    let d = document(&g["cases"][0]["document"], path);
    let entries = g["entrySets"]["globalDepth"].as_array().unwrap();
    let text = edit_text(&d, entries, path, g["directory"].as_str().unwrap(), Some(3.0), Some(true)).unwrap();
    let edited = doc::with_text(&d, &text);
    assert_eq!(doc::read(&edited, &["experimental", "media_blob"]).unwrap(), Some(J::Bool(true)));
}

#[test]
fn audit_prefs_depth_inherit_after_global_media_disabled() {
    let path = "/repo/opencode.jsonc";
    let mut entries = [
        json!({"type":"document", "path":"/global/opencode.jsonc",
            "info":{"experimental":{"subagent_depth":5,"media_blob":true}}}),
        json!({"type":"document", "path":path, "info":{}}),
    ];
    let override_depth = |input: &[u8]| {
        let d = doc::decode(path.into(), path.into(), true, 0o600, input).unwrap();
        doc::with_text(&d, &edit_text(&d, &entries, path, "/repo", Some(3.0), Some(true)).unwrap())
    };
    let copied = override_depth(b"{}");
    let explicit = override_depth(br#"{"experimental":{"media_blob":true}}"#);
    let media = ["experimental", "media_blob"];
    assert_eq!(doc::read(&copied, &media).unwrap(), Some(J::Bool(true)));

    entries[0]["info"]["experimental"]["media_blob"] = json!(false);
    let inherit = |project: &Document| {
        let reset = edit_text(project, &entries, path, "/repo", None, Some(false)).unwrap();
        doc::read(&doc::with_text(project, &reset), &["experimental"]).unwrap()
    };
    assert_eq!(inherit(&explicit), Some(J::obj(&[("media_blob", J::Bool(true))])));
    // Images writes the selected value to both Global and the deciding Project.
    let mirrored = doc::edit_setting(&copied, &media, Some(J::Bool(false))).unwrap();
    assert_eq!(inherit(&doc::with_text(&copied, &mirrored)), None);
    let reenabled = doc::edit_setting(&doc::with_text(&copied, &mirrored), &media, Some(J::Bool(true))).unwrap();
    assert_eq!(inherit(&doc::with_text(&copied, &reenabled)), inherit(&explicit));
    let sibling = doc::edit_setting(&copied, &["experimental", "image_generate"], Some(J::Bool(true))).unwrap();
    assert_eq!(inherit(&doc::with_text(&copied, &sibling)), Some(J::obj(&[("image_generate", J::Bool(true))])));
    assert_eq!(inherit(&copied), None, "the depth editor's copy still masks Global depth 5");
}

#[test]
fn audit_prefs_depth_inherit_restores_global_depth_with_automations() {
    let g = golden();
    let path = g["target"].as_str().unwrap();
    let dir = g["directory"].as_str().unwrap();
    let d = document(&g["cases"][0]["document"], path);
    let mut entries = g["entrySets"]["automations"].as_array().unwrap().clone();
    entries[0]["info"]["experimental"]["subagent_depth"] = json!(5);
    let text = edit_text(&d, &entries, path, dir, Some(3.0), None).unwrap();
    let project = doc::with_text(&d, &text);
    let reset = edit_text(&project, &entries, path, dir, None, None).unwrap();
    assert_eq!(
        doc::read(&doc::with_text(&project, &reset), &["experimental"]).unwrap(),
        None,
        "a project block left by the editor still masks the global depth of 5"
    );
}

#[test]
fn audit_prefs_depth_inherit_after_global_automations_disabled() {
    let path = "/repo/opencode.jsonc";
    let d = doc::decode(path.into(), path.into(), true, 0o600, b"{}").unwrap();
    let mut entries = [
        json!({"type":"document", "path":"/global/opencode.jsonc",
            "info":{"experimental":{"subagent_depth":5,"automations":true}}}),
        json!({"type":"document", "path":path, "info":{}}),
    ];
    let text = edit_text(&d, &entries, path, "/repo", Some(3.0), None).unwrap();
    let project = doc::with_text(&d, &text);
    assert_eq!(doc::read(&project, &["experimental", "automations"]).unwrap(), Some(J::Bool(true)));

    entries[0]["info"]["experimental"]["automations"] = json!(false);
    let reset = edit_text(&project, &entries, path, "/repo", None, None).unwrap();
    assert_eq!(doc::read(&doc::with_text(&project, &reset), &["experimental"]).unwrap(), None);
}

#[tokio::test]
async fn audit_prefs_depth_preserves_media_enabled_between_config_reads() {
    use crate::{auth, files, opencode::Native, settings};
    use axum::{Router, routing::get};

    let root = crate::shared::test_dir("depth-media");
    let global = root.join("global");
    let project = root.join("project");
    std::fs::create_dir(&global).unwrap();
    std::fs::create_dir(&project).unwrap();
    let file = project.join("opencode.jsonc");
    std::fs::write(&file, "{}").unwrap();
    let expected = doc::expectation(&fs::load(file.to_str().unwrap()).unwrap());

    let project_file = file.clone();
    let config = move || {
        let global_file = global.join("opencode.jsonc");
        // The first read creates the global file with storage off; the queued reread enables it.
        let info = json!({"experimental":{"media_blob":global_file.exists()}});
        std::fs::write(&global_file, info.to_string()).unwrap();
        let entries = json!([
            {"type":"directory","path":global},
            {"type":"document","path":global_file,"info":info},
            {"type":"document","path":project_file,"info":{}}
        ]);
        async move { Json(entries) }
    };
    let schema = json!({"components":{"schemas":{"Config.InfoEncoded":{"properties":{"experimental":{"properties":{
        "subagent_depth":{"type":"integer","minimum":0}, "media_blob":{"type":"boolean"}
    }}}}}}});
    let native = Router::new()
        .route("/api/config", get(config))
        .route("/api/plugin", get(|| async { Json(json!({"data":[]})) }))
        .route("/api/agent", get(|| async { Json(json!({"data":[]})) }))
        .route("/openapi.json", get(move || async move { Json(schema) }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let connection = Native::test_connection(listener.local_addr().unwrap());
    let task = tokio::spawn(async move { axum::serve(listener, native).await.unwrap() });
    let auth = auth::Auth::new(auth::Settings {
        username: "test".into(),
        password: None,
        file: None,
        cookie: "test".into(),
        token: false,
        managed_local: false,
        skip: true,
        idle: Duration::ZERO,
        absolute: Duration::ZERO,
    })
    .unwrap();
    let app = App::new(
        auth,
        0,
        root.clone(),
        root.clone(),
        false,
        settings::Settings::new(settings::document::Location::resolve(root.join("config.yaml").to_str().unwrap())),
        json!({}),
        connection,
        "opencode".into(),
        None,
        files::watch::Watches::new(tokio::sync::mpsc::channel(1).0),
    );
    let id = uuid::Uuid::new_v4();
    app.inner.lock().unwrap().workspaces.push(Workspace {
        id,
        request_id: None,
        path: project.clone(),
        name: None,
        status: "ready",
        proxy_path: format!("/workspaces/{id}/instance"),
        binary_id: "opencode".into(),
        binary_label: "opencode".into(),
        created_at: String::new(),
        updated_at: String::new(),
        location: json!({"directory":project}),
        temporary: None,
    });
    update(&app, &id.to_string(), project.to_str().unwrap(), Some(3.0), &expected).await.unwrap();
    let saved = fs::load(file.to_str().unwrap()).unwrap();
    task.abort();
    drop(app);
    std::fs::remove_dir_all(root).unwrap();
    assert_eq!(doc::read(&saved, &["experimental", "subagent_depth"]).unwrap(), Some(J::Num(3.0)));
    assert_eq!(doc::read(&saved, &["experimental", "media_blob"]).unwrap(), Some(J::Bool(true)));
}

#[test]
fn depth_round_trip_preserves_explicit_project_settings_and_unmasks_copied_ones() {
    let path = "/repo/opencode.jsonc";
    let entries = [
        json!({"type":"document", "path":"/global/opencode.jsonc",
            "info":{"experimental":{"subagent_depth":5,"automations":true,"media_blob":true}}}),
        json!({"type":"document", "path":path, "info":{}}),
    ];
    for input in [
        "{}",
        r#"{"experimental":{"automations":true}}"#,
        r#"{"experimental":{"automations":false,"media_blob":false}}"#,
        r#"{"experimental":{"schedules":false}}"#,
    ] {
        let d = doc::decode(path.into(), path.into(), true, 0o600, input.as_bytes()).unwrap();
        let mut current = d.clone();
        for depth in [Some(3.0), Some(0.0), None] {
            let text = edit_text(&current, &entries, path, "/repo", depth, Some(true)).unwrap();
            current = doc::with_text(&current, &text);
            if depth.is_some() && input == "{}" {
                assert_eq!(doc::read(&current, &["experimental", "automations"]).unwrap(), Some(J::Bool(true)));
                assert_eq!(doc::read(&current, &["experimental", "media_blob"]).unwrap(), Some(J::Bool(true)));
            }
        }
        assert_eq!(doc::read(&current, &[]).unwrap(), doc::read(&d, &[]).unwrap(), "{input}");
    }
}

#[test]
fn audit_prefs_depth_inherit_keeps_comment_on_next_setting() {
    let path = "/repo/opencode.jsonc";
    let input = b"{\"experimental\":{\"subagent_depth\":3,\n// Keep image storage enabled\n\"media_blob\":true}}";
    let d = doc::decode(path.into(), path.into(), true, 0o600, input).unwrap();
    let entries = [json!({"type":"document", "path":path, "info":{}})];
    let reset = edit_text(&d, &entries, path, "/repo", None, None).unwrap();
    assert!(string(&reset).contains("Keep image storage enabled"));
}

#[test]
fn edits_equal_the_reference_byte_for_byte() {
    let g = golden();
    let (target, directory) = (g["target"].as_str().unwrap(), g["directory"].as_str().unwrap());
    let mut checked = 0;
    for case in g["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let d = document(&case["document"], target);
        assert_eq!(doc::expectation(&d), case["expectation"], "{name} expectation");
        let read = doc::read(&d, &["experimental", "subagent_depth"])
            .map(|v| string(&jsonc::stringify(&v.unwrap_or(J::Null), None)));
        assert_eq!(outcome(read), case["read"], "{name} read");
        assert_eq!(rules::nesting_rule_skipped(&d), case["skipped"], "{name} skipped");
        for (i, e) in [None, Some(true), Some(false)].into_iter().enumerate() {
            let r =
                rules::without_redundant(&d, e, None).map(|t| if t.is_some() { "yes".into() } else { String::new() });
            assert_eq!(outcome(r), case["empty"][i], "{name} emptyExperimental {e:?}");
        }
        for r in case["results"].as_array().unwrap() {
            let entries = g["entrySets"][r["entries"].as_str().unwrap()].as_array().unwrap().clone();
            let value = r["value"].as_f64();
            let path = r["path"].as_str().unwrap();
            let label = format!("{name} {path} {} {value:?} {:?}", r["entries"], r["exposed"]);
            let out = edit_text(&d, &entries, path, directory, value, exposed(&r["exposed"])).map(|t| string(&t));
            assert_eq!(outcome(out.clone()), r["out"], "{label}");
            if let (Some(back), Ok(text)) = (r.get("back"), out) {
                let edited = doc::with_text(&d, &utf16(&text));
                let again =
                    edit_text(&edited, &entries, path, directory, None, exposed(&r["exposed"])).map(|t| string(&t));
                assert_eq!(outcome(again), *back, "{label} back to Inherit");
            }
            checked += 1;
        }
    }
    assert!(checked > 500);
}

#[test]
fn formatter_matches_the_reference_layouts() {
    let g = golden();
    for e in g["edits"].as_array().unwrap() {
        let d = Document {
            requested: String::new(),
            write: String::new(),
            exists: true,
            mode: 0o666,
            text: utf16(e["text"].as_str().unwrap()),
            bom: false,
        };
        let keys: Vec<&str> = e["keys"].as_array().unwrap().iter().map(|k| k.as_str().unwrap()).collect();
        let value = if e["remove"] == true { None } else { Some(J::from_json(&e["value"])) };
        let out = doc::edit_setting(&d, &keys, value).map(|t| string(&t));
        assert_eq!(outcome(out), e["out"], "{} {:?}", e["text"], keys);
    }
}

#[test]
fn nesting_effects_match_the_reference() {
    for e in golden()["effects"].as_array().unwrap() {
        let r = e["rules"].as_array().unwrap();
        let ic = e["ignoreCase"].as_bool().unwrap();
        assert_eq!(rules::nesting_effect(r, ic).map_or(Value::Null, |x| json!(x)), e["effect"], "{e}");
        assert_eq!(rules::tool_hidden(r, ic), e["hidden"], "{e}");
    }
}

#[test]
fn requests_are_validated_like_zod() {
    assert_eq!(query_directory(Some("directory=%20C%3A%5Cx%20")), Some("C:\\x".into()));
    assert_eq!(query_directory(Some("directory=a+b")), Some("a b".into()));
    for bad in [
        None,
        Some(""),
        Some("directory="),
        Some("directory=%20"),
        Some("directory=a&directory=b"),
        Some("directory=a&x=1"),
    ] {
        assert_eq!(query_directory(bad), None, "{bad:?}");
    }
    assert_eq!(query_directory(Some(&format!("directory={}", "a".repeat(32_769)))), None);
    let e = "a".repeat(64);
    let ok = |b: Value| mutation(b.to_string().as_bytes());
    assert_eq!(
        ok(json!({"location":{"directory":" d "},"depth":3,"expectation":e})),
        Some(("d".into(), Some(3.0), e.clone()))
    );
    assert_eq!(
        ok(json!({"location":{"directory":"d"},"depth":null,"expectation":e})),
        Some(("d".into(), None, e.clone()))
    );
    assert_eq!(ok(json!({"location":{"directory":"d"},"depth":2.0,"expectation":e})).unwrap().1, Some(2.0));
    for bad in [
        json!({"location":{"directory":"d"},"depth":-1,"expectation":e}),
        json!({"location":{"directory":"d"},"depth":1.5,"expectation":e}),
        json!({"location":{"directory":"d"},"depth":9007199254740992.0,"expectation":e}),
        json!({"location":{"directory":"d"},"depth":"3","expectation":e}),
        json!({"location":{"directory":"d"},"expectation":e}),
        json!({"location":{"directory":"d","workspaceID":"w"},"depth":1,"expectation":e}),
        json!({"location":{"directory":"d"},"depth":1,"expectation":"A".repeat(64)}),
        json!({"location":{"directory":"d"},"depth":1,"expectation":e,"extra":1}),
        json!({"location":{"directory":""},"depth":1,"expectation":e}),
    ] {
        assert_eq!(ok(bad.clone()), None, "{bad}");
    }
    assert_eq!(mutation(b"not json"), None);
}

#[test]
fn bodies_are_parsed_like_fastify() {
    let with = |t: Option<&str>| {
        let mut h = HeaderMap::new();
        if let Some(t) = t {
            h.insert(header::CONTENT_TYPE, t.parse().unwrap());
        }
        h
    };
    let code = |r: Result<(), Error>| {
        r.err().map(|(s, Json(b))| (s.as_u16(), b["code"].as_str().or(b["error"].as_str()).unwrap().to_string()))
    };
    assert_eq!(code(content(&with(Some("application/json; charset=utf-8")), b"{}")), None);
    assert_eq!(
        code(content(&with(Some("application/json")), b"")).unwrap(),
        (400, "FST_ERR_CTP_EMPTY_JSON_BODY".into())
    );
    assert_eq!(
        code(content(&with(Some("application/json")), b"{")).unwrap(),
        (400, "FST_ERR_CTP_INVALID_JSON_BODY".into())
    );
    assert_eq!(
        code(content(&with(Some("application/json")), br#"{"a":{"__proto__":1}}"#)).unwrap().1,
        "FST_ERR_CTP_INVALID_JSON_BODY"
    );
    assert_eq!(code(content(&with(Some("application/json")), br#"{"a":"\"__proto__\":"}"#)), None);
    assert_eq!(
        code(content(&with(Some("text/plain")), b"{}")).unwrap(),
        (400, "Invalid subagent depth request".into())
    );
    assert_eq!(
        code(content(&with(Some("application/xml")), b"<a/>")).unwrap(),
        (415, "FST_ERR_CTP_INVALID_MEDIA_TYPE".into())
    );
    assert_eq!(code(content(&with(None), b"{}")).unwrap().0, 415);
    assert_eq!(code(content(&with(None), b"")).unwrap().0, 400);
}

#[test]
fn capability_follows_the_openapi_contract() {
    let schema = |v: Value| json!({"components":{"schemas":{"Config.InfoEncoded":{"properties":{"experimental":{"properties":{"subagent_depth":v}}}}}}});
    assert_eq!(
        capability(&schema(json!({"type":"integer","minimum":0,"maximum":9007199254740991u64}))),
        Some((Some(MAX_SAFE), None))
    );
    assert_eq!(capability(&schema(json!({"type":"integer","minimum":0,"default":2}))), Some((None, Some(2.0))));
    for bad in [
        json!({"type":"number","minimum":0}),
        json!({"type":"integer","minimum":1}),
        json!({"type":"integer","minimum":0,"maximum":-1}),
        json!({"type":"integer","minimum":0,"maximum":2,"default":3}),
        json!({"type":"integer","minimum":0,"maximum":null}),
        json!(null),
    ] {
        assert_eq!(capability(&schema(bad.clone())), None, "{bad}");
    }
    assert_eq!(capability(&json!({})), None);
}

#[test]
fn paths_follow_node() {
    let w = Style::Win32;
    assert_eq!(w.join("C:\\a\\", ".opencode\\opencode.json"), "C:\\a\\.opencode\\opencode.json");
    assert_eq!(w.dirname("C:\\a\\b"), "C:\\a");
    assert_eq!(w.dirname("C:\\a"), "C:\\");
    assert_eq!(w.basename("C:\\a\\.opencode\\"), ".opencode");
    assert_eq!(w.relative("C:\\A\\b", "c:\\a\\B\\c"), "c");
    assert_eq!(w.relative("C:\\a\\b", "C:\\a"), "..");
    assert_eq!(w.relative("C:\\a", "D:\\a"), "D:\\a");
    assert!(w.contains("C:\\a", "C:\\a\\b") && !w.contains("C:\\a\\b", "C:\\a"));
    assert!(w.same("C:\\A\\", "c:\\a") && !w.valid_absolute("a\\b"));
    let p = Style::Posix;
    assert_eq!(p.join("/a/", ".opencode/opencode.json"), "/a/.opencode/opencode.json");
    assert_eq!(p.relative("/a/b", "/a/c"), "../c");
    assert!(!p.same("/A", "/a"));
}

#[test]
fn audit_prefs_depth_replacement_cannot_publish_an_unreadable_file() {
    let dir = crate::shared::test_dir("depth-size");
    let path = dir.join("opencode.jsonc");
    let file = path.to_str().unwrap();
    let original = format!("{{}}\n// {}\n", "x".repeat(4 * 1024 * 1024 - 10));
    std::fs::write(&path, &original).unwrap();
    let d = fs::load(file).unwrap();
    let text = doc::edit_setting(&d, &["experimental", "subagent_depth"], Some(J::Num(3.0))).unwrap();
    let result = fs::replace(&d, &text);
    let readable = fs::load(file).is_ok();
    let unchanged = std::fs::read_to_string(&path).unwrap() == original;
    std::fs::remove_dir_all(dir).unwrap();
    assert!(readable && (result.is_ok() || unchanged), "a depth change made the configuration unreadable");
}

#[test]
fn host_replacement_is_atomic_and_fenced() {
    let dir = crate::shared::test_dir("depth-fs").to_string_lossy().into_owned();
    let file = Style::host().join(&dir, &Style::host().join(".opencode", "opencode.jsonc"));
    let (write, exists) = fs::inspect(&file).unwrap();
    assert_eq!((write.as_str(), exists), (file.as_str(), false));
    let absent = fs::load(&file).unwrap();
    assert_eq!((absent.exists, absent.mode, string(&absent.text)), (false, 0o600, "{}\n".into()));
    let unconfirmed = fs::prepare(&absent, &utf16("{\"only\":\"staged\"}\n")).unwrap();
    assert!(!std::path::Path::new(&file).exists());
    drop(unconfirmed);
    assert!(!std::path::Path::new(&file).exists());
    fs::replace(&absent, &utf16("{\n  \"a\": 1\n}\n")).unwrap();
    let present = fs::load(&file).unwrap();
    assert!(present.exists && string(&present.text) == "{\n  \"a\": 1\n}\n");
    // A stale document (changed on disk after reading) is refused without writing.
    let staged = fs::prepare(&present, &utf16("{}\n")).unwrap();
    std::fs::write(&file, "{ \"b\": 2 }\n").unwrap();
    assert!(staged.commit().is_err());
    assert_eq!(
        fs::replace(&present, &utf16("{}\n")),
        Err(DocError::Conflict("OpenCode configuration changed during the update"))
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "{ \"b\": 2 }\n");
    // A held lock (another writer) is a conflict after the bounded wait; the source stays.
    let fresh = fs::load(&file).unwrap();
    std::fs::create_dir(format!("{file}.codenomad-plugin-controls.lock")).unwrap();
    assert_eq!(
        fs::replace(&fresh, &utf16("{}\n")),
        Err(DocError::Conflict("OpenCode configuration is being updated by another process"))
    );
    std::fs::remove_dir_all(format!("{file}.codenomad-plugin-controls.lock")).unwrap();
    // BOM and the original bytes survive a parse; malformed and duplicate plugins are refused.
    std::fs::write(&file, b"\xef\xbb\xbf{ \"m\": 1 }").unwrap();
    let bom = fs::load(&file).unwrap();
    assert!(bom.bom && string(&bom.text) == "{ \"m\": 1 }");
    fs::replace(&bom, &doc::full(&bom)).unwrap();
    assert_eq!(std::fs::read(&file).unwrap(), b"\xef\xbb\xbf{ \"m\": 1 }");
    std::fs::write(&file, "{ \"m\": ").unwrap();
    assert_eq!(fs::load(&file).err(), Some(DocError::Invalid("OpenCode configuration is malformed")));
    std::fs::write(&file, "{ \"plugins\": [], \"plugins\": [] }").unwrap();
    assert_eq!(fs::load(&file).err(), Some(DocError::Invalid("OpenCode configuration has duplicate plugins keys")));
    let leftovers: Vec<_> = std::fs::read_dir(Style::host().dirname(&file))
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name())
        .collect();
    assert_eq!(leftovers.len(), 1, "{leftovers:?}");
    // Both JSON and JSONC in one layer are refused in strict mode.
    std::fs::write(Style::host().join(&dir, "opencode.json"), "{}").unwrap();
    std::fs::write(Style::host().join(&dir, "opencode.jsonc"), "{}").unwrap();
    let entries = vec![json!({"type":"directory","path": dir})];
    let refused = resolve_targets(Style::host(), &Style::host().join(&dir, "g"), &dir, &entries, true).unwrap_err();
    assert_eq!(refused, fail(Status::CONFLICT, "OpenCode configuration changed: JSON and JSONC coexist in one layer"));
    let targets = resolve_targets(Style::host(), &Style::host().join(&dir, "g"), &dir, &entries, false).unwrap();
    assert!(targets.len() == 2 && targets[1].io.ends_with("opencode.jsonc") && targets[1].exists);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn global_location_exposes_nested_opencode_when_present() {
    let dir = crate::shared::test_dir("depth-global-nested").to_string_lossy().into_owned();
    std::fs::write(Style::host().join(&dir, "opencode.json"), "{}").unwrap();
    let absent = resolve_targets(Style::host(), &dir, &dir, &[], false).unwrap();
    assert_eq!(absent.len(), 1);
    assert!(!absent[0].project);
    let nested_dir = Style::host().join(&dir, ".opencode");
    std::fs::create_dir_all(&nested_dir).unwrap();
    std::fs::write(Style::host().join(&nested_dir, "opencode.jsonc"), "{}").unwrap();
    let present = resolve_targets(Style::host(), &dir, &dir, &[], false).unwrap();
    assert_eq!(present.len(), 2);
    assert!(!present[0].project && present[0].io.ends_with("opencode.json"));
    assert!(present[1].project && present[1].exists && present[1].io.ends_with("opencode.jsonc"));
    let _ = std::fs::remove_dir_all(&dir);
}
