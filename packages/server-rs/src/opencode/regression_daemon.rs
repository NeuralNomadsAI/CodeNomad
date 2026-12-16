//! Run the calling test with a private home, npm prefix and PATH, without changing
//! the process-wide environment of any concurrent test.
use std::{env, fs, path::PathBuf};

pub(super) async fn sandbox() -> Option<PathBuf> {
    let thread = std::thread::current();
    let test = thread.name().unwrap();
    let name = "CNRS_TEST_DAEMON_CASE";
    if env::var(name).as_deref() == Ok(test) {
        return Some(env::current_dir().unwrap());
    }
    let root = crate::shared::test_dir("daemon-case");
    let prefix = root.join("prefix");
    let bin = if cfg!(windows) { prefix.clone() } else { prefix.join("bin") };
    fs::create_dir_all(&bin).unwrap();
    fs::write(root.join(".npmrc"), "@opencode:registry=http://127.0.0.1:0/\n").unwrap();
    let mut child = tokio::process::Command::new(env::current_exe().unwrap());
    child
        .env_clear()
        .current_dir(&root)
        .args(["--exact", test, "--nocapture"])
        .env(name, test)
        .env("NPM_CONFIG_PREFIX", &prefix)
        .env("CNRS_FIXTURE_NO_USER_PATH", "1")
        .env("NPM_CONFIG_USERCONFIG", root.join(".npmrc"))
        .env("NPM_CONFIG_GLOBALCONFIG", root.join("global.npmrc"))
        .kill_on_drop(true);
    for key in ["HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA", "TMP", "TEMP", "TMPDIR"] {
        child.env(key, &root);
    }
    #[cfg(windows)]
    {
        let system = PathBuf::from(env::var_os("SystemRoot").unwrap());
        let tools = system.join("System32");
        child
            .creation_flags(0x0800_0000)
            .env("SystemRoot", &system)
            .env("WINDIR", &system)
            .env("COMSPEC", tools.join("cmd.exe"))
            .env("PATH", &bin)
            .env("PATHEXT", ".EXE;.CMD;.BAT");
    }
    #[cfg(unix)]
    child.env("PATH", env::join_paths([bin.as_path(), "/bin".as_ref(), "/usr/bin".as_ref()]).unwrap());
    let output = crate::shared::test_child_output(&mut child).await.unwrap();
    fs::remove_dir_all(&root).unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    None
}
