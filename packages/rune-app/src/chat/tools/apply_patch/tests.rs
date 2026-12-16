use super::{file_change_in, file_copy_text_in};
use rune::{Env, Runtime};
use serde_json::json;

#[test]
fn audit_chat_hidden_diagnostics_do_not_add_unmodified_files_to_patch() {
    let mut s = crate::init();
    crate::settings::fixture_transcript(&mut s, json!({"diagnosticsExpansion":"hidden"}));
    let row = crate::history::decode_message(&json!({
        "id":"change","type":"assistant","time":{"completed":1},"content":[{
            "type":"tool","name":"apply_patch","id":"patch","state":{"status":"completed",
            "metadata":{"files":[{"file":"changed.rs","status":"modified"}],
                        "diagnostics":{"unrelated.rs":[{"message":"unused import"}]}}}
        }]
    }))
    .unwrap();
    s.messages.push(row.into());
    let mut rt = Runtime::new(
        s,
        |s, _| {
            let crate::content::Part::Tool(tool) = &s.messages[0].parts[0] else {
                panic!("missing patch")
            };
            super::view(s, "change", "patch", tool, None).unwrap()
        },
        (960.0, 720.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("changed.rs"));
    assert!(!tree.contains("unrelated.rs"), "{tree}");
}

#[test]
fn file_order_shared_diff_and_raw_copy_survive_a_multi_file_patch() {
    let good = "@@ -1 +1 @@\n-old\n+new";
    let raw = "@@ -1,2 +1,2 @@\n-outside\n+raw fallback";
    let row = crate::history::decode_message(&json!({
        "type":"assistant", "id":"change", "time":{"completed":1},
        "content":[{"type":"tool", "name":"apply_patch", "id":"patch", "state":{
            "status":"completed",
            "metadata":{"files":[
                {"relativePath":"src/first.rs", "diff":good},
                {"relativePath":"src/second.rs", "patch":raw},
            ]}
        }}],
    }))
    .unwrap();
    let mut s = crate::init();
    s.phase = crate::Phase::Ready;
    s.messages.push(row.into());
    crate::settings::fixture_transcript(
        &mut s,
        json!({
            "toolCallExpansionDefaults":{"tools":{"other":"expanded"}},
        }),
    );
    let mut rt = Runtime::new(
        s,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (1000.0, 900.0),
        Env::new(false, 1.0),
    );
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    for _ in 0..20 {
        rt.frame(0.02);
    }
    let prefix = "tool-change:5:patch";
    assert!(rt.find(&format!("{prefix}-patch-0-mode")).is_some());
    assert!(rt.find(&format!("{prefix}-patch-1-mode")).is_none());
    let first = rt.find(&format!("{prefix}-patch-0-copy-patch")).unwrap();
    let second = rt.find(&format!("{prefix}-patch-1-copy-patch")).unwrap();
    assert!(first.1 < second.1);
    let all = rt.find(&format!("copy-{prefix}-output")).unwrap();
    let joined = format!("{good}\n{raw}");
    for ((x, y), expected) in [(first, good), (second, raw), (all, joined.as_str())] {
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        assert_eq!(clipboard.text().unwrap().as_str(), expected);
    }
}

#[test]
fn native_file_summaries_include_diff_less_changes_and_open_the_destination() {
    let row = crate::history::decode_message(&json!({
        "id":"change","type":"assistant","time":{"completed":1},
        "content":[{"type":"tool","name":"apply_patch","id":"patch","state":{
            "status":"completed","metadata":{"files":[
                {"relativePath":"new.rs","status":"added"},
                {"relativePath":"gone.rs","status":"deleted"},
                {"relativePath":"next #1.rs","status":"renamed","oldPath":"old.rs"}
            ]}
        }}]
    }))
    .unwrap();
    let mut s = crate::init();
    s.phase = crate::Phase::Ready;
    s.messages.push(row.into());
    let mut backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:1").unwrap();
    backend.workspace = "owned".into();
    backend.session = "session".into();
    backend.session_directory = Some("/project".into());
    s.files = Some(crate::files::Ui::new(
        backend.clone(),
        "/other".into(),
        s.reads.clone(),
        s.wake.clone(),
    ));
    crate::git::connected_placed(&mut s, &backend, "root");
    crate::settings::fixture_transcript(
        &mut s,
        json!({"toolCallExpansionDefaults":{"tools":{"other":"expanded"}}}),
    );
    let mut rt = Runtime::new(
        s,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (1000.0, 900.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.02);
    let tree = rt.accessibility_json().to_string();
    assert!(
        tree.contains("Added · new.rs")
            && tree.contains("Deleted · gone.rs")
            && tree.contains("Renamed · old.rs → next #1.rs")
    );
    let (x, y) = rt.find("tool-change:5:patch-patch-2-file").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    let files = rt.state.files.as_ref().unwrap();
    let target = files.reader.target().unwrap();
    assert_eq!(
        (target.directory.as_str(), target.path.as_str()),
        ("/project", "next #1.rs")
    );
    assert_eq!(files.tree.directory(), "/other");
}

#[test]
fn multi_file_copy_preserves_operations_and_inline_diagnostics_include_unmodified_files() {
    let rename_patch = "--- src/example.ts\n+++ right/shared.ts\n@@ -1 +1 @@\n-old\n+new\n";
    let mod_patch = "--- left/shared.ts\n+++ left/shared.ts\n@@ -1 +1 @@\n-a\n+b\n";
    let row = crate::history::decode_message(&json!({
        "id":"change","type":"assistant","time":{"completed":1},
        "content":[{"type":"tool","name":"apply_patch","id":"patch","state":{
            "status":"completed",
            "metadata":{
                "files":[
                    {"file":"right/shared.ts","patch":rename_patch,"status":"modified"},
                    {"file":"left/shared.ts","patch":mod_patch,"status":"modified"}
                ],
                "diagnostics":{
                    "src/unmodified.ts":[{"severity":1,"message":"unused import","range":{"start":{"line":4,"character":2}}}]
                }
            }
        }}]
    }))
    .unwrap();
    let mut s = crate::init();
    s.phase = crate::Phase::Ready;
    s.messages.push(row.into());
    crate::settings::fixture_transcript(
        &mut s,
        json!({"toolCallExpansionDefaults":{"tools":{"other":"expanded"}}}),
    );
    let mut rt = Runtime::new(
        s,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (1000.0, 900.0),
        Env::new(false, 1.0),
    );
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    for _ in 0..10 {
        rt.frame(0.02);
    }
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("src/unmodified.ts") && tree.contains("unused import"));
    let (x, y) = rt.find("copy-tool-change:5:patch-output").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    assert_eq!(
        clipboard.text().unwrap().as_str(),
        format!(
            "R src/example.ts → right/shared.ts\n{rename_patch}\nM left/shared.ts\n{mod_patch}"
        )
        .as_str()
    );
}

#[test]
fn multi_file_patch_cards_show_diff_stats_and_toggle_individually() {
    let first_diff = "@@ -1,1 +1,2 @@\n-old\n+new\n+extra\n";
    let second_diff = "@@ -1,2 +1,1 @@\n-removed\n-gone\n+kept\n";
    let row = crate::history::decode_message(&json!({
        "type":"assistant", "id":"multi", "time":{"completed":1},
        "content":[{"type":"tool", "name":"apply_patch", "id":"p1", "state":{
            "status":"completed",
            "metadata":{"files":[
                {"relativePath":"src/a.rs", "diff":first_diff, "status":"modified"},
                {"relativePath":"src/b.rs", "diff":second_diff, "status":"modified"},
            ]}
        }}],
    }))
    .unwrap();
    let mut s = crate::init();
    s.phase = crate::Phase::Ready;
    s.messages.push(row.into());
    crate::settings::fixture_transcript(
        &mut s,
        json!({"toolCallExpansionDefaults":{"tools":{"other":"expanded"}}}),
    );
    let mut rt = Runtime::new(
        s,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (1000.0, 900.0),
        Env::new(false, 1.0),
    );
    for _ in 0..10 {
        rt.frame(0.02);
    }
    let tree = rt.accessibility_json().to_string();
    assert!(
        tree.contains("+2") && tree.contains("-1"),
        "first file stats missing: {tree}"
    );
    assert!(
        tree.contains("+1") && tree.contains("-2"),
        "second file stats missing: {tree}"
    );

    let prefix = "tool-multi:2:p1";
    assert!(rt.find(&format!("{prefix}-patch-0-mode")).is_some());
    assert!(rt.find(&format!("{prefix}-patch-1-mode")).is_some());
    let (tx, ty) = rt.find(&format!("toggle-{prefix}-patch-0")).unwrap();
    rt.pointer_down(tx, ty);
    rt.pointer_up(tx, ty);
    rt.frame(0.02);
    assert!(
        rt.find(&format!("{prefix}-patch-0-mode")).is_none(),
        "collapsing first file must hide its diff body"
    );
    assert!(
        rt.find(&format!("{prefix}-patch-1-mode")).is_some(),
        "second file must stay expanded"
    );
}

#[test]
fn multi_file_patch_tool_renders_title_operations_diffs_links_and_copy() {
    let added = "--- new.txt\n+++ new.txt\n";
    let deleted = "--- old.txt\n+++ old.txt\n";
    let rename = "--- old/previous.ts\n+++ right/shared.ts\n@@ -1,1 +1,1 @@\n-renamedBefore\n+renamedAfter\n";
    let modified = "--- left/shared.ts\n+++ left/shared.ts\n@@ -1,1 +1,1 @@\n-modifiedBefore\n+modifiedAfter\n";
    let case_rename = "--- src/foo.ts\n+++ src/Foo.ts\n";
    let row = crate::history::decode_message(&json!({
        "type":"assistant", "id":"pmsg", "time":{"completed":1},
        "content":[{"type":"tool", "name":"patch", "id":"pcall", "state":{
            "status":"completed",
            "input":{},
            "metadata":{"files":[
                {"file":"new.txt", "patch":added, "status":"added"},
                {"file":"old.txt", "patch":deleted, "status":"deleted"},
                {"file":"right/shared.ts", "patch":rename, "status":"modified"},
                {"file":"left/shared.ts", "patch":modified, "status":"modified"},
                {"file":"src/Foo.ts", "patch":case_rename, "status":"renamed"},
            ]},
            "content":[{"type":"text", "text":"Success. Updated the following files:\nA new.txt\nD old.txt\nM right/shared.ts\nM left/shared.ts\nM src/Foo.ts"}]
        }}]
    }))
    .unwrap();
    let mut s = crate::init();
    s.phase = crate::Phase::Ready;
    s.messages.push(row.into());
    let mut backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:1").unwrap();
    backend.workspace = "owned".into();
    backend.session = "session".into();
    backend.session_directory = Some("/project".into());
    s.files = Some(crate::files::Ui::new(
        backend.clone(),
        "/other".into(),
        s.reads.clone(),
        s.wake.clone(),
    ));
    crate::git::connected_placed(&mut s, &backend, "root");
    crate::settings::fixture_transcript(
        &mut s,
        json!({"toolCallExpansionDefaults":{"tools":{"patch":"expanded"}}}),
    );
    let mut rt = Runtime::new(
        s,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (1000.0, 1400.0),
        Env::new(false, 1.0),
    );
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    for _ in 0..20 {
        rt.frame(0.02);
    }

    let tree = rt.accessibility_json().to_string();
    assert!(
        tree.contains("patch (5 files)"),
        "missing file count title: {tree}"
    );
    for expected in [
        "Added · new.txt",
        "Deleted · old.txt",
        "Renamed · old/previous.ts → right/shared.ts",
        "Modified · left/shared.ts",
        "Renamed · src/foo.ts → src/Foo.ts",
        "renamedAfter",
        "modifiedAfter",
    ] {
        assert!(tree.contains(expected), "missing {expected:?} in: {tree}");
    }
    assert!(
        !tree.contains("Success. Updated the following files:"),
        "multi-file patch must hide raw summary when per-file cards render: {tree}"
    );
    assert!(
        !tree.contains("Diff · shared.ts"),
        "multi-file patch must not duplicate filename in diff toolbar: {tree}"
    );

    let prefix = "tool-pmsg:5:pcall";
    assert!(
        rt.find(&format!("{prefix}-patch-2-mode")).is_some(),
        "renamed file with hunks must render rich diff viewer"
    );
    assert!(
        rt.find(&format!("{prefix}-patch-3-mode")).is_some(),
        "modified file with hunks must render rich diff viewer"
    );

    let (all_x, all_y) = rt.find(&format!("copy-{prefix}-output")).unwrap();
    rt.pointer_down(all_x, all_y);
    rt.pointer_up(all_x, all_y);
    rt.frame(0.02);
    assert_eq!(
        clipboard.text().unwrap().as_str(),
        format!(
            "A new.txt\n{added}\nD old.txt\n{deleted}\nR old/previous.ts → right/shared.ts\n{rename}\nM left/shared.ts\n{modified}\nR src/foo.ts → src/Foo.ts\n{case_rename}"
        )
    );

    let (copy2_x, copy2_y) = rt.find(&format!("{prefix}-patch-2-copy-patch")).unwrap();
    rt.pointer_down(copy2_x, copy2_y);
    rt.pointer_up(copy2_x, copy2_y);
    rt.frame(0.02);
    assert_eq!(
        clipboard.text().unwrap().as_str(),
        format!("R old/previous.ts → right/shared.ts\n{rename}")
    );

    let (toggle_x, toggle_y) = rt.find(&format!("toggle-{prefix}-patch-2")).unwrap();
    rt.pointer_down(toggle_x, toggle_y);
    rt.pointer_up(toggle_x, toggle_y);
    rt.frame(0.02);
    assert!(
        rt.find(&format!("{prefix}-patch-2-mode")).is_none(),
        "per-file toggle must collapse diff card live on patch tool"
    );
    assert!(rt.find(&format!("{prefix}-patch-3-mode")).is_some());

    let (link_x, link_y) = rt.find(&format!("{prefix}-patch-2-file")).unwrap();
    rt.pointer_down(link_x, link_y);
    rt.pointer_up(link_x, link_y);
    rt.frame(0.02);
    let target = rt.state.files.as_ref().unwrap().reader.target().unwrap();
    assert_eq!(
        (target.directory.as_str(), target.path.as_str()),
        ("/project", "right/shared.ts")
    );
}

#[test]
fn multi_file_patch_tool_renders_inline_and_unmodified_diagnostics() {
    let first = "--- src/a.ts\n+++ src/a.ts\n@@ -1 +1 @@\n-oldA\n+newA\n";
    let second = "--- src/b.ts\n+++ src/b.ts\n@@ -1 +1 @@\n-oldB\n+newB\n";
    let row = crate::history::decode_message(&json!({
        "type":"assistant", "id":"pdiag", "time":{"completed":1},
        "content":[{"type":"tool", "name":"patch", "id":"pd1", "state":{
            "status":"completed",
            "metadata":{
                "files":[
                    {"file":"src/a.ts", "patch":first, "status":"modified"},
                    {"file":"src/b.ts", "patch":second, "status":"modified"},
                ],
                "diagnostics":{
                    "src/a.ts":[{"severity":1, "message":"type mismatch in a", "range":{"start":{"line":0, "character":3}}}],
                    "src/unmodified.ts":[{"severity":2, "message":"unused helper in unmodified", "range":{"start":{"line":9, "character":1}}}]
                }
            }
        }}]
    }))
    .unwrap();
    let mut s = crate::init();
    s.phase = crate::Phase::Ready;
    s.messages.push(row.into());
    crate::settings::fixture_transcript(
        &mut s,
        json!({
            "toolCallExpansionDefaults":{"tools":{"patch":"expanded"}},
            "diagnosticsExpansion":"expanded",
        }),
    );
    let mut rt = Runtime::new(
        s,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (1000.0, 1200.0),
        Env::new(false, 1.0),
    );
    for _ in 0..15 {
        rt.frame(0.02);
    }
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("patch (2 files)"), "{tree}");
    assert!(tree.contains("type mismatch in a"), "{tree}");
    assert!(
        tree.contains("src/unmodified.ts") && tree.contains("unused helper in unmodified"),
        "unmodified file diagnostics missing: {tree}"
    );
}

#[test]
fn patch_tool_preserves_single_file_diff_and_raw_text_fallback() {
    let single_diff = "--- src/only.ts\n+++ src/only.ts\n@@ -1 +1 @@\n-beforeOnly\n+afterOnly\n";
    let row = crate::history::decode_message(&json!({
        "type":"assistant", "id":"pfb", "time":{"completed":1},
        "content":[
            {"type":"tool", "name":"patch", "id":"single", "state":{
                "status":"completed",
                "input":{"filePath":"src/only.ts"},
                "metadata":{"files":[{"file":"src/only.ts", "patch":single_diff, "status":"modified"}]},
                "content":[{"type":"text", "text":"Success. Updated src/only.ts"}]
            }},
            {"type":"tool", "name":"patch", "id":"raw", "state":{
                "status":"completed",
                "input":{},
                "metadata":{},
                "content":[{"type":"text", "text":"Applied patch cleanly with no hunks"}]
            }},
            {"type":"tool", "name":"patch", "id":"empty_multi", "state":{
                "status":"completed",
                "input":{},
                "metadata":{"files":[{"file":"a.ts"}, {"file":"b.ts"}]},
                "content":[{"type":"text", "text":"Fallback summary for empty multi patch"}]
            }}
        ]
    }))
    .unwrap();
    let mut s = crate::init();
    s.phase = crate::Phase::Ready;
    s.messages.push(row.into());
    crate::settings::fixture_transcript(
        &mut s,
        json!({"toolCallExpansionDefaults":{"tools":{"patch":"expanded"}}}),
    );
    let mut rt = Runtime::new(
        s,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (1000.0, 1200.0),
        Env::new(false, 1.0),
    );
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    for _ in 0..20 {
        rt.frame(0.02);
    }
    let tree = rt.accessibility_json().to_string();
    assert!(
        !tree.contains("patch (1 file)"),
        "single-file patch must keep single-file header without file count: {tree}"
    );
    assert!(tree.contains("only.ts"), "{tree}");
    assert!(tree.contains("afterOnly"), "{tree}");
    assert!(
        tree.contains("Applied patch cleanly with no hunks"),
        "{tree}"
    );
    assert!(
        tree.contains("Fallback summary for empty multi patch"),
        "{tree}"
    );

    let single_prefix = "tool-pfb:6:single";
    assert!(
        rt.find(&format!("{single_prefix}-mode")).is_some(),
        "single-file patch must render rich DiffView"
    );
    assert!(
        rt.find(&format!("{single_prefix}-patch-0-mode")).is_none(),
        "single-file patch must not use multi-file card key"
    );

    let (sx, sy) = rt.find(&format!("copy-{single_prefix}-output")).unwrap();
    rt.pointer_down(sx, sy);
    rt.pointer_up(sx, sy);
    rt.frame(0.02);
    assert_eq!(clipboard.text().unwrap().as_str(), single_diff);

    let raw_prefix = "tool-pfb:3:raw";
    assert!(rt.find(&format!("{raw_prefix}-mode")).is_none());
    let (rx, ry) = rt.find(&format!("copy-{raw_prefix}-output")).unwrap();
    rt.pointer_down(rx, ry);
    rt.pointer_up(rx, ry);
    rt.frame(0.02);
    assert_eq!(
        clipboard.text().unwrap().as_str(),
        "Applied patch cleanly with no hunks"
    );
}

#[test]
fn file_change_handles_windows_sibling_and_unc_case_folding() {
    let sibling_patch = "--- D:\\Repo\\sibling\\shared.txt\n+++ D:\\Repo\\sibling\\shared.txt\n@@ -1,1 +1,1 @@\n-before\n+after\n";
    let sibling = json!({
        "file": "../sibling/shared.txt",
        "patch": sibling_patch,
        "status": "modified",
    });
    assert_eq!(
        file_change_in(None, Some("d:\\repo\\pkg"), &sibling, false),
        ("modified", "../sibling/shared.txt".to_owned())
    );
    assert_eq!(
        file_copy_text_in(None, Some("d:\\repo\\pkg\\."), &sibling),
        format!("M ../sibling/shared.txt\n{sibling_patch}")
    );
    let sibling_no_status = json!({
        "file": "../sibling/shared.txt",
        "patch": sibling_patch,
    });
    assert_eq!(
        file_change_in(None, Some("D:\\repo\\pkg"), &sibling_no_status, false),
        ("", "../sibling/shared.txt".to_owned())
    );

    let unc_modified = json!({
        "file": "src/Foo.ts",
        "patch": "--- \\\\Host\\Share\\Repo\\src\\foo.ts\n",
        "status": "modified",
    });
    assert_eq!(
        file_change_in(None, Some("//host/share/repo"), &unc_modified, false),
        ("modified", "src/Foo.ts".to_owned())
    );
    let unc_renamed = json!({
        "file": "src/Foo.ts",
        "patch": "--- \\\\Host\\Share\\Repo\\src\\foo.ts\n",
        "status": "renamed",
    });
    assert_eq!(
        file_change_in(None, Some("//host/share/repo"), &unc_renamed, false),
        ("renamed", "src/foo.ts → src/Foo.ts".to_owned())
    );
}
