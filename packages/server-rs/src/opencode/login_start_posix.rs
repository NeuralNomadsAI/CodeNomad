use super::{Failure, InstalledEntry, Launch, LoginUnitRevival, Spec, command, install_file};
use std::{io::ErrorKind, path::PathBuf, time::Duration};

const SYSTEMCTL: &str = "/usr/bin/systemctl";

const REVIVE_POLL: Duration = Duration::from_millis(250); // 250 ms
const REVIVE_SETTLE: Duration = Duration::from_secs(6); // 6 s (> RestartSec=5)

pub(super) struct Owner {
    spec: Spec,
    file: PathBuf,
    wanted: Option<PathBuf>,
}

impl Owner {
    pub fn host_for(spec: Spec) -> Option<Self> {
        let home = PathBuf::from(std::env::var_os("HOME")?);
        if !home.is_absolute() {
            return None;
        }
        if cfg!(target_os = "macos") {
            return Some(Self {
                spec,
                file: home.join("Library/LaunchAgents").join(format!("{}.plist", spec.macos_label)),
                wanted: None,
            });
        }
        if cfg!(target_os = "linux")
            && std::path::Path::new(SYSTEMCTL).is_file()
            && std::env::var_os("WSL_DISTRO_NAME").is_none()
            && std::fs::read_to_string("/proc/sys/kernel/osrelease")
                .ok()
                .is_some_and(|release| !release.to_ascii_lowercase().contains("microsoft"))
        {
            let units = home.join(".config/systemd/user");
            return Some(Self {
                spec,
                file: units.join(spec.systemd_unit),
                wanted: Some(units.join("default.target.wants").join(spec.systemd_unit)),
            });
        }
        None
    }

    fn content(&self) -> Result<Option<String>, Failure> {
        match std::fs::symlink_metadata(&self.file) {
            Ok(info) if info.is_file() && info.len() < 64 * 1024 => {
                std::fs::read_to_string(&self.file).map(Some).map_err(|_| Failure::Failed)
            }
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            _ => Err(Failure::Failed),
        }
    }

    fn owns(&self, text: &str) -> bool {
        if self.wanted.is_some() {
            text.contains(&format!("Description={}\n", self.spec.description))
        } else {
            text.contains(&format!("<string>{}</string>", self.spec.macos_label))
        }
    }

    fn linked(&self) -> bool {
        self.wanted.as_ref().is_none_or(|path| {
            std::fs::symlink_metadata(path).is_ok_and(|m| m.is_symlink())
                && dunce::canonicalize(path).ok().zip(dunce::canonicalize(&self.file).ok()).is_some_and(|(a, b)| a == b)
        })
    }

    pub async fn entry(&self) -> Result<InstalledEntry, Failure> {
        let Some(value) = self.content()? else { return Ok(InstalledEntry::Absent) };
        if !self.owns(&value) || !self.linked() {
            return Ok(InstalledEntry::Absent);
        }
        let target = if self.wanted.is_some() {
            super::appimage_stage::parse_owned_unit_exe(&value)
        } else {
            parse_plist_target(&value)
        };
        Ok(InstalledEntry::Owned { target })
    }

    pub async fn installed(&self) -> Result<bool, Failure> {
        Ok(self.entry().await?.is_owned())
    }

    fn write_artifact(&self, launch: &Launch) -> Result<(), Failure> {
        let existing = self.content()?;
        if existing.as_deref().is_some_and(|text| !self.owns(text)) {
            return Err(Failure::Failed);
        }
        let path = std::env::var("PATH").ok().filter(|p| !p.is_empty());
        let content = if self.wanted.is_some() {
            unit_for(self.spec, launch, path.as_deref())?
        } else {
            plist_for(self.spec, launch, path.as_deref())?
        };
        if existing.as_ref() != Some(&content) {
            install_file(&self.file, content.as_bytes())?;
        }
        Ok(())
    }

    pub async fn install(&self, launch: &Launch) -> Result<(), Failure> {
        self.write_artifact(launch)?;
        if self.wanted.is_some() {
            systemctl(&["daemon-reload"]).await?;
            systemctl(&["enable", self.spec.systemd_unit]).await?;
            if !self.linked() {
                return Err(Failure::Failed);
            }
            // Clear a remembered failure so the unit can start again; installing never starts it.
            let _ = systemctl(&["reset-failed", self.spec.systemd_unit]).await;
        }
        Ok(())
    }

    pub async fn remove(&self) -> Result<(), Failure> {
        if !self.content()?.is_some_and(|text| self.owns(&text)) {
            return Ok(());
        }
        if let Some(wanted) = &self.wanted {
            let _ = systemctl(&["disable", self.spec.systemd_unit]).await;
            if self.linked() {
                std::fs::remove_file(wanted).map_err(|_| Failure::Failed)?;
            }
        }
        std::fs::remove_file(&self.file).map_err(|_| Failure::Failed)?;
        if self.wanted.is_some() {
            let _ = systemctl(&["daemon-reload"]).await;
            let _ = systemctl(&["reset-failed", self.spec.systemd_unit]).await;
        }
        Ok(())
    }

    /// systemd's `ActiveState` for this unit; `None` when it cannot be observed.
    async fn active_state(&self) -> Option<String> {
        systemctl(&["show", self.spec.systemd_unit, "-p", "ActiveState", "--value"]).await.ok()
    }

    /// `true` when a unit we own and link sits in systemd's `failed` state.
    async fn owned_and_failed(&self) -> Result<bool, Failure> {
        Ok(self.wanted.is_some()
            && matches!(self.entry().await?, InstalledEntry::Owned { .. })
            && self.active_state().await.as_deref() == Some("failed"))
    }

    /// Best-effort `reset-failed` for an owned, linked unit in systemd's `failed` state
    /// (a start-limit lock-out). Never starts a process; install and start stay distinct.
    pub async fn reset_failed(&self) -> Result<(), Failure> {
        if self.owned_and_failed().await? {
            let _ = systemctl(&["reset-failed", self.spec.systemd_unit]).await;
        }
        Ok(())
    }

    /// The `Environment=` variables the installed unit pins, or `None` when an
    /// environment directive is not the form `unit_for` writes (not covered).
    pub async fn pinned_environment(&self) -> Option<Vec<(String, String)>> {
        if self.wanted.is_none() || !matches!(self.entry().await, Ok(InstalledEntry::Owned { .. })) {
            return Some(Vec::new());
        }
        self.content().ok().flatten().and_then(|text| unit_pinned_environment(&text))
    }

    /// `reset-failed` plus `start` on an owned, linked unit in systemd's `failed`
    /// state (a start-limit lock-out): `Started` when this call started the unit,
    /// `Registering` when the unit is — or, after settling an `activating` state,
    /// has become — active (a unit still `activating` after the settle window
    /// yields `Idle`), `Idle` when there is nothing to wait for. Only a unit whose
    /// `ExecStart` runs `expected_binary` is considered, and `claim` is spent only
    /// when the unit would be started — at most one revival per process.
    /// Best-effort; every failure is logged and swallowed.
    pub async fn revive_failed(
        &self,
        expected_binary: &std::path::Path,
        claim: &std::sync::atomic::AtomicBool,
        still_current: &(dyn Fn() -> bool + Send + Sync),
    ) -> Result<LoginUnitRevival, Failure> {
        if self.wanted.is_none() || !matches!(self.entry().await?, InstalledEntry::Owned { .. }) {
            return Ok(LoginUnitRevival::Idle);
        }
        // Only a unit that runs the executable acquisition is about to start: a different
        // `ExecStart` (another selection, a hand-edited unit) is left to its owner.
        let Some(target) = self.content()?.as_deref().and_then(unit_exec_start) else {
            return Ok(LoginUnitRevival::Idle);
        };
        if !super::same_exe_path(&target, expected_binary) {
            return Ok(LoginUnitRevival::Idle);
        }
        // `activating` (an auto-restart pending after `RestartSec=5`) must settle before any
        // decision: returning `Registering` directly made acquisition's bounded wait expire
        // before systemd restarted the unit, so the lazy spawn started a second daemon.
        let settle_by = std::time::Instant::now() + REVIVE_SETTLE;
        let mut state = self.active_state().await;
        loop {
            // A superseded acquisition (its flight is gone or the binary changed) is
            // abandoned here: before reset-failed/start, before spending the claim,
            // and without waiting out the settle window.
            if !still_current() {
                return Ok(LoginUnitRevival::Idle);
            }
            match revive_action(state.as_deref(), claim.load(std::sync::atomic::Ordering::SeqCst)) {
                ReviveAction::Start => {
                    // Clearing the remembered failure is idempotent state cleanup, so it
                    // precedes the claim: a supersede during this call abandons the
                    // revival without spending the claim — the failure is already
                    // cleared, though, so the unit sits `inactive` and the next flight
                    // skips revival and falls back to the lazy spawn.
                    let _ = systemctl(&["reset-failed", self.spec.systemd_unit]).await;
                    // `reset-failed` can take a whole systemctl timeout: a stale
                    // acquisition must not start the unit after all.
                    if !still_current() {
                        return Ok(LoginUnitRevival::Idle);
                    }
                    if claim.swap(true, std::sync::atomic::Ordering::SeqCst) {
                        return Ok(LoginUnitRevival::Idle);
                    }
                    return match systemctl(&["start", self.spec.systemd_unit]).await {
                        Ok(_) => Ok(LoginUnitRevival::Started),
                        Err(err) => {
                            eprintln!("[login-start] could not revive {}: {err:?}", self.spec.systemd_unit);
                            Ok(LoginUnitRevival::Idle)
                        }
                    };
                }
                ReviveAction::Register => return Ok(LoginUnitRevival::Registering),
                ReviveAction::Settle => {
                    if std::time::Instant::now() >= settle_by {
                        return Ok(LoginUnitRevival::Idle);
                    }
                    tokio::time::sleep(REVIVE_POLL).await;
                    // A supersede during the poll must not pay another systemctl call.
                    if !still_current() {
                        return Ok(LoginUnitRevival::Idle);
                    }
                    state = self.active_state().await;
                }
                ReviveAction::Nothing => return Ok(LoginUnitRevival::Idle),
            }
        }
    }
}

impl super::LoginOwner for Owner {
    async fn entry(&self) -> Result<InstalledEntry, Failure> {
        self.entry().await
    }

    async fn install_launch(&self, launch: &Launch) -> Result<(), Failure> {
        self.install(launch).await
    }

    async fn remove_owned(&self) -> Result<(), Failure> {
        self.remove().await
    }

    async fn reset_failed(&self) -> Result<(), Failure> {
        self.reset_failed().await
    }

    async fn pinned_environment(&self) -> Option<Vec<(String, String)>> {
        self.pinned_environment().await
    }

    async fn revive_failed(
        &self,
        expected_binary: &std::path::Path,
        claim: &std::sync::atomic::AtomicBool,
        still_current: &(dyn Fn() -> bool + Send + Sync),
    ) -> Result<LoginUnitRevival, Failure> {
        self.revive_failed(expected_binary, claim, still_current).await
    }
}

fn unescape_xml(input: &str) -> Option<String> {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(idx) = rest.find('&') {
        out.push_str(&rest[..idx]);
        rest = &rest[idx + 1..];
        let semi = rest.find(';')?;
        match &rest[..semi] {
            "amp" => out.push('&'),
            "lt" => out.push('<'),
            "gt" => out.push('>'),
            "quot" => out.push('"'),
            "apos" => out.push('\''),
            _ => return None,
        }
        rest = &rest[semi + 1..];
    }
    out.push_str(rest);
    Some(out)
}

fn parse_plist_target(text: &str) -> Option<PathBuf> {
    let after_key = text.split_once("<key>ProgramArguments</key>")?.1;
    let array_start = after_key.trim_start().strip_prefix("<array>")?;
    let array_body = array_start.split_once("</array>")?.0;
    let first_str = array_body.trim_start().strip_prefix("<string>")?.split_once("</string>")?.0;
    let unescaped = unescape_xml(first_str)?;
    (!unescaped.is_empty() && unescaped.starts_with('/')).then(|| PathBuf::from(unescaped))
}

async fn systemctl(args: &[&str]) -> Result<String, Failure> {
    let mut cmd = crate::bench::command(SYSTEMCTL);
    cmd.arg("--user").args(args);
    command(cmd, 15).await
}

fn launch_words(launch: &Launch) -> impl Iterator<Item = &str> {
    std::iter::once(launch.command.as_str()).chain(launch.args.iter().map(String::as_str))
}

/// `PATH` as the writer has it, then the entry's own variables.
fn variables(spec: Spec, path: Option<&str>) -> impl Iterator<Item = (&str, &str)> {
    path.map(|path| ("PATH", path)).into_iter().chain(spec.env.iter().copied())
}

fn plist_for(spec: Spec, launch: &Launch, path: Option<&str>) -> Result<String, Failure> {
    if launch_words(launch)
        .chain(variables(spec, path).map(|(_, value)| value))
        .any(|s| s.chars().any(|c| matches!(c, '\u{0}'..='\u{8}' | '\u{b}'..='\u{1f}' | '\u{fffe}' | '\u{ffff}')))
    {
        return Err(Failure::Failed);
    }
    let xml = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let argv: String = launch_words(launch).map(|word| format!("<string>{}</string>", xml(word))).collect();
    let dict: String = variables(spec, path)
        .map(|(name, value)| format!("<key>{name}</key><string>{}</string>", xml(value)))
        .collect();
    let environment =
        if dict.is_empty() { dict } else { format!("\n  <key>EnvironmentVariables</key><dict>{dict}</dict>") };
    let label = spec.macos_label;
    Ok(format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>{label}</string>
  <key>ProgramArguments</key><array>{argv}</array>{environment}
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><dict><key>Crashed</key><true/></dict>
</dict>
</plist>
"#
    ))
}

/// What reviving does with a unit whose `ActiveState` is `state`, given whether this
/// process already spent its one `failed`-state revival.
#[derive(Debug, PartialEq, Eq)]
enum ReviveAction {
    /// `failed`: reset-failed, then start (spending the claim).
    Start,
    /// `active`: the daemon runs but may not have registered yet.
    Register,
    /// `activating`: an auto-restart is pending (`RestartSec=5`); the state must settle.
    Settle,
    /// Nothing to revive (absent, inactive, unknown, or the claim is spent).
    Nothing,
}

fn revive_action(state: Option<&str>, claim_spent: bool) -> ReviveAction {
    match state {
        Some("failed") if !claim_spent => ReviveAction::Start,
        Some("active") => ReviveAction::Register,
        Some("activating") => ReviveAction::Settle,
        _ => ReviveAction::Nothing,
    }
}

fn unit_for(spec: Spec, launch: &Launch, path: Option<&str>) -> Result<String, Failure> {
    if launch_words(launch).chain(variables(spec, path).map(|(_, value)| value)).any(|s| s.contains(['\r', '\n', '\0']))
    {
        return Err(Failure::Failed);
    }
    let escape = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"").replace('%', "%%");
    let argv =
        launch_words(launch).map(|s| format!("\"{}\"", escape(s).replace('$', "$$"))).collect::<Vec<_>>().join(" ");
    let environment: String =
        variables(spec, path).map(|(name, value)| format!("Environment=\"{name}={}\"\n", escape(value))).collect();
    let condition = if spec.condition_path_exists && launch.command.starts_with('/') {
        format!("ConditionPathExists={}\n", launch.command.replace('%', "%%"))
    } else {
        String::new()
    };
    let description = spec.description;
    Ok(format!(
        "[Unit]\nDescription={description}\n{condition}StartLimitIntervalSec=120s\nStartLimitBurst=5\n\n[Service]\nType=simple\n{environment}ExecStart={argv}\nRestart=on-abnormal\nRestartPreventExitStatus=SIGKILL\nRestartSec=5\n\n[Install]\nWantedBy=default.target\n"
    ))
}

/// The executable the unit's single `ExecStart=` line runs: the first word, unquoted
/// and unescaped the way `unit_for` wrote it. A second `ExecStart=` line — or one this
/// parser cannot read — is not the writer's form (`None`), as in `parse_owned_unit_exe`.
pub(super) fn unit_exec_start(text: &str) -> Option<PathBuf> {
    let mut target = None;
    for line in text.lines() {
        // systemd strips leading whitespace from every line: an indented line is the
        // same line to it, and a second `ExecStart=` line is not the writer's form.
        let Some(value) = line.trim_start().strip_prefix("ExecStart=") else { continue };
        let parsed = super::appimage_stage::parse_systemd_exec_start(value)?;
        if target.replace(parsed).is_some() {
            return None;
        }
    }
    target
}

/// The variables the unit's `Environment=` lines pin, unescaped the way `unit_for`
/// wrote them (`\\`, `\"`, `%%`; names are never escaped), or `None` when any
/// environment directive — `Environment=` in another form, `EnvironmentFile=`,
/// `UnsetEnvironment=`, … — is not the exact form `unit_for` writes.
fn unit_pinned_environment(text: &str) -> Option<Vec<(String, String)>> {
    let unescape = |s: &str| s.replace("\\\\", "\u{0}").replace("\\\"", "\"").replace("%%", "%").replace('\u{0}', "\\");
    let mut pinned = Vec::new();
    for line in text.lines() {
        // systemd strips leading whitespace from every line, so an indented
        // assignment pins like any other; a line without `=` it ignores.
        let line = line.trim_start();
        let Some((key, _)) = line.split_once('=') else {
            continue;
        };
        if !key.contains("Environment") {
            continue;
        }
        // Exactly one quoted assignment, the only form the writer emits: an
        // `Environment="NAME=value"` line with the closing quote at line end, a
        // non-empty name and a value the writer could have written — unquoted,
        // multi-assignment and every other environment directive never match.
        let assignment = line.strip_prefix("Environment=\"")?.strip_suffix('"')?;
        let (name, value) = assignment.split_once('=')?;
        if name.is_empty() || !writer_escaped_value(value) {
            return None;
        }
        pinned.push((name.to_owned(), unescape(value)));
    }
    Some(pinned)
}

/// `true` when `value` is a form the `Environment=` writer emits between the quotes:
/// a `\` only as `\\` or `\"`, never a raw `"` (every quote is escaped), and a `%`
/// only as `%%` (a lone `%` is a systemd specifier).
fn writer_escaped_value(value: &str) -> bool {
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return false,
            '%' => match chars.next() {
                Some('%') => {}
                _ => return false,
            },
            '\\' => match chars.next() {
                Some('\\') | Some('"') => {}
                _ => return false,
            },
            _ => {}
        }
    }
    true
}

#[test]
fn artifacts_quote_the_selected_image_and_only_keep_path() {
    let launch =
        Launch { command: "/home/u/Code & $files%/opencode".into(), args: vec!["serve".into(), "--service".into()] };
    let expected: serde_json::Value =
        serde_json::from_str(include_str!("../../tests/fixtures/login-start.json")).unwrap();
    assert_eq!(
        unit_for(super::OPENCODE_SPEC, &launch, Some("/opt/code:/bin")).unwrap(),
        expected["linux"].as_str().unwrap()
    );
    assert_eq!(
        plist_for(super::OPENCODE_SPEC, &launch, Some("/opt/code:/bin")).unwrap(),
        expected["macos"].as_str().unwrap()
    );
    assert!(unit_for(super::OPENCODE_SPEC, &launch, Some("a\nb")).is_err());
}

#[test]
fn server_artifacts_use_server_identity_and_condition_path_exists() {
    let launch = super::server_launch_for("/home/u/.local/share/CodeNomad/bin/codenomad-rs");
    let linux = unit_for(super::SERVER_SPEC, &launch, Some("/usr/bin")).unwrap();
    assert!(linux.contains("Description=CodeNomad: start CodeNomad server at login\n"));
    assert!(linux.contains("ConditionPathExists=/home/u/.local/share/CodeNomad/bin/codenomad-rs\n"));
    assert!(linux.contains("\"--desktop-daemon\""));
    assert!(linux.contains("\"--start-opencode-on-boot\""));
    assert!(linux.contains("Restart=on-abnormal\n"));
    assert!(linux.contains("\nStartLimitIntervalSec=120s\nStartLimitBurst=5\n\n[Service]\n"));

    let macos = plist_for(super::SERVER_SPEC, &launch, Some("/usr/bin")).unwrap();
    assert!(macos.contains("<string>org.codenomad.server-login</string>"));
    assert!(macos.contains("<key>KeepAlive</key><dict><key>Crashed</key><true/></dict>"));
    assert!(macos.contains("<string>--desktop-daemon</string>"));
}

#[tokio::test]
async fn launch_agent_changes_only_its_owned_file() {
    let root = crate::shared::test_dir("login-agent-fixture");
    let file = root.join("login.plist");
    let owner = Owner { spec: super::OPENCODE_SPEC, file: file.clone(), wanted: None };
    let launch = Launch { command: "/fixture/opencode".into(), args: vec!["serve".into(), "--service".into()] };
    assert!(!owner.installed().await.unwrap());
    std::fs::write(&file, "<string>different.owner</string>").unwrap();
    assert_eq!(owner.install(&launch).await, Err(Failure::Failed));
    owner.remove().await.unwrap();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "<string>different.owner</string>");
    std::fs::remove_file(&file).unwrap();
    owner.install(&launch).await.unwrap();
    owner.install(&launch).await.unwrap();
    assert!(owner.installed().await.unwrap());
    owner.remove().await.unwrap();
    owner.remove().await.unwrap();
    assert!(!owner.installed().await.unwrap());
    std::fs::remove_dir_all(&root).unwrap();
}

#[tokio::test]
async fn migration_from_legacy_opencode_agent_is_idempotent_and_preserves_foreign_artifacts() {
    let root = crate::shared::test_dir("login-agent-migrate");
    let legacy = Owner { spec: super::OPENCODE_SPEC, file: root.join("opencode.plist"), wanted: None };
    let server = Owner { spec: super::SERVER_SPEC, file: root.join("server.plist"), wanted: None };
    let opencode_launch =
        Launch { command: "/fixture/opencode".into(), args: vec!["serve".into(), "--service".into()] };
    let server_launch = super::server_launch_for("/fixture/codenomad-rs");

    // 1. Foreign legacy artifact is never touched and never triggers server install.
    std::fs::write(&legacy.file, "<string>user.custom.agent</string>").unwrap();
    assert_eq!(super::migrate_owners(&legacy, &server, || Ok(server_launch.clone())).await, Ok((false, false)));
    assert!(!server.installed().await.unwrap());
    assert_eq!(std::fs::read_to_string(&legacy.file).unwrap(), "<string>user.custom.agent</string>");
    std::fs::remove_file(&legacy.file).unwrap();

    // 2. If server install fails (foreign server plist), owned legacy stays intact.
    legacy.install(&opencode_launch).await.unwrap();
    std::fs::write(&server.file, "<string>user.foreign.server</string>").unwrap();
    assert_eq!(super::migrate_owners(&legacy, &server, || Ok(server_launch.clone())).await, Ok((false, false)));
    assert!(legacy.installed().await.unwrap(), "legacy artifact must survive failed server install");
    assert_eq!(std::fs::read_to_string(&server.file).unwrap(), "<string>user.foreign.server</string>");
    std::fs::remove_file(&server.file).unwrap();

    // 3. Owned legacy migrates cleanly to server and removes legacy; 2nd run is idempotent.
    assert_eq!(super::migrate_owners(&legacy, &server, || Ok(server_launch.clone())).await, Ok((true, true)));
    assert!(server.installed().await.unwrap());
    assert!(!legacy.installed().await.unwrap());
    assert!(!legacy.file.exists());

    let snapshot = std::fs::read_to_string(&server.file).unwrap();
    assert_eq!(super::migrate_owners(&legacy, &server, || Ok(server_launch.clone())).await, Ok((true, false)));
    assert_eq!(std::fs::read_to_string(&server.file).unwrap(), snapshot);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn old_appimage_bin_systemd_unit_file_rewrites_on_disk_and_rejects_foreign_units() {
    let root = crate::shared::test_dir("login-unit-rewrite");
    let unit_file = root.join("codenomad-server-login.service");
    let owner = Owner {
        spec: super::SERVER_SPEC,
        file: unit_file.clone(),
        wanted: Some(root.join("default.target.wants").join("codenomad-server-login.service")),
    };

    // Write a real old-style CodeNomad/bin/codenomad-rs unit file to disk and rewrite it.
    let old_launch = super::server_launch_for("/home/u/.local/share/CodeNomad/bin/codenomad-rs");
    owner.write_artifact(&old_launch).unwrap();
    let before = std::fs::read_to_string(&unit_file).unwrap();
    assert!(before.contains("ConditionPathExists=/home/u/.local/share/CodeNomad/bin/codenomad-rs\n"));

    let new_path = "/var/home/u/.local/share/CodeNomad/server/versions/v-0123456789abcdef0123456789abcdef/codenomad-rs";
    let new_launch = super::server_launch_for(new_path);
    owner.write_artifact(&new_launch).unwrap();
    let after = std::fs::read_to_string(&unit_file).unwrap();
    assert!(after.contains(&format!("ConditionPathExists={new_path}\n")));
    assert!(after.contains(&format!("ExecStart=\"{new_path}\"")));
    assert!(!after.contains("/CodeNomad/bin/codenomad-rs"));

    // A foreign unit file on disk is rejected and left untouched.
    let foreign = "[Unit]\nDescription=User custom service\n\n[Service]\nExecStart=/opt/custom\n";
    std::fs::write(&unit_file, foreign).unwrap();
    assert_eq!(owner.write_artifact(&new_launch), Err(Failure::Failed));
    assert_eq!(std::fs::read_to_string(&unit_file).unwrap(), foreign);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn systemd_unit_round_trips_special_characters_and_spaces() {
    let command = "/home/josé user/Code & $files%\"\\dir/CodeNomad/server/versions/v-1234/codenomad-rs";
    let launch = super::server_launch_for(command);
    let unit = unit_for(super::SERVER_SPEC, &launch, Some("/usr/bin")).unwrap();
    let parsed = super::appimage_stage::parse_owned_unit_exe(&unit);
    assert_eq!(parsed.as_deref(), Some(std::path::Path::new(command)));
}

#[test]
fn units_and_agents_pass_the_profile_context_escaped() {
    let spec =
        Spec { env: &[("CLI_CONFIG", "/home/josé user/a & <b> 100% $x \"y\"/config.yaml")], ..super::SERVER_SPEC };
    let launch = super::server_launch_for("/opt/codenomad-rs");
    let linux = unit_for(spec, &launch, None).unwrap();
    assert!(linux.contains("\nEnvironment=\"CLI_CONFIG=/home/josé user/a & <b> 100%% $x \\\"y\\\"/config.yaml\"\n"));
    let macos = plist_for(spec, &launch, Some("/usr/bin")).unwrap();
    assert!(macos.contains(
        "<key>PATH</key><string>/usr/bin</string><key>CLI_CONFIG</key><string>/home/josé user/a &amp; &lt;b&gt; 100% $x \"y\"/config.yaml</string>"
    ));
    assert_eq!(parse_plist_target(&macos).as_deref(), Some(std::path::Path::new("/opt/codenomad-rs")));
}

#[tokio::test]
async fn launch_agent_entry_reads_target_with_spaces_accents_and_handles_unreadable_plist() {
    let root = crate::shared::test_dir("login-plist-entry");
    let file = root.join("server.plist");
    let owner = Owner { spec: super::SERVER_SPEC, file: file.clone(), wanted: None };

    let target_a = "/Applications/Café & Nomad/v1/codenomad-rs";
    let launch_a = super::server_launch_for(target_a);
    owner.install(&launch_a).await.unwrap();
    assert_eq!(owner.entry().await.unwrap(), InstalledEntry::Owned { target: Some(PathBuf::from(target_a)) });

    // Explicit enable from another copy overwrites the existing owned entry.
    let target_b = "/Applications/Autre Copie/codenomad-rs";
    let launch_b = super::server_launch_for(target_b);
    owner.install(&launch_b).await.unwrap();
    assert_eq!(owner.entry().await.unwrap(), InstalledEntry::Owned { target: Some(PathBuf::from(target_b)) });

    // Owned plist whose ProgramArguments cannot be parsed yields Owned { target: None }.
    std::fs::write(
        &file,
        format!("<string>{}</string><key>ProgramArguments</key><array></array>", super::SERVER_SPEC.macos_label),
    )
    .unwrap();
    assert_eq!(owner.entry().await.unwrap(), InstalledEntry::Owned { target: None });
    std::fs::write(
        &file,
        format!(
            "<string>{}</string><key>ProgramArguments</key><string>bad</string><key>Other</key><array><string>/bin/foo</string></array>",
            super::SERVER_SPEC.macos_label
        ),
    )
    .unwrap();
    assert_eq!(owner.entry().await.unwrap(), InstalledEntry::Owned { target: None });

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn revive_and_reset_leave_absent_foreign_unlinked_and_plist_entries_alone() {
    let root = crate::shared::test_dir("login-unit-revive");
    let unit_file = root.join("codenomad-server-login.service");
    let wants = root.join("default.target.wants").join("codenomad-server-login.service");
    let owner = Owner { spec: super::SERVER_SPEC, file: unit_file.clone(), wanted: Some(wants) };
    let launch = super::server_launch_for("/fixture/codenomad-rs");
    let claim = std::sync::atomic::AtomicBool::new(false);

    // Absent entry: nothing to reset or revive.
    assert_eq!(
        owner.revive_failed(std::path::Path::new("/fixture/codenomad-rs"), &claim, &|| true).await,
        Ok(LoginUnitRevival::Idle)
    );
    assert_eq!(owner.reset_failed().await, Ok(()));

    // Foreign unit file: never queried, never started.
    std::fs::create_dir_all(root.join("default.target.wants")).unwrap();
    std::fs::write(&unit_file, "[Unit]\nDescription=User custom service\n\n[Service]\nExecStart=/opt/custom\n")
        .unwrap();
    assert_eq!(
        owner.revive_failed(std::path::Path::new("/fixture/codenomad-rs"), &claim, &|| true).await,
        Ok(LoginUnitRevival::Idle)
    );
    assert_eq!(owner.reset_failed().await, Ok(()));
    std::fs::remove_file(&unit_file).unwrap();

    // Owned unit file without the wants link: entry() reports Absent, systemd is never queried.
    owner.write_artifact(&launch).unwrap();
    assert_eq!(
        owner.revive_failed(std::path::Path::new("/fixture/codenomad-rs"), &claim, &|| true).await,
        Ok(LoginUnitRevival::Idle)
    );
    assert_eq!(owner.reset_failed().await, Ok(()));

    // A macOS plist owner (no systemd) is never revived.
    let plist = Owner { spec: super::SERVER_SPEC, file: root.join("server.plist"), wanted: None };
    plist.install(&launch).await.unwrap();
    assert_eq!(
        plist.revive_failed(std::path::Path::new("/fixture/codenomad-rs"), &claim, &|| true).await,
        Ok(LoginUnitRevival::Idle)
    );
    assert_eq!(plist.reset_failed().await, Ok(()));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn opencode_unit_exec_start_round_trips() {
    let launch = Launch {
        command: "/home/josé user/Code & $files%\"\\opencode".into(),
        args: vec!["serve".into(), "--service".into()],
    };
    let unit = unit_for(super::OPENCODE_SPEC, &launch, Some("/opt/code:/bin")).unwrap();
    assert_eq!(unit_exec_start(&unit).as_deref(), Some(std::path::Path::new(&launch.command)));
}

#[test]
fn unit_environment_lines_round_trip() {
    let spec =
        Spec { env: &[("CLI_CONFIG", "/home/josé user/a & <b> 100% $x \"y\"/config.yaml")], ..super::SERVER_SPEC };
    let launch = super::server_launch_for("/opt/codenomad-rs");
    let unit = unit_for(spec, &launch, Some("/usr/bin")).unwrap();
    assert_eq!(
        unit_pinned_environment(&unit),
        Some(vec![
            ("PATH".to_owned(), "/usr/bin".to_owned()),
            ("CLI_CONFIG".to_owned(), "/home/josé user/a & <b> 100% $x \"y\"/config.yaml".to_owned()),
        ])
    );
}

#[test]
fn unit_environment_lines_reject_forms_the_unit_writer_never_emits() {
    let launch = super::server_launch_for("/opt/codenomad-rs");
    let unit = unit_for(super::SERVER_SPEC, &launch, Some("/usr/bin")).unwrap();
    let quoted = "Environment=\"PATH=/usr/bin\"";
    // An unquoted assignment: a hand-edited pin the guard does not see.
    let unquoted = unit.replacen(quoted, "Environment=PATH=/usr/bin", 1);
    assert_eq!(unit_pinned_environment(&unquoted), None);
    // Multiple assignments on one line.
    let multi = unit.replacen(quoted, "Environment=\"A=1\" \"B=2\"", 1);
    assert_eq!(unit_pinned_environment(&multi), None);
    // An `EnvironmentFile=` the guard does not read.
    let file = unit.replacen(quoted, "EnvironmentFile=/etc/opencode/env", 1);
    assert_eq!(unit_pinned_environment(&file), None);
    // Other environment directives systemd honours and this build never writes.
    for directive in ["EnvironmentSet=PATH=/usr/bin", "UnsetEnvironment=PATH", "PassEnvironment=PATH"] {
        assert_eq!(unit_pinned_environment(&unit.replacen(quoted, directive, 1)), None, "{directive}");
    }
    // systemd strips leading whitespace, so an indented assignment pins like any
    // other: the guard reads it instead of skipping it.
    let indented = unit.replacen(quoted, "  Environment=\"EXTRA=1\"", 1);
    assert_eq!(unit_pinned_environment(&indented), Some(vec![("EXTRA".to_owned(), "1".to_owned())]));
    let indented_other = unit.replacen(quoted, "  UnsetEnvironment=PATH", 1);
    assert_eq!(unit_pinned_environment(&indented_other), None);
    // A lone `%`: a systemd specifier the guard would compare unexpanded.
    let specifier = unit.replacen(quoted, "Environment=\"PCT=100%\"", 1);
    assert_eq!(unit_pinned_environment(&specifier), None);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn revive_refuses_a_unit_whose_execstart_runs_another_binary() {
    let root = crate::shared::test_dir("login-unit-revive-binary");
    let unit_file = root.join("codenomad-opencode-login.service");
    let wants = root.join("default.target.wants").join("codenomad-opencode-login.service");
    std::fs::create_dir_all(root.join("default.target.wants")).unwrap();
    let owner = Owner { spec: super::OPENCODE_SPEC, file: unit_file.clone(), wanted: Some(wants.clone()) };
    let launch = Launch { command: "/fixture/opencode".into(), args: vec!["serve".into(), "--service".into()] };
    owner.write_artifact(&launch).unwrap();
    std::os::unix::fs::symlink(&unit_file, &wants).unwrap();
    let claim = std::sync::atomic::AtomicBool::new(false);
    // The unit runs another executable: revive refuses before querying systemd,
    // and the once-per-process claim is not spent.
    assert_eq!(
        owner.revive_failed(std::path::Path::new("/elsewhere/opencode"), &claim, &|| true).await,
        Ok(LoginUnitRevival::Idle)
    );
    assert!(!claim.load(std::sync::atomic::Ordering::SeqCst));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn revive_action_maps_systemd_states_to_guarded_steps() {
    assert_eq!(revive_action(Some("failed"), false), ReviveAction::Start);
    // The claim is spent: a second failed-state revival never starts the unit again.
    assert_eq!(revive_action(Some("failed"), true), ReviveAction::Nothing);
    // Registration and settling waits never consume the claim.
    assert_eq!(revive_action(Some("active"), true), ReviveAction::Register);
    assert_eq!(revive_action(Some("activating"), true), ReviveAction::Settle);
    assert_eq!(revive_action(Some("inactive"), false), ReviveAction::Nothing);
    assert_eq!(revive_action(Some("deactivating"), false), ReviveAction::Nothing);
    assert_eq!(revive_action(None, false), ReviveAction::Nothing);
}
