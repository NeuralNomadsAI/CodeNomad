use super::{Failure, Launch, Spec, command, install_file};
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

    async fn state(&self, effect: &str) -> Result<&'static str, Failure> {
        let task_name = self.spec.task_name;
        let description = self.spec.description;
        let script = format!(
            "function State {{
                try {{ $t=Get-ScheduledTask -TaskPath '\\' -TaskName '{task_name}' -ErrorAction Stop }}
                catch {{ if ($_.CategoryInfo.Category -ne 'ObjectNotFound') {{ throw }}; return 'absent' }}
                if ($t.Description -cne '{description}') {{ return 'foreign' }}
                if (!$t.Settings.Enabled -or [string]$t.State -eq 'Disabled') {{ return 'disabled' }}
                'owned'
            }};{effect}State"
        );
        match self.powershell(&script).await?.as_str() {
            "owned" => Ok("owned"),
            "disabled" => Ok("disabled"),
            "absent" => Ok("absent"),
            "foreign" => Ok("foreign"),
            _ => Err(Failure::Failed),
        }
    }

    pub async fn installed(&self) -> Result<bool, Failure> {
        Ok(self.state("").await? == "owned")
    }

    pub async fn install(&self, launch: &Launch) -> Result<(), Failure> {
        if self.state("").await? == "foreign" {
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
        if self.state(&effect).await? != "owned" {
            return Err(Failure::Failed);
        }
        Ok(())
    }

    pub async fn remove(&self) -> Result<(), Failure> {
        let task_name = self.spec.task_name;
        let effect = format!(
            "if ((State) -in 'owned','disabled') {{ Unregister-ScheduledTask -TaskPath '\\' -TaskName '{task_name}' -Confirm:$false }};"
        );
        match self.state(&effect).await? {
            "owned" | "disabled" => Err(Failure::Failed),
            "absent" => {
                let _ = std::fs::remove_file(&self.launcher);
                Ok(())
            }
            _ => Ok(()),
        }
    }
}

impl super::LoginOwner for Owner {
    async fn is_installed(&self) -> Result<bool, Failure> {
        self.installed().await
    }

    async fn install_launch(&self, launch: &Launch) -> Result<(), Failure> {
        self.install(launch).await
    }

    async fn remove_owned(&self) -> Result<(), Failure> {
        self.remove().await
    }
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

fn task_for(spec: Spec, sid: &str, launcher: &Path, home: &Path, launch: &Launch) -> Result<String, Failure> {
    let sid_pattern = regex::Regex::new(r"^S-1-\d+(?:-\d+)+$").unwrap();
    if !sid_pattern.is_match(sid) || !sid.is_ascii() {
        return Err(Failure::Failed);
    }
    let xml = |text: &str| text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;");
    let prefix: &[&str] = if spec.supervise { &["--supervise", "--"] } else { &["--"] };
    let args = prefix
        .iter()
        .copied()
        .chain(std::iter::once(launch.command.as_str()))
        .chain(launch.args.iter().map(String::as_str))
        .map(argument)
        .collect::<Vec<_>>()
        .join(" ");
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
    assert!(task_for(super::OPENCODE_SPEC, "not-a-sid", Path::new("x"), Path::new("y"), &launch,).is_err());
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
