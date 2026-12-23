use super::*;
use serde_json::json;
use std::path::PathBuf;

const AGENT: &str = "agents/design.md";
const SKILL: &str = "skills/design-core/SKILL.md";

struct Fixture {
    dir: PathBuf,
    config: PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

impl Fixture {
    fn new() -> Self {
        let dir = crate::shared::test_dir("extension-files");
        let config = dir.join("opencode");
        fs::create_dir_all(&config).unwrap();
        Self { dir, config }
    }

    /// One server's start or store change: what it left to the user.
    fn run(&self, server: &str, want: &[(&str, &str)]) -> io::Result<Vec<String>> {
        let store = self.dir.join(server);
        fs::write(&store, "{}").unwrap();
        let want = want.iter().map(|(path, content)| (path.to_string(), content.to_string())).collect();
        reconcile(&self.config, &self.dir.join("data"), &store, want, |_| false)
    }

    fn read(&self, path: &str) -> Option<String> {
        fs::read_to_string(self.config.join(path)).ok()
    }

    fn write(&self, path: &str, content: &str) {
        let file = self.config.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, content).unwrap();
    }
}

#[test]
fn a_file_the_user_wrote_or_changed_is_never_overwritten_or_deleted() {
    let f = Fixture::new();
    f.write(AGENT, "mine");
    assert_eq!(f.run("a", &[(AGENT, "ours"), (SKILL, "skill")]).unwrap(), [AGENT]);
    assert_eq!(f.read(AGENT).as_deref(), Some("mine"));
    assert_eq!(f.read(SKILL).as_deref(), Some("skill"));
    f.write(SKILL, "edited");
    f.run("a", &[(SKILL, "skill 2")]).unwrap();
    f.run("a", &[]).unwrap();
    assert_eq!(f.read(SKILL).as_deref(), Some("edited"));
    assert_eq!(f.read(AGENT).as_deref(), Some("mine"));
}

#[test]
fn servers_that_differ_keep_their_files_across_restarts() {
    let f = Fixture::new();
    f.run("a", &[(AGENT, "a1")]).unwrap();
    f.run("b", &[(AGENT, "b1"), (SKILL, "skill")]).unwrap();
    // A restart changes nothing: the last change stays.
    f.run("a", &[(AGENT, "a1")]).unwrap();
    assert_eq!(f.read(AGENT).as_deref(), Some("b1"));
    f.run("a", &[(AGENT, "a2")]).unwrap();
    assert_eq!(f.read(AGENT).as_deref(), Some("a2"));
    f.run("a", &[]).unwrap();
    assert_eq!(f.read(AGENT).as_deref(), Some("b1"));
    assert_eq!(f.read(SKILL).as_deref(), Some("skill"));
    f.run("b", &[]).unwrap();
    assert_eq!(f.read(AGENT), None);
    assert!(!f.config.join("skills/design-core").exists());
}

#[test]
fn an_interrupted_write_leaves_a_file_still_known_as_ours() {
    let f = Fixture::new();
    f.run("a", &[(AGENT, "old")]).unwrap();
    // The intent was recorded, the file not yet replaced.
    let ledger = f.dir.join("data").join(LEDGER);
    let mut record: Value = serde_json::from_slice(&fs::read(&ledger).unwrap()).unwrap();
    record["written"][AGENT] = json!([artifact::sha256_hex(b"new"), artifact::sha256_hex(b"old")]);
    fs::write(&ledger, record.to_string()).unwrap();
    f.run("a", &[(AGENT, "new")]).unwrap();
    assert_eq!(f.read(AGENT).as_deref(), Some("new"));
}

#[test]
fn an_unreadable_ledger_changes_nothing() {
    let f = Fixture::new();
    f.run("a", &[(AGENT, "ours")]).unwrap();
    fs::write(f.dir.join("data").join(LEDGER), "{").unwrap();
    assert!(f.run("a", &[]).is_err());
    assert_eq!(f.read(AGENT).as_deref(), Some("ours"));
}

#[test]
fn a_definition_that_would_be_overridden_is_the_users() {
    let f = Fixture::new();
    let home = f.dir.join("home");
    let model = [json!({"info": {"agents": {"design": {"model": "a/b"}}}})];
    let inline = [json!({"info": {"agents": {"design": {"disabled": true}}}})];
    assert!(!user_has(&f.config, &home, &model, AGENT), "a chosen model is not a definition");
    assert!(user_has(&f.config, &home, &inline, AGENT));
    f.write("agent/design.md", "mine");
    assert!(user_has(&f.config, &home, &[], AGENT));
    assert!(!user_has(&f.config, &home, &[], SKILL));
    fs::create_dir_all(home.join(".claude/skills/design-core")).unwrap();
    fs::write(home.join(".claude/skills/design-core/SKILL.md"), "mine").unwrap();
    assert!(user_has(&f.config, &home, &[], SKILL));
}

#[test]
fn only_what_the_plugin_reads_reaches_opencode() {
    let agent = "---\n# Copyright (c) Someone.\ndescription: \"Draws: well\"\n---\n\nBody\n";
    assert_eq!(
        canonical(AGENT, agent).unwrap(),
        "---\n# Written by CodeNomad from an extension.\n# Copyright (c) Someone.\ndescription: \"Draws: well\"\nmode: \
         primary\n---\nBody\n"
    );
    let skill = "---\r\nname: core\r\ndescription: Core\r\n---\r\nBody";
    assert!(canonical(SKILL, skill).unwrap().contains("opencode/autoinvoke: false\n"));
    for refused in ["permissions: all", "model: a/b", "mode: other", "description: yes"] {
        assert_eq!(canonical(AGENT, &format!("---\ndescription: D\n{refused}\n---\nBody")), None, "{refused}");
    }
    assert_eq!(canonical("agents/../x.md", agent), None);
}
