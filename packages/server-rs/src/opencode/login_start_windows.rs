use super::{Failure, InstalledEntry, Launch, Spec, command, install_file};
use base64::Engine;
use std::path::{Path, PathBuf};

#[cfg(windows)]
const LAUNCHER_BYTES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/opencode-login-launcher.exe"));

pub(super) fn wsl_launch(selection: &str) -> Result<Launch, Failure> {
    if super::super::launch::retired(selection) || selection.contains(['\0', '\n', '\r']) {
        return Err(Failure::Unsupported);
    }
    let normal = selection.trim().replace('/', "\\");
    let mut fields = normal.get(2..).ok_or(Failure::Unsupported)?.split('\\').filter(|s| !s.is_empty());
    fields.next().ok_or(Failure::Unsupported)?;
    let distro = fields.next().filter(|d| !d.starts_with('-')).ok_or(Failure::Unsupported)?;
    let path = fields.collect::<Vec<_>>().join("/");
    let system =
        std::env::var_os("SystemRoot").map(PathBuf::from).filter(|p| p.is_absolute()).ok_or(Failure::Unsupported)?;
    if path.is_empty() {
        return Err(Failure::Unsupported);
    }
    Ok(Launch {
        command: system.join(r"System32\wsl.exe").to_string_lossy().into_owned(),
        args: vec![
            "--distribution".into(),
            distro.into(),
            "--exec".into(),
            format!("/{path}"),
            "serve".into(),
            "--service".into(),
        ],
    })
}

pub(super) struct Owner {
    spec: Spec,
    interpreter: PathBuf,
    modules: PathBuf,
    home: PathBuf,
    launcher: PathBuf,
}

impl Owner {
    pub fn host_for(spec: Spec) -> Option<Self> {
        let system = PathBuf::from(std::env::var_os("SystemRoot")?);
        let home = PathBuf::from(std::env::var_os("USERPROFILE")?);
        let local = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
        if ![&system, &home, &local].iter().all(|p| p.is_absolute()) {
            return None;
        }
        let root = system.join(r"System32\WindowsPowerShell\v1.0");
        Some(Self {
            spec,
            interpreter: root.join("powershell.exe"),
            modules: root.join("Modules"),
            home,
            launcher: local.join(spec.launcher_dir).join(spec.launcher_name),
        })
    }

    async fn powershell(&self, script: &str) -> Result<String, Failure> {
        let module = literal(&self.modules.join(r"ScheduledTasks\ScheduledTasks.psd1").to_string_lossy());
        let script = format!(
            "$ErrorActionPreference='Stop';$ProgressPreference='SilentlyContinue';Import-Module {module};{script}"
        );
        let encoded = base64::engine::general_purpose::STANDARD
            .encode(script.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<_>>());
        let mut cmd = crate::bench::command(&self.interpreter);
        cmd.env("PSModulePath", &self.modules).args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-EncodedCommand",
            &encoded,
        ]);
        command(cmd, 30).await
    }

    async fn state(&self, effect: &str) -> Result<TaskState, Failure> {
        let task_name = self.spec.task_name;
        let description = self.spec.description;
        let script = format!(
            "function State {{
                try {{ $t=Get-ScheduledTask -TaskPath '\\' -TaskName '{task_name}' -ErrorAction Stop }}
                catch {{ if ($_.CategoryInfo.Category -ne 'ObjectNotFound') {{ throw }}; return 'absent' }}
                if ($t.Description -cne '{description}') {{ return 'foreign' }}
                if (!$t.Settings.Enabled -or [string]$t.State -eq 'Disabled') {{ return 'disabled' }}
                $a=''; if ($t.Actions -and $t.Actions.Count -gt 0 -and $null -ne $t.Actions[0].Arguments) {{ $a=[Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes([string]$t.Actions[0].Arguments)) }}
                \"owned $a\"
            }};{effect}State"
        );
        let raw = self.powershell(&script).await?;
        if let Some(rest) = raw.strip_prefix("owned")
            && (rest.is_empty() || rest.starts_with(' '))
        {
            let encoded = rest.trim();
            let target = (!encoded.is_empty())
                .then(|| base64::engine::general_purpose::STANDARD.decode(encoded).ok())
                .flatten()
                .and_then(|bytes| String::from_utf8(bytes).ok())
                .and_then(|args| parse_task_target(&args, self.spec.supervise));
            return Ok(TaskState::Owned { target });
        }
        match raw.as_str() {
            "disabled" => Ok(TaskState::Disabled),
            "absent" => Ok(TaskState::Absent),
            "foreign" => Ok(TaskState::Foreign),
            _ => Err(Failure::Failed),
        }
    }

    pub async fn entry(&self) -> Result<InstalledEntry, Failure> {
        match self.state("").await? {
            TaskState::Owned { target } => Ok(InstalledEntry::Owned { target }),
            TaskState::Disabled | TaskState::Absent | TaskState::Foreign => Ok(InstalledEntry::Absent),
        }
    }

    pub async fn installed(&self) -> Result<bool, Failure> {
        Ok(self.entry().await?.is_owned())
    }

    pub async fn install(&self, launch: &Launch) -> Result<(), Failure> {
        if matches!(self.state("").await?, TaskState::Foreign) {
            return Err(Failure::Failed);
        }
        let sid = self.powershell("[Security.Principal.WindowsIdentity]::GetCurrent().User.Value").await?;
        let xml = task_for(self.spec, &sid, &self.launcher, &self.home, launch)?;
        if !std::fs::read(&self.launcher).is_ok_and(|old| old == LAUNCHER_BYTES) {
            replace_launcher(&self.launcher, LAUNCHER_BYTES)?;
        }
        let task_name = self.spec.task_name;
        let effect = format!(
            "if ((State) -eq 'foreign') {{ 'foreign'; exit 0 }};Register-ScheduledTask -TaskPath '\\' -TaskName '{task_name}' -Xml {} -Force | Out-Null;",
            literal(&xml)
        );
        if !matches!(self.state(&effect).await?, TaskState::Owned { .. }) {
            return Err(Failure::Failed);
        }
        Ok(())
    }

    pub async fn remove(&self) -> Result<(), Failure> {
        let task_name = self.spec.task_name;
        let effect = format!(
            "$s=State; if ($s -eq 'disabled' -or $s -like 'owned*') {{ Unregister-ScheduledTask -TaskPath '\\' -TaskName '{task_name}' -Confirm:$false }};"
        );
        match self.state(&effect).await? {
            TaskState::Owned { .. } | TaskState::Disabled => Err(Failure::Failed),
            TaskState::Absent => {
                let _ = std::fs::remove_file(&self.launcher);
                Ok(())
            }
            TaskState::Foreign => Ok(()),
        }
    }
}

enum TaskState {
    Owned { target: Option<PathBuf> },
    Disabled,
    Absent,
    Foreign,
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
}

fn split_windows_args(input: &str) -> Option<Vec<String>> {
    let mut args = Vec::new();
    let mut chars = input.chars().peekable();
    loop {
        while chars.peek().is_some_and(|c| c.is_whitespace()) {
            chars.next();
        }
        if chars.peek().is_none() {
            return Some(args);
        }
        let mut token = String::new();
        let mut in_quotes = false;
        while let Some(ch) = chars.next() {
            match ch {
                c if !in_quotes && c.is_whitespace() => break,
                '\\' => {
                    let mut slashes = 1usize;
                    while chars.peek() == Some(&'\\') {
                        chars.next();
                        slashes += 1;
                    }
                    if chars.peek() == Some(&'"') {
                        token.extend(std::iter::repeat_n('\\', slashes / 2));
                        if slashes % 2 == 1 {
                            chars.next();
                            token.push('"');
                        }
                    } else {
                        token.extend(std::iter::repeat_n('\\', slashes));
                    }
                }
                '"' => in_quotes = !in_quotes,
                other => token.push(other),
            }
        }
        if in_quotes {
            return None;
        }
        args.push(token);
    }
}

fn parse_task_target(arguments: &str, supervise: bool) -> Option<PathBuf> {
    let mut args = split_windows_args(arguments)?.into_iter();
    if supervise && args.next()? != "--supervise" {
        return None;
    }
    loop {
        match args.next()?.as_str() {
            "--env" => args.next()?,
            "--" => break,
            _ => return None,
        };
    }
    let path = PathBuf::from(args.next()?);
    path.is_absolute().then_some(path)
}

fn literal(text: &str) -> String {
    let mut output = String::from("'");
    for c in text.chars() {
        output.push(c);
        if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201a}' | '\u{201b}') {
            output.push(c);
        }
    }
    output.push('\'');
    output
}

fn argument(value: &str) -> String {
    if !value.is_empty() && !value.chars().any(|c| c.is_whitespace() || c == '"') {
        return value.to_owned();
    }
    let mut output = String::from("\"");
    let mut slash = 0;
    for c in value.chars() {
        if c == '\\' {
            slash += 1;
            continue;
        }
        output.extend(std::iter::repeat_n('\\', if c == '"' { 2 * slash + 1 } else { slash }));
        output.push(c);
        slash = 0;
    }
    output.extend(std::iter::repeat_n('\\', 2 * slash));
    output.push('"');
    output
}

/// The launcher's arguments: its mode, the variables of the started process, then the command.
fn task_words(spec: Spec, launch: &Launch) -> Vec<String> {
    let mut words = Vec::new();
    if spec.supervise {
        words.push("--supervise".to_owned());
    }
    for (name, value) in spec.env {
        words.extend(["--env".to_owned(), format!("{name}={value}")]);
    }
    words.extend(["--".to_owned(), launch.command.clone()]);
    words.extend(launch.args.iter().cloned());
    words
}

fn is_valid_windows_sid(sid: &str) -> bool {
    let Some(rest) = sid.strip_prefix("S-1-") else { return false };
    let mut parts = 0usize;
    for part in rest.split('-') {
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        parts += 1;
    }
    parts >= 2
}

fn task_for(spec: Spec, sid: &str, launcher: &Path, home: &Path, launch: &Launch) -> Result<String, Failure> {
    if !is_valid_windows_sid(sid) {
        return Err(Failure::Failed);
    }
    let words = task_words(spec, launch);
    if words.iter().any(|word| word.chars().any(char::is_control)) {
        return Err(Failure::Failed);
    }
    let xml = |text: &str| text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;");
    let args = words.iter().map(|word| argument(word)).collect::<Vec<_>>().join(" ");
    let launcher = xml(&launcher.to_string_lossy());
    let home = xml(&home.to_string_lossy());
    let args = xml(&args);
    let description = spec.description;
    Ok(format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo><Description>{description}</Description></RegistrationInfo>
  <Triggers><LogonTrigger><Enabled>true</Enabled><UserId>{sid}</UserId></LogonTrigger></Triggers>
  <Principals><Principal id="Author"><UserId>{sid}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>LeastPrivilege</RunLevel></Principal></Principals>
  <Settings><MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy><DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries><ExecutionTimeLimit>PT0S</ExecutionTimeLimit><Priority>4</Priority></Settings>
  <Actions Context="Author"><Exec><Command>{launcher}</Command><Arguments>{args}</Arguments><WorkingDirectory>{home}</WorkingDirectory></Exec></Actions>
</Task>
"#
    ))
}

#[tokio::test]
async fn regression_daemon_disabled_task_is_not_on() {
    let Some(root) = crate::opencode::regression_daemon::sandbox().await else { return };
    let mut owner = Owner::host_for(super::OPENCODE_SPEC).unwrap();
    owner.modules = root.join("Modules");
    let module = owner.modules.join("ScheduledTasks");
    std::fs::create_dir_all(&module).unwrap();
    std::fs::write(module.join("ScheduledTasks.psd1"), "@{RootModule='fake.psm1'; ModuleVersion='1.0'}").unwrap();
    for (description, state, expected) in [
        ("foreign", "Ready", false),
        (super::OPENCODE_SPEC.description, "Ready", true),
        (super::OPENCODE_SPEC.description, "Disabled", false),
    ] {
        std::fs::write(
            module.join("fake.psm1"),
            format!(
                "function Get-ScheduledTask {{
                    param($TaskPath,$TaskName,$ErrorAction)
                    [pscustomobject]@{{ Description='{description}'; State='{state}'; Settings=@{{Enabled=('{state}' -ne 'Disabled')}} }}
                }}"
            ),
        )
        .unwrap();
        assert_eq!(owner.installed().await.unwrap(), expected, "{description} {state}");
    }
}

#[test]
fn task_is_user_scoped_and_does_not_interpret_the_command() {
    let launch =
        Launch { command: r"C:\Code & Files\opencode.exe".into(), args: vec!["serve".into(), "--service".into()] };
    let artifact = task_for(
        super::OPENCODE_SPEC,
        "S-1-5-21-1234",
        Path::new(r"C:\Users\fixture\launcher.exe"),
        Path::new(r"C:\Users\fixture"),
        &launch,
    )
    .unwrap();
    let expected: serde_json::Value =
        serde_json::from_str(include_str!("../../tests/fixtures/login-start.json")).unwrap();
    assert_eq!(
        regex::Regex::new(r">\s+<").unwrap().replace_all(artifact.trim(), "><"),
        expected["windows"].as_str().unwrap()
    );
    assert!(task_for(super::OPENCODE_SPEC, "S-1-5-18", Path::new("x"), Path::new("y"), &launch).is_ok());
    for invalid_sid in ["not-a-sid", "S-1-5", "S-1-5-", "S-1--5", "S-1-5-21\n", "S-1-5-\u{0660}"] {
        assert!(
            task_for(super::OPENCODE_SPEC, invalid_sid, Path::new("x"), Path::new("y"), &launch).is_err(),
            "{invalid_sid:?} should fail"
        );
    }
    let broken = Launch { command: "C:\\a\nb.exe".into(), args: Vec::new() };
    assert!(task_for(super::OPENCODE_SPEC, "S-1-5-21-1234", Path::new("x"), Path::new("y"), &broken).is_err());
    assert_eq!(literal("a'’b"), "'a''’’b'");
}

#[test]
fn server_task_uses_supervised_launcher_and_desktop_daemon_flags() {
    let launch = super::server_launch_for(r"C:\Program Files\CodeNomad\codenomad-rs.exe");
    let artifact = task_for(
        super::SERVER_SPEC,
        "S-1-5-21-1234",
        Path::new(r"C:\Users\fixture\server-login-launcher.exe"),
        Path::new(r"C:\Users\fixture"),
        &launch,
    )
    .unwrap();
    assert!(artifact.contains("<Description>CodeNomad: start CodeNomad server at login</Description>"));
    assert!(artifact.contains(r#"--supervise -- &quot;C:\Program Files\CodeNomad\codenomad-rs.exe&quot; serve --desktop-daemon --host-from-config --start-opencode-on-boot"#));
}

#[test]
fn task_target_parser_handles_spaces_quotes_and_accents() {
    for raw in [
        r"C:\CodeNomad\codenomad-rs.exe",
        r"C:\Program Files\Café Nomad\v2\codenomad-rs.exe",
        r#"C:\Users\Élodie\dir with "quotes"\codenomad-rs.exe"#,
    ] {
        let launch = super::server_launch_for(raw);
        let args = ["--supervise", "--"]
            .into_iter()
            .chain(std::iter::once(launch.command.as_str()))
            .chain(launch.args.iter().map(String::as_str))
            .map(argument)
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(parse_task_target(&args, true).as_deref(), Some(Path::new(raw)));
        assert_eq!(parse_task_target(&format!("  {args}  "), true).as_deref(), Some(Path::new(raw)));
    }
    let spec = Spec {
        env: &[("CLI_CONFIG", r#"C:\Users\Élodie "é"\my config\config.yaml"#), ("CODENOMAD_UPDATE_CHANNEL", "work")],
        ..super::SERVER_SPEC
    };
    let own = r"C:\Program Files\Café Nomad\codenomad-rs.exe";
    let words = task_words(spec, &super::server_launch_for(own));
    let line = words.iter().map(|word| argument(word)).collect::<Vec<_>>().join(" ");
    assert_eq!(split_windows_args(&line), Some(words.clone()));
    assert_eq!(words[2], format!("CLI_CONFIG={}", spec.env[0].1));
    assert_eq!(parse_task_target(&line, true).as_deref(), Some(Path::new(own)));
    assert_eq!(parse_task_target(r#"--supervise -- "unterminated"#, true), None);
    assert_eq!(parse_task_target(r#"--wrong-prefix C:\CodeNomad\codenomad-rs.exe"#, true), None);
    assert_eq!(parse_task_target(r#"--supervise -- relative\codenomad-rs.exe"#, true), None);
    assert_eq!(parse_task_target("   ", true), None);
}

#[tokio::test]
async fn task_entry_reads_target_with_spaces_and_accents_in_single_probe() {
    let Some(root) = crate::opencode::regression_daemon::sandbox().await else { return };
    let mut owner = Owner::host_for(super::SERVER_SPEC).unwrap();
    owner.modules = root.join("Modules");
    let module = owner.modules.join("ScheduledTasks");
    std::fs::create_dir_all(&module).unwrap();
    std::fs::write(module.join("ScheduledTasks.psd1"), "@{RootModule='fake.psm1'; ModuleVersion='1.0'}").unwrap();
    let expected = r"C:\Program Files\Café Nomad\codenomad-rs.exe";
    let args = format!(r#"--supervise -- "{expected}" serve --desktop-daemon"#);
    let desc = super::SERVER_SPEC.description;
    // Windows PowerShell 5.1 reads UTF-8 module files reliably with a BOM.
    std::fs::write(
        module.join("fake.psm1"),
        format!(
            "\u{feff}function Get-ScheduledTask {{
                param($TaskPath,$TaskName,$ErrorAction)
                [pscustomobject]@{{
                    Description={desc_lit};
                    State='Ready';
                    Settings=@{{Enabled=$true}};
                    Actions=@([pscustomobject]@{{ Arguments={args_lit} }})
                }}
            }}",
            desc_lit = literal(desc),
            args_lit = literal(&args),
        ),
    )
    .unwrap();
    assert_eq!(owner.entry().await.unwrap(), InstalledEntry::Owned { target: Some(PathBuf::from(expected)) });
}

#[tokio::test]
async fn install_and_remove_act_on_an_owned_task_and_leave_a_foreign_one() {
    let Some(root) = crate::opencode::regression_daemon::sandbox().await else { return };
    // A task name, launcher and task store of the test's own: nothing here can reach a real entry.
    let spec = Spec { task_name: "CodeNomad-Test-Login", ..super::SERVER_SPEC };
    let mut owner = Owner::host_for(spec).unwrap();
    owner.modules = root.join("Modules");
    owner.launcher = root.join("launcher").join("launcher.exe");
    let module = owner.modules.join("ScheduledTasks");
    std::fs::create_dir_all(&module).unwrap();
    std::fs::write(module.join("ScheduledTasks.psd1"), "@{RootModule='fake.psm1'; ModuleVersion='1.0'}").unwrap();
    let task = root.join("task.txt");
    std::fs::write(
        module.join("fake.psm1"),
        format!(
            "\u{feff}$file = {file}
            function Get-ScheduledTask {{
                param($TaskPath,$TaskName,$ErrorAction)
                if (![IO.File]::Exists($file)) {{
                    throw [Management.Automation.ErrorRecord]::new([Exception]::new('none'),'none','ObjectNotFound',$null)
                }}
                $description,$arguments = [IO.File]::ReadAllLines($file)
                [pscustomobject]@{{ Description=$description; State='Ready'; Settings=@{{Enabled=$true}}
                    Actions=@([pscustomobject]@{{ Arguments=$arguments }}) }}
            }}
            function Register-ScheduledTask {{
                param($TaskPath,$TaskName,$Xml,[switch]$Force)
                $task = ([xml]$Xml).Task
                [IO.File]::WriteAllLines($file, [string[]]@($task.RegistrationInfo.Description, $task.Actions.Exec.Arguments))
            }}
            function Unregister-ScheduledTask {{
                param($TaskPath,$TaskName,[switch]$Confirm)
                [IO.File]::Delete($file)
            }}",
            file = literal(&task.to_string_lossy()),
        ),
    )
    .unwrap();
    let seed = |description: &str| {
        std::fs::write(&task, format!("{description}\n--supervise -- C:\\Other\\codenomad-rs.exe serve\n")).unwrap();
    };
    let own = r"C:\Program Files\Café Nomad\codenomad-rs.exe";
    let launch = super::server_launch_for(own);

    // Turning the option on takes over another copy's entry.
    seed(spec.description);
    owner.install(&launch).await.unwrap();
    assert_eq!(owner.entry().await.unwrap(), InstalledEntry::Owned { target: Some(PathBuf::from(own)) });

    // Turning it off unregisters the task and drops the launcher.
    assert!(owner.launcher.is_file());
    owner.remove().await.unwrap();
    assert!(!task.exists());
    assert!(!owner.launcher.exists());

    // A task someone else owns is neither replaced nor removed.
    seed("foreign");
    let foreign = std::fs::read(&task).unwrap();
    assert_eq!(owner.install(&launch).await, Err(Failure::Failed));
    owner.remove().await.unwrap();
    assert_eq!(std::fs::read(&task).unwrap(), foreign);
}

#[test]
fn wsl_uses_an_explicit_distro_and_executable_without_a_shell() {
    let launch = wsl_launch(r"\\wsl.localhost\Fixture distro\home\user\opencode").unwrap();
    assert!(launch.command.ends_with(r"System32\wsl.exe"));
    assert_eq!(
        launch.args,
        ["--distribution", "Fixture distro", "--exec", "/home/user/opencode", "serve", "--service"]
    );
    assert_eq!(wsl_launch(r"\\wsl.localhost\Fixture distro").err(), Some(Failure::Unsupported));
}

#[test]
fn embedded_launcher_uses_the_gui_subsystem() {
    let pe = u32::from_le_bytes(LAUNCHER_BYTES[0x3c..0x40].try_into().unwrap()) as usize;
    assert_eq!(&LAUNCHER_BYTES[pe..pe + 4], b"PE\0\0");
    assert_eq!(&LAUNCHER_BYTES[pe + 0x5c..pe + 0x5e], &2u16.to_le_bytes());
}

#[test]
fn launcher_stub_child() {
    use std::io::Write;
    let Some(state_path) = std::env::var_os("CNRS_LAUNCHER_STUB_STATE") else { return };
    let path = PathBuf::from(state_path);
    let run = std::fs::read_to_string(&path).unwrap_or_default().lines().count() + 1;
    let supervised = std::env::var("CNRS_SUPERVISED_LAUNCHER").unwrap_or_else(|_| "-".into());
    let mut file = std::fs::OpenOptions::new().create(true).append(true).open(&path).unwrap();
    writeln!(file, "run={run} supervised={supervised}").unwrap();
    drop(file); // `exit` runs no destructor, and the parent test removes this folder.
    // Six restart requests in a row, one more than `MAX_QUICK_CRASHES`, then a clean exit.
    std::process::exit(if run <= 6 { 75 } else { 0 });
}

#[test]
fn supervised_launcher_restarts_immediately_on_75_and_exits_on_0() {
    use std::{os::windows::process::CommandExt, process::Command, time::Instant};
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let dir = crate::shared::test_dir("windows-launcher-supervise");
    let launcher = dir.join("server-login-launcher.exe");
    std::fs::write(&launcher, LAUNCHER_BYTES).unwrap();
    let stub = std::env::current_exe().unwrap();

    // 1. Supervised mode: 6 immediate restarts on exit 75, then clean exit 0.
    let state = dir.join("runs.txt");
    let started = Instant::now();
    let status = Command::new(&launcher)
        .args([
            "--supervise",
            "--",
            stub.to_str().unwrap(),
            "--exact",
            "opencode::login_start::platform::launcher_stub_child",
            "--nocapture",
        ])
        .env("CNRS_LAUNCHER_STUB_STATE", &state)
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .unwrap();
    let elapsed = started.elapsed();
    assert!(status.success(), "launcher must exit 0 once child exits 0, got {status:?}");
    assert!(elapsed < std::time::Duration::from_secs(10), "exit 75 must not sleep crash backoff (took {elapsed:?})");
    let lines: Vec<String> = std::fs::read_to_string(&state).unwrap().lines().map(str::to_owned).collect();
    assert_eq!(lines.len(), 7, "expected 6 restarts + 1 final run, got {lines:?}");
    assert!(lines.iter().all(|line| line.ends_with(" supervised=1")), "{lines:?}");

    // 2. One-shot mode: must never set CNRS_SUPERVISED_LAUNCHER.
    let oneshot_state = dir.join("oneshot.txt");
    let oneshot_status = Command::new(&launcher)
        .args(["--", stub.to_str().unwrap(), "--exact", "opencode::login_start::platform::launcher_stub_child"])
        .env("CNRS_LAUNCHER_STUB_STATE", &oneshot_state)
        .env("CNRS_SUPERVISED_LAUNCHER", "1")
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .unwrap();
    assert!(oneshot_status.success());
    let deadline = Instant::now() + std::time::Duration::from_secs(5);
    let oneshot_text = loop {
        if let Ok(text) = std::fs::read_to_string(&oneshot_state)
            && text.ends_with('\n')
        {
            break text;
        }
        assert!(Instant::now() < deadline, "one-shot stub did not write state");
        std::thread::sleep(std::time::Duration::from_millis(25));
    };
    assert_eq!(oneshot_text.trim(), "run=1 supervised=-");

    let _ = std::fs::remove_dir_all(&dir);
}

fn replace_launcher(target: &Path, bytes: &[u8]) -> Result<(), Failure> {
    if let Some(dir) = target.parent()
        && let Ok(entries) = std::fs::read_dir(dir)
    {
        for entry in entries.flatten() {
            let name = entry.file_name();
            if name.to_string_lossy().contains(".old.") {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    if install_file(target, bytes).is_ok() {
        return Ok(());
    }
    // Supervised launchers stay resident while the server runs; NTFS allows renaming
    // a running executable aside before placing the updated copy, with rollback on failure.
    let dir = target.parent().ok_or(Failure::Failed)?;
    let stem = target.file_name().and_then(|n| n.to_str()).unwrap_or("launcher.exe");
    let backup = dir.join(format!("{stem}.old.{}", uuid::Uuid::new_v4()));
    std::fs::rename(target, &backup).map_err(|_| Failure::Failed)?;
    match install_file(target, bytes) {
        Ok(()) => {
            let _ = std::fs::remove_file(&backup);
            Ok(())
        }
        Err(err) => {
            let _ = std::fs::rename(&backup, target);
            Err(err)
        }
    }
}
