#![windows_subsystem = "windows"]

use std::{
    ffi::{OsStr, OsString},
    os::windows::process::CommandExt,
    path::Path,
    process::{Command, ExitCode, Stdio},
    thread,
    time::{Duration, Instant},
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const INITIAL_BACKOFF: Duration = Duration::from_secs(2);
const MAX_BACKOFF: Duration = Duration::from_secs(30);
const HEALTHY_RUN: Duration = Duration::from_secs(60);
const QUICK_CRASH_WINDOW: Duration = Duration::from_secs(10);
const MAX_QUICK_CRASHES: u32 = 5;
const RESTART_EXIT_CODE: i32 = 75;
const SUPERVISED_ENV: &str = "CNRS_SUPERVISED_LAUNCHER";

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let first = args.next();
    let mut variables: Vec<(String, String)> = Vec::new();
    let supervise = if first.as_deref() == Some(OsStr::new("--supervise")) {
        // `--env NAME=VALUE` pairs for the started process, up to `--`.
        loop {
            match args.next() {
                Some(arg) if arg == OsStr::new("--") => break,
                Some(arg) if arg == OsStr::new("--env") => {
                    let pair = args.next();
                    let Some((name, value)) = pair.as_deref().and_then(OsStr::to_str).and_then(|p| p.split_once('='))
                    else {
                        return ExitCode::FAILURE;
                    };
                    variables.push((name.to_owned(), value.to_owned()));
                }
                _ => return ExitCode::FAILURE,
            }
        }
        true
    } else if first.as_deref() == Some(OsStr::new("--")) {
        false
    } else {
        return ExitCode::FAILURE;
    };
    let Some(program) = args.next() else { return ExitCode::FAILURE };
    let path = Path::new(&program);
    if !path.is_absolute() || !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("exe")) {
        return ExitCode::FAILURE;
    }
    let child_args: Vec<OsString> = args.collect();
    if !supervise {
        // One-shot mode: exit as soon as the console-free daemon is launched.
        return if spawn_hidden(&program, &child_args, &variables, false).is_ok() {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }

    // Supervised crash-recovery mode: restart at once on exit code 75 (requested restart) and on
    // unexpected non-zero exit with bounded backoff; exit cleanly on exit code 0 (Quit completely,
    // update, sign-out). No Job Object is assigned so independent processes such as the shared
    // OpenCode daemon survive launcher exit.
    let mut backoff = INITIAL_BACKOFF;
    let mut quick_crashes = 0u32;
    loop {
        let started = Instant::now();
        let code = spawn_hidden(&program, &child_args, &variables, true).and_then(|mut child| child.wait()).ok();
        let code = code.and_then(|status| status.code());
        if code == Some(0) {
            return ExitCode::SUCCESS;
        }
        if code == Some(RESTART_EXIT_CODE) {
            backoff = INITIAL_BACKOFF;
            continue;
        }
        let elapsed = started.elapsed();
        if elapsed >= HEALTHY_RUN {
            quick_crashes = 0;
            backoff = INITIAL_BACKOFF;
        } else if elapsed < QUICK_CRASH_WINDOW {
            quick_crashes += 1;
            if quick_crashes >= MAX_QUICK_CRASHES {
                return ExitCode::FAILURE;
            }
        }
        thread::sleep(backoff);
        backoff = (backoff * 2).min(MAX_BACKOFF);
    }
}

fn spawn_hidden(
    program: &OsStr,
    args: &[OsString],
    variables: &[(String, String)],
    supervised: bool,
) -> std::io::Result<std::process::Child> {
    let mut command = Command::new(program);
    command.args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    command.envs(variables.iter().map(|(name, value)| (name, value)));
    if supervised {
        command.env(SUPERVISED_ENV, "1");
    } else {
        command.env_remove(SUPERVISED_ENV);
    }
    command.creation_flags(CREATE_NO_WINDOW).spawn()
}
