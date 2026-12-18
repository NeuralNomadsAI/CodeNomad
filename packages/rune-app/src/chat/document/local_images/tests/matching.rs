use super::*;

fn candidate(paths: &[&str], tag: &str) -> Candidate {
    Candidate {
        paths: paths.iter().filter_map(|s| KnownPath::new(s)).collect(),
        source: PictureSource::Inline(tag.into()),
        mime: "image/png".into(),
        call: None,
        origin: 0,
    }
}

#[test]
fn local_image_path_matches_solid_rules() {
    assert_eq!(
        local_image_path("C:/Users/me/image.png").as_deref(),
        Some("C:/Users/me/image.png")
    );
    assert_eq!(
        local_image_path(r"C:\Users\me\image.png").as_deref(),
        Some("C:/Users/me/image.png")
    );
    assert_eq!(
        local_image_path("file:///C:/Users/me/My%20image.png").as_deref(),
        Some("C:/Users/me/My image.png")
    );
    assert_eq!(
        local_image_path("file:///C:/Users/me/a%23b.png").as_deref(),
        Some("C:/Users/me/a#b.png")
    );
    assert_eq!(
        local_image_path("file://localhost/C:/x.png").as_deref(),
        Some("C:/x.png")
    );
    assert_eq!(
        local_image_path("file://server/share/x.png").as_deref(),
        Some("//server/share/x.png")
    );
    assert_eq!(
        local_image_path(r"\\server\share\x.png").as_deref(),
        Some("//server/share/x.png")
    );
    assert_eq!(
        local_image_path("file:///tmp/out.png").as_deref(),
        Some("/tmp/out.png")
    );
    assert_eq!(
        local_image_path("/tmp/opencode/images/x.png").as_deref(),
        Some("/tmp/opencode/images/x.png")
    );
    assert_eq!(
        local_image_path("./assets/logo.png").as_deref(),
        Some("./assets/logo.png")
    );
    assert_eq!(
        local_image_path("file:///C|/out.png").as_deref(),
        Some("C:/out.png")
    );
    assert_eq!(
        local_image_path("file:///A:chart.png").as_deref(),
        Some("/A:chart.png")
    );
    assert_eq!(local_image_path("file://server:123/share/out.png"), None);
    assert_eq!(local_image_path("file:///tmp/a/../out.png"), None);
    assert_eq!(local_image_path("file:///tmp/%2e%2e/out%ZZ.png"), None);
    assert_eq!(local_image_path("file:///tmp/.%2E/out.png"), None);
    assert_eq!(local_image_path("file:///tmp/%2e\t%2e/out.png"), None);
    assert_eq!(local_image_path("file:///tmp/..\n/out.png"), None);
    assert_eq!(
        local_image_path("file:///tmp/chart.png/sub/..\u{0001}"),
        None
    );
    assert_eq!(
        local_image_path("\u{0001}file:///tmp/chart.png/sub/.."),
        None
    );
    assert_eq!(
        local_image_path("fi\tle:///tmp/chart.png").as_deref(),
        Some("/tmp/chart.png")
    );
    assert!(is_file_url("fi\tle:///tmp/chart.png"));
    assert_eq!(local_image_path("fi\tle:///tmp/a/../chart.png"), None);
    assert_eq!(local_image_path("ft\tp:chart.png"), None);
    assert_eq!(
        local_image_path("/tmp/chart.png\u{00A0}").as_deref(),
        Some("/tmp/chart.png\u{00A0}")
    );
    for rejected in [
        "",
        "   ",
        "//cdn.example.com/a.png",
        "https://example.com/a.png",
        "HTTP://example.com/a.png",
        "data:image/png;base64,abc",
        "blob:https://example.com/123",
        "mailto:user@example.com",
        "#section",
        "javascript:alert(1)",
        "ftp://example.com/a.png",
    ] {
        assert_eq!(local_image_path(rejected), None, "{rejected}");
    }
    assert!(is_file_url("FILE:///tmp/a.png"));
    assert!(!is_file_url("C:/tmp/a.png"));
}

#[test]
fn match_local_image_handles_windows_case_relative_suffix_ambiguity_and_percent_decoding() {
    let items = vec![
        candidate(&[r"C:\Work\Out\Chart.PNG"], "newest-win"),
        candidate(&[r"C:\Work\Out\chart.png"], "older-win"),
        candidate(&[r"\\Server\Share\Spec.PNG"], "unc"),
        candidate(&["/tmp/a/dup.png"], "dup-a"),
        candidate(&["/tmp/b/dup.png"], "dup-b"),
        candidate(&["/tmp/only/Unique.png"], "posix"),
    ];
    // Windows case-insensitivity and newest-first precedence on re-read.
    assert_eq!(
        match_local_image(&items, "c:/work/out/chart.png", true).map(|c| &c.source),
        Some(&PictureSource::Inline("newest-win".into()))
    );
    // UNC case-insensitivity and relative suffix.
    assert_eq!(
        match_local_image(&items, "//server/share/spec.png", true).map(|c| &c.source),
        Some(&PictureSource::Inline("unc".into()))
    );
    assert_eq!(
        match_local_image(&items, "./out/chart.png", true).map(|c| &c.source),
        Some(&PictureSource::Inline("newest-win".into()))
    );
    // POSIX path stays case-sensitive and preserves literal backslashes.
    assert_eq!(
        match_local_image(&items, "/tmp/only/unique.png", true),
        None
    );
    assert_eq!(
        match_local_image(&items, "only/Unique.png", true).map(|c| &c.source),
        Some(&PictureSource::Inline("posix".into()))
    );
    let posix_backslash = vec![
        candidate(&[r"a\b.png", r"/tmp/a\b.png"], "literal-backslash"),
        candidate(&["/tmp/a/b.png"], "nested-slash"),
    ];
    assert_eq!(
        match_local_image(&posix_backslash, "/tmp/a/b.png", true).map(|c| &c.source),
        Some(&PictureSource::Inline("nested-slash".into()))
    );
    assert_eq!(
        match_local_image(&posix_backslash, r"/tmp/a\b.png", true).map(|c| &c.source),
        Some(&PictureSource::Inline("literal-backslash".into()))
    );
    assert_eq!(
        match_local_image(&posix_backslash, "a/b.png", true).map(|c| &c.source),
        Some(&PictureSource::Inline("nested-slash".into()))
    );
    assert_eq!(
        match_local_image(&posix_backslash, "./a%5Cb.png", true).map(|c| &c.source),
        Some(&PictureSource::Inline("literal-backslash".into()))
    );
    let only_nested_slash = vec![candidate(&["/tmp/a/b.png"], "nested-slash")];
    assert_eq!(
        match_local_image(&only_nested_slash, "./a%5Cb.png", true),
        None
    );
    // Relative Windows paths with backslashes still match Windows candidates, while parent
    // traversal with backslashes is rejected.
    let win_rel = vec![candidate(&[r"C:\Work\Sub\Spec.PNG"], "win-spec")];
    assert_eq!(
        match_local_image(&win_rel, r".\sub\spec.png", true).map(|c| &c.source),
        Some(&PictureSource::Inline("win-spec".into()))
    );
    assert_eq!(match_local_image(&win_rel, r"..\Spec.PNG", true), None);
    assert_eq!(match_local_image(&win_rel, r"\Sub\Spec.PNG", true), None);
    // Ambiguous relative suffix returns None; explicit path still resolves.
    assert_eq!(match_local_image(&items, "dup.png", true), None);
    assert_eq!(match_local_image(&items, "./dup.png", true), None);
    assert_eq!(
        match_local_image(&items, "/tmp/a/dup.png", true).map(|c| &c.source),
        Some(&PictureSource::Inline("dup-a".into()))
    );
    // Parent traversal is never matched via exact or suffix matching.
    assert_eq!(match_local_image(&items, "../only/Unique.png", true), None);
    let traversal = vec![candidate(&["../x.png"], "bad")];
    assert_eq!(match_local_image(&traversal, "../x.png", true), None);

    // Ambiguity must stop matching and never fall through to percent-decoding.
    let ambiguous_encoded = vec![
        candidate(&["/a/x%20y.png"], "a"),
        candidate(&["/b/x%20y.png"], "b"),
        candidate(&["/c/x y.png"], "c"),
    ];
    assert_eq!(
        match_local_image(&ambiguous_encoded, "x%20y.png", true),
        None
    );

    // Distinct full paths that also expose the same short attachment name must stay ambiguous
    // for the short name while resolving cleanly for an unambiguous suffix or exact path.
    let shared_short_name = vec![
        candidate(&["chart.png", "/b/chart.png"], "b-newest"),
        candidate(&["chart.png", "/a/chart.png"], "a-older"),
    ];
    assert_eq!(
        match_local_image(&shared_short_name, "chart.png", true),
        None
    );
    assert_eq!(
        match_local_image(&shared_short_name, "./chart.png", true),
        None
    );
    assert_eq!(
        match_local_image(&shared_short_name, "a/chart.png", true).map(|c| &c.source),
        Some(&PictureSource::Inline("a-older".into()))
    );
    assert_eq!(
        match_local_image(&shared_short_name, "/b/chart.png", true).map(|c| &c.source),
        Some(&PictureSource::Inline("b-newest".into()))
    );

    // Re-reading the same path with its short name resolves to the newest candidate, including
    // redundant `.` segments such as `/tmp/./chart.png` vs `/tmp/chart.png`.
    let reread_same_path = vec![
        candidate(&["chart.png", r"C:\Work\A\Chart.PNG"], "win-new"),
        candidate(&["chart.png", r"C:\Work\.\A\chart.png"], "win-old"),
    ];
    assert_eq!(
        match_local_image(&reread_same_path, "chart.png", true).map(|c| &c.source),
        Some(&PictureSource::Inline("win-new".into()))
    );
    let posix_dot_reread = vec![
        candidate(&["chart.png", "/tmp/./chart.png"], "posix-new"),
        candidate(&["chart.png", "/tmp/chart.png"], "posix-old"),
    ];
    assert_eq!(
        match_local_image(&posix_dot_reread, "chart.png", true).map(|c| &c.source),
        Some(&PictureSource::Inline("posix-new".into()))
    );

    // A newer unavailable read (e.g. over media budget) must shadow older pixels of the same file
    // and still participate in ambiguity checks for shared suffixes.
    let shadowed_by_unavailable = vec![
        Candidate {
            paths: vec![KnownPath::new("/tmp/chart.png").unwrap()],
            source: PictureSource::Unavailable,
            mime: "image/png".into(),
            call: Some(2),
            origin: 2,
        },
        candidate(&["/tmp/chart.png"], "stale-old"),
    ];
    assert_eq!(
        match_local_image(&shadowed_by_unavailable, "/tmp/chart.png", true),
        None
    );
    assert_eq!(
        match_local_image(&shadowed_by_unavailable, "chart.png", true),
        None
    );
    let ambiguous_with_unavailable = vec![
        Candidate {
            paths: vec![KnownPath::new("/b/chart.png").unwrap()],
            source: PictureSource::Unavailable,
            mime: "image/png".into(),
            call: Some(2),
            origin: 2,
        },
        candidate(&["/a/chart.png"], "other-file"),
    ];
    assert_eq!(
        match_local_image(&ambiguous_with_unavailable, "chart.png", true),
        None
    );

    // Two distinct tool calls each returning an unqualified short name (`chart.png`, no full path)
    // cannot prove they refer to the same file and must stay ambiguous.
    let unqualified_two_calls = vec![
        Candidate {
            paths: vec![KnownPath::new("chart.png").unwrap()],
            source: PictureSource::Inline("call-2".into()),
            mime: "image/png".into(),
            call: Some(2),
            origin: 2,
        },
        Candidate {
            paths: vec![KnownPath::new("chart.png").unwrap()],
            source: PictureSource::Inline("call-1".into()),
            mime: "image/png".into(),
            call: Some(1),
            origin: 1,
        },
    ];
    assert_eq!(
        match_local_image(&unqualified_two_calls, "chart.png", true),
        None
    );
    assert_eq!(filename_label_for(r"./out\chart.png", true), "chart.png");
    assert_eq!(
        filename_label_for(r"./out\chart.png", false),
        r"out\chart.png"
    );
    assert_eq!(filename_label_for(r"/tmp/a\b.png", true), r"a\b.png");

    // Two distinct images with the same name returned by a single tool call must be ambiguous,
    // even when an older tool call returned a single image with that name.
    let older_single = history::decode_message(&json!({
        "id":"m-single","type":"assistant","time":{"completed":1},
        "content":[{
            "type":"tool","id":"call-single","name":"mcp",
            "state":{
                "status":"completed",
                "content":[{"type":"file","name":"chart.png","mime":"image/png","uri":format!("data:image/png;base64,{PNG_A}")}]
            }
        }]
    }))
    .unwrap();
    let same_call_dups = history::decode_message(&json!({
        "id":"m-dups","type":"assistant","time":{"completed":2},
        "content":[{
            "type":"tool","id":"call-dups","name":"mcp",
            "state":{
                "status":"completed",
                "content":[
                    {"type":"file","name":"chart.png","mime":"image/png","uri":format!("data:image/png;base64,{PNG_A}")},
                    {"type":"file","name":"chart.png","mime":"image/png","uri":format!("data:image/png;base64,{PNG_B}")},
                    {"type":"file","name":"/tmp/same-abs.png","mime":"image/png","uri":format!("data:image/png;base64,{PNG_A}")},
                    {"type":"file","name":"/tmp/same-abs.png","mime":"image/png","uri":format!("data:image/png;base64,{PNG_B}")}
                ]
            }
        }]
    }))
    .unwrap();
    let dup_candidates = session_candidates(&[older_single.into(), same_call_dups.into()]);
    assert_eq!(match_local_image(&dup_candidates, "chart.png", true), None);
    assert_eq!(
        match_local_image(&dup_candidates, "/tmp/same-abs.png", true),
        None
    );

    // A lifted remote image in a task prompt stays visible for hidden-input probing
    // (`bounded_prose_matches_for`) without claiming the active highlight away from subsequent
    // paintable prose (`bounded_prose_highlights_for`).
    let s = init();
    let terms = vec!["Plan".into()];
    let query = rune_theme_codenomad::timeline::search::Query {
        terms: &terms,
        ranked: false,
        active: true,
        claimed: None,
    };
    assert!(super::super::super::bounded_prose_matches_for(
        &s,
        "task-card",
        "task-card-task-prompt",
        "![Plan](https://example.test/plan.png)",
        4096,
        Conversation::Root,
        query,
    ));
    assert!(!super::super::super::bounded_prose_highlights_for(
        &s,
        "task-card",
        "task-card-task-prompt",
        "![Plan](https://example.test/plan.png)",
        4096,
        Conversation::Root,
        query,
    ));
    assert!(super::super::super::bounded_prose_highlights_for(
        &s,
        "task-card",
        "task-card-task-output",
        "Plan",
        4096,
        Conversation::None,
        query,
    ));
    let win_shared_short = vec![
        candidate(&["Chart.PNG", r"C:\Work\B\Chart.PNG"], "win-b"),
        candidate(&["chart.png", r"C:\Work\A\chart.png"], "win-a"),
    ];
    assert_eq!(
        match_local_image(&win_shared_short, "chart.png", true),
        None
    );
    assert_eq!(
        match_local_image(&win_shared_short, "Chart.PNG", true),
        None
    );

    // Plain paths try literal first, then percent-decoded fallback; file: URLs do not double-decode.
    let encoded = vec![
        candidate(&["C:/images/a b.png"], "space"),
        candidate(&["C:/images/a%20b.png"], "literal"),
    ];
    let plain = local_image_path("C:/images/a%20b.png").unwrap();
    assert_eq!(
        match_local_image(&encoded, &plain, true).map(|c| &c.source),
        Some(&PictureSource::Inline("literal".into()))
    );
    assert_eq!(
        match_local_image(&encoded[..1], &plain, true).map(|c| &c.source),
        Some(&PictureSource::Inline("space".into()))
    );
    let from_file_url = local_image_path("file:///C:/images/a%2520b.png").unwrap();
    assert_eq!(from_file_url, "C:/images/a%20b.png");
    assert_eq!(
        match_local_image(&encoded, &from_file_url, false).map(|c| &c.source),
        Some(&PictureSource::Inline("literal".into()))
    );
    assert_eq!(
        match_local_image(&encoded[..1], &from_file_url, false),
        None
    );
}

#[test]
fn session_candidates_only_reads_completed_tools_newest_first_and_scopes_input_path() {
    let older = history::decode_message(&json!({
        "id":"m1","type":"assistant","time":{"completed":1},
        "content":[
            {"id":"t1","type":"tool","name":"read","state":{
                "status":"completed",
                "input":{"filePath":"C:/work/plot.png"},
                "content":[{"type":"file","mime":"image/png","uri":format!("data:image/png;base64,{PNG_A}")}]
            }},
            {"id":"t2","type":"tool","name":"read","state":{
                "status":"running",
                "input":{"filePath":"C:/work/running.png"},
                "content":[{"type":"file","name":"running.png","mime":"image/png","uri":format!("data:image/png;base64,{PNG_B}")}]
            }},
            {"id":"t3","type":"tool","name":"mcp","state":{
                "status":"completed",
                "input":{"path":"C:/work/shared.png"},
                "content":[
                    {"type":"file","name":"first.png","mime":"image/png","uri":format!("data:image/png;base64,{PNG_A}")},
                    {"type":"file","name":"second.png","mime":"image/png","uri":format!("data:image/png;base64,{PNG_B}")}
                ]
            }}
        ]
    }))
    .unwrap();
    let newer = history::decode_message(&json!({
        "id":"m2","type":"assistant","time":{"completed":2},
        "content":[
            {"id":"t4","type":"tool","name":"read","state":{
                "status":"completed",
                "input":{"path":"C:/work/plot.png"},
                "content":[{"type":"file","mime":"image/png","uri":format!("data:image/png;base64,{PNG_B}")}]
            }}
        ]
    }))
    .unwrap();
    let candidates = session_candidates(&[older.into(), newer.into()]);
    // Latest completed tool wins for plot.png.
    assert_eq!(
        match_local_image(&candidates, "c:/work/plot.png", true).map(|c| &c.source),
        Some(&PictureSource::Inline(PNG_B.into()))
    );
    // Running tool is ignored.
    assert_eq!(
        match_local_image(&candidates, "C:/work/running.png", true),
        None
    );
    // Multi-image tool does not bind input.path, only each image's own name.
    assert_eq!(
        match_local_image(&candidates, "C:/work/shared.png", true),
        None
    );
    assert_eq!(
        match_local_image(&candidates, "first.png", true).map(|c| &c.source),
        Some(&PictureSource::Inline(PNG_A.into()))
    );
    assert_eq!(
        match_local_image(&candidates, "second.png", true).map(|c| &c.source),
        Some(&PictureSource::Inline(PNG_B.into()))
    );
}

#[test]
fn converting_tool_output_with_different_name_does_not_shadow_input_file_and_refused_file_url_keeps_fallback()
 {
    let read_source = history::decode_message(&json!({
        "id": "m1", "type": "assistant", "time": {"completed": 1},
        "content": [{
            "type": "tool", "id": "call-read", "name": "read",
            "state": {
                "status": "completed",
                "input": {"filePath": "/tmp/source.png"},
                "content": [{"type": "file", "name": "source.png", "mime": "image/png", "uri": format!("data:image/png;base64,{PNG_A}")}]
            }
        }]
    }))
    .unwrap();
    let convert_tool = history::decode_message(&json!({
        "id": "m2", "type": "assistant", "time": {"completed": 2},
        "content": [{
            "type": "tool", "id": "call-convert", "name": "convert",
            "state": {
                "status": "completed",
                "input": {"filePath": "/tmp/source.png"},
                "content": [{"type": "file", "name": "/tmp/resultat.png", "mime": "image/png", "uri": format!("data:image/png;base64,{PNG_B}")}]
            }
        }]
    }))
    .unwrap();
    let convert_short = history::decode_message(&json!({
        "id": "m3", "type": "assistant", "time": {"completed": 3},
        "content": [{
            "type": "tool", "id": "call-convert-short", "name": "convert",
            "state": {
                "status": "completed",
                "input": {"filePath": "/tmp/source.png"},
                "content": [{"type": "file", "name": "other.png", "mime": "image/png", "uri": format!("data:image/png;base64,{PNG_B}")}]
            }
        }]
    }))
    .unwrap();
    let convert_unnamed = history::decode_message(&json!({
        "id": "m4", "type": "assistant", "time": {"completed": 4},
        "content": [{
            "type": "tool", "id": "call-convert-unnamed", "name": "convert",
            "state": {
                "status": "completed",
                "input": {"filePath": "/tmp/source.png"},
                "content": [{"type": "file", "mime": "image/png", "uri": format!("data:image/png;base64,{PNG_B}")}]
            }
        }]
    }))
    .unwrap();
    let convert_same_basename = history::decode_message(&json!({
        "id": "m5", "type": "assistant", "time": {"completed": 5},
        "content": [{
            "type": "tool", "id": "call-convert-basename", "name": "convert",
            "state": {
                "status": "completed",
                "input": {"filePath": "/tmp/source.png"},
                "content": [{"type": "file", "name": "source.png", "mime": "image/png", "uri": format!("data:image/png;base64,{PNG_B}")}]
            }
        }]
    }))
    .unwrap();
    if let Part::Tool(tool) = &convert_same_basename.parts[0] {
        let shadow_paths = tool_image_paths(tool);
        assert_eq!(shadow_paths.len(), 1);
        assert_eq!(
            shadow_paths[0].iter().map(Box::as_ref).collect::<Vec<_>>(),
            vec!["source.png"],
            "a non-read tool returning a short basename must not record its input filePath as a shadow"
        );
    } else {
        panic!("expected tool part");
    }
    let candidates = session_candidates(&[
        read_source.into(),
        convert_tool.into(),
        convert_short.into(),
        convert_unnamed.into(),
        convert_same_basename.into(),
    ]);
    assert_eq!(
        match_local_image(&candidates, "/tmp/source.png", true).map(|c| &c.source),
        Some(&PictureSource::Inline(PNG_A.into())),
        "a non-read tool outputting an unnamed, differently named, or same-basename image must not index it under its input filePath"
    );
    assert_eq!(
        match_local_image(&candidates, "/tmp/resultat.png", true).map(|c| &c.source),
        Some(&PictureSource::Inline(PNG_B.into()))
    );
    assert_eq!(
        match_local_image(&candidates, "other.png", true).map(|c| &c.source),
        Some(&PictureSource::Inline(PNG_B.into()))
    );

    // Refused `file:` URLs (e.g. parent traversal) still keep a readable filename fallback label.
    let state = init();
    let plan = Plan::empty(state.transcript_display.tool_clock.current_clip());
    assert_eq!(
        plan.fallback_label()("file:///tmp/projet/../chart.png", true).as_deref(),
        Some("chart.png")
    );
}
