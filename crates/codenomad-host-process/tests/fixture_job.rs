use std::{fs, path::PathBuf, process::Command};

struct Trial(PathBuf);
impl Drop for Trial {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn supervisor_requires_an_explicit_pid_file_to_be_published() {
    let root = std::env::temp_dir().join(format!("trial-fixture-job-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let trial = Trial(root);
    let launch = |name: &str| {
        let mut job = Command::new(env!("CARGO_BIN_EXE_codenomad-fixture-job"));
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            job.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
        }
        job.current_dir(&trial.0)
            .env_clear()
            .env("CODENOMAD_PROFILE", "trial-fixture-job")
            .env(
                "CODENOMAD_FIXTURE_PARENT_PID",
                std::process::id().to_string(),
            )
            .arg("--pid-file")
            .arg(name)
            .arg(std::env::current_exe().unwrap())
            .arg("--list")
            .output()
            .unwrap()
    };

    let success = launch("pid");
    assert!(success.status.success());
    assert!(!success.stdout.is_empty());
    let pid = fs::read_to_string(trial.0.join("pid")).unwrap();
    let value = pid.trim().strip_prefix("CODENOMAD_FIXTURE_PID=").unwrap();
    assert!(value.parse::<u32>().unwrap() > 0);

    fs::create_dir(trial.0.join("directory")).unwrap();
    for path in ["absent/pid", "directory"] {
        let failed = launch(path);
        assert!(!failed.status.success(), "reported success for {path}");
        assert!(String::from_utf8_lossy(&failed.stderr).contains("--pid-file"));
        assert!(!trial.0.join(format!("{path}.tmp")).exists());
        #[cfg(windows)]
        assert!(failed.stdout.is_empty(), "resumed an unpublished fixture");
    }
}
