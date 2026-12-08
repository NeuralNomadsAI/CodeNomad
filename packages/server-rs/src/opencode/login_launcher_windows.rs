#![windows_subsystem = "windows"]

use std::{
    ffi::OsStr,
    os::windows::process::CommandExt,
    path::Path,
    process::{Command, ExitCode, Stdio},
};

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(OsStr::new("--")) {
        return ExitCode::FAILURE;
    }
    let Some(program) = args.next() else { return ExitCode::FAILURE };
    let path = Path::new(&program);
    if !path.is_absolute() || !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("exe")) {
        return ExitCode::FAILURE;
    }
    // The scheduler action exits as soon as the console-free daemon is launched.
    let started = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(0x0800_0000)
        .spawn();
    if started.is_ok() { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}
