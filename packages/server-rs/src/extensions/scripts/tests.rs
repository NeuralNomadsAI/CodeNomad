use std::io::Cursor;

use serde_json::json;

use super::{
    call::{permission, strip_host_loopback_endpoints, valid_integration_id},
    package::archive,
    store::place,
};

pub(super) fn zip(files: &[(&str, &str)]) -> Vec<u8> {
    use std::io::Write;
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, text) in files {
        writer
            .start_file(
                *name,
                zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated),
            )
            .unwrap();
        writer.write_all(text.as_bytes()).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

pub(super) fn manifest(permissions: &str) -> String {
    format!(
        r#"{{"id":"neuralnomads.design","name":"Design","version":"2.0.0","apiVersion":1,"author":"NeuralNomadsAI","license":"MIT","repository":"https://github.com/NeuralNomadsAI/CodeNomad-Extensions","permissions":{permissions}}}"#
    )
}

#[test]
fn a_package_is_a_manifest_and_its_script_modules() {
    let design = manifest(r#"["session.context","session.images.read","panel.preferences"]"#);
    let record = archive(zip(&[
        ("manifest.json", &design),
        ("init.js", "module.exports = {};"),
        ("locales.js", "module.exports = {};"),
    ]))
    .unwrap();
    assert_eq!(record.files.keys().collect::<Vec<_>>(), ["init.js", "locales.js"]);
    assert!(!record.enabled, "an installed package runs only once enabled");
    assert!(
        archive(zip(&[("manifest.json", &design), ("init.ts", "export default {};")])).is_ok(),
        "TypeScript entry module"
    );
    assert!(
        archive(zip(&[("manifest.json", &design), ("init.js", "module.exports = {};"), ("init.ts", "export {};")]))
            .is_err(),
        "ambiguous duplicate entry modules"
    );
    assert!(
        archive(zip(&[("manifest.json", &design), ("locales.js", "module.exports = {};")])).is_err(),
        "no entry module"
    );
    assert!(
        archive(zip(&[("manifest.json", &design), ("init.luau", "return {}")])).is_err(),
        "legacy Luau archives are rejected"
    );
    assert!(
        archive(zip(&[("manifest.json", &design), ("init.js", "module.exports = {};"), ("panel.html", "<p>")]))
            .is_err()
    );
    assert!(archive(zip(&[("manifest.json", &design), ("init.js", "module.exports = {};"), ("../x.js", "")])).is_err());
}

#[test]
fn a_replacement_starts_disabled_and_a_stale_review_is_refused() {
    let package = |module: &str| {
        archive(zip(&[("manifest.json", &manifest(r#"["session.context"]"#)), ("init.js", module)])).unwrap()
    };
    let (mut first, second) = (package("module.exports = 1;"), package("module.exports = 2;"));
    let (old, new) = (first.digest.clone(), second.digest.clone());
    (first.enabled, first.preferences) = (true, json!({"columns":3}));
    let mut data = vec![first];
    assert!(place(&mut data, package("module.exports = 2;"), Some(None)).is_err(), "reviewed as a first install");
    assert!(
        place(&mut data, package("module.exports = 2;"), Some(Some(&new))).is_err(),
        "reviewed over another version"
    );
    assert!(data[0].enabled && data[0].digest == old, "a refusal changes nothing");
    assert!(matches!(place(&mut data, second, Some(Some(&old))), Ok(true)));
    assert_eq!((data.len(), data[0].digest.as_str(), data[0].enabled), (1, new.as_str(), false));
    assert_eq!(data[0].preferences, json!({"columns":3}));
    assert!(
        matches!(place(&mut data, package("module.exports = 2;"), Some(Some(&new))), Ok(false)),
        "already these bytes"
    );
}

#[test]
fn only_known_permissions_are_admitted() {
    let admitted = |permissions: &str| {
        archive(zip(&[("manifest.json", &manifest(permissions)), ("init.js", "module.exports = {};")])).is_ok()
    };
    assert!(admitted(r#"["session.context"]"#));
    assert!(admitted(r#"["session.context","integration.viewport"]"#));
    assert!(!admitted(r#"["session.images.read"]"#), "every package reads the context");
    assert!(!admitted(r#"["session.context","process.run"]"#));
    assert!(!admitted(r#"["session.context","session.context"]"#));
    assert!(!admitted(r#"["session.context","session.images.prompts"]"#), "prompts extend the images permission");
}

#[test]
fn opencode_files_come_with_opencode_agents_and_an_agent_or_skill() {
    let admitted = |permissions: &str, extra: &[(&str, &str)]| {
        let base = manifest(permissions);
        let mut files = vec![("manifest.json", base.as_str()), ("init.js", "module.exports = {};")];
        files.extend_from_slice(extra);
        archive(zip(&files)).is_ok()
    };
    let agent = ("opencode/agents/design.md", "---\ndescription: D\n---\nS");
    let skill = ("opencode/skills/design-core/SKILL.md", "---\nname: c\ndescription: C\n---\nC");
    let notice = ("opencode/NOTICE.md", "N");
    let agents = r#"["session.context","opencode.agents"]"#;
    assert!(admitted(agents, &[agent, skill, notice]));
    assert!(admitted(agents, &[skill]));
    assert!(!admitted(agents, &[notice]), "a notice alone adds nothing");
    assert!(!admitted(agents, &[]));
    assert!(!admitted(r#"["session.context"]"#, &[agent]), "OpenCode files need the permission");
    assert!(!admitted(agents, &[agent, ("opencode/agents/sub/x.md", "")]));
    assert!(!admitted(agents, &[agent, ("opencode/skills/x/other.md", "")]));
    assert!(!admitted(agents, &[agent, ("opencode/../init.js", "")]));
}

#[test]
fn a_method_needs_its_own_permission() {
    assert_eq!(permission("images.read"), Some("session.images.read"));
    assert_eq!(permission("preferences.set"), Some("panel.preferences"));
    assert_eq!(permission("notes.set"), Some("panel.notes"));
    assert_eq!(permission("notes.open"), Some("panel.notes"));
    assert_eq!(permission("conversation.open"), Some("images.conversation"));
    assert_eq!(permission("viewport.state"), Some("integration.viewport"));
    assert_eq!(permission("viewport.frame"), Some("integration.viewport"));
    assert_eq!(permission("viewport.input"), Some("integration.viewport"));
    assert!(valid_integration_id("usd"));
    assert!(!valid_integration_id("../usd"));
    assert_eq!(permission("process.run"), None);
}

#[test]
fn strip_host_loopback_endpoints_removes_only_loopback_descriptors() {
    let mut out = json!({
        "status": "ready",
        "width": 800,
        "height": 600,
        "direct_stream": {"port": 49152, "token": "secret"},
        "local_rgba": {"port": 49153, "path": "/api/frame", "token": "secret2"},
    });
    strip_host_loopback_endpoints(&mut out);
    assert_eq!(out, json!({"status": "ready", "width": 800, "height": 600}));
}
