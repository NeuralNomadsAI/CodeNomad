use std::os::unix::fs::PermissionsExt;

fn has_binary(name: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path).any(|dir| {
        std::fs::metadata(dir.join(name))
            .is_ok_and(|m| m.is_file() && (m.permissions().mode() & 0o111 != 0))
    })
}

pub(super) fn record_cmd(rate: u32) -> Option<(&'static str, Vec<String>)> {
    let rate_str = rate.to_string();
    #[cfg(target_os = "macos")]
    if has_binary("rec") {
        return Some((
            "rec",
            vec![
                "-q".into(),
                "-t".into(),
                "raw".into(),
                "-b".into(),
                "16".into(),
                "-e".into(),
                "signed-integer".into(),
                "-c".into(),
                "1".into(),
                "-r".into(),
                rate_str,
                "-".into(),
            ],
        ));
    }
    #[cfg(not(target_os = "macos"))]
    {
        if has_binary("parec") {
            return Some((
                "parec",
                vec![
                    "--format=s16le".into(),
                    format!("--rate={rate_str}"),
                    "--channels=1".into(),
                    "--latency-msec=40".into(),
                    "--raw".into(),
                ],
            ));
        }
        if has_binary("pw-record") {
            return Some((
                "pw-record",
                vec![
                    "--latency".into(),
                    "40ms".into(),
                    "--format".into(),
                    "s16".into(),
                    "--rate".into(),
                    rate_str,
                    "--channels".into(),
                    "1".into(),
                    "-".into(),
                ],
            ));
        }
        if has_binary("arecord") {
            return Some((
                "arecord",
                vec![
                    "-q".into(),
                    "-f".into(),
                    "S16_LE".into(),
                    "-r".into(),
                    rate_str,
                    "-c".into(),
                    "1".into(),
                    "-t".into(),
                    "raw".into(),
                    "-".into(),
                ],
            ));
        }
    }
    None
}

pub(super) fn play_cmd(rate: u32) -> Option<(&'static str, Vec<String>)> {
    let rate_str = rate.to_string();
    if has_binary("play") {
        return Some((
            "play",
            vec![
                "-q".into(),
                "-t".into(),
                "raw".into(),
                "-b".into(),
                "16".into(),
                "-e".into(),
                "signed-integer".into(),
                "-c".into(),
                "1".into(),
                "-r".into(),
                rate_str,
                "-".into(),
            ],
        ));
    }
    if has_binary("paplay") {
        return Some((
            "paplay",
            vec![
                "--raw".into(),
                "--latency-msec=80".into(),
                "--format=s16le".into(),
                format!("--rate={rate_str}"),
                "--channels=1".into(),
            ],
        ));
    }
    if has_binary("pw-play") {
        return Some((
            "pw-play",
            vec![
                "--latency".into(),
                "80ms".into(),
                "--format".into(),
                "s16".into(),
                "--rate".into(),
                rate_str,
                "--channels".into(),
                "1".into(),
                "-".into(),
            ],
        ));
    }
    if has_binary("aplay") {
        return Some((
            "aplay",
            vec![
                "-q".into(),
                "-f".into(),
                "S16_LE".into(),
                "-r".into(),
                rate_str,
                "-c".into(),
                "1".into(),
                "-t".into(),
                "raw".into(),
                "-".into(),
            ],
        ));
    }
    None
}

#[cfg(not(test))]
pub(in crate::platform::speech::live_audio) fn available() -> bool {
    static AVAILABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *AVAILABLE.get_or_init(|| record_cmd(16_000).is_some() && play_cmd(24_000).is_some())
}
