//! The `espeak-ng` installed on the computer, run once per text. Nothing is bundled.
use std::{
    io::{Read, Write},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use super::Spoken;
use crate::platform::speech::{DeviceCheck, has_binary, wav};

const PROGRAM: &str = "espeak-ng";
/// A synthesis that takes longer is given up.
const LIMIT: Duration = Duration::from_secs(30);

pub(super) fn available() -> bool {
    static LAST: DeviceCheck = DeviceCheck::new();
    LAST.get(|| has_binary(PROGRAM))
}

pub(super) fn synthesize(
    text: &str,
    language: Option<&str>,
    cancelled: &dyn Fn() -> bool,
) -> Option<Spoken> {
    let started = Instant::now();
    let stopped = || cancelled() || started.elapsed() > LIMIT;
    // `[[` would be read as phoneme codes.
    let text = text.replace('[', "[ ");
    let locale = language.map(str::to_owned).or_else(sys_locale::get_locale);
    let voice = voice(&locale.unwrap_or_default());
    let args = ["--stdin", "--stdout", "-b", "1", "-v", voice.as_str()];
    // Without a voice of that language, the default one reads.
    let bytes = run(PROGRAM, &args, &text, &stopped)
        .or_else(|| run(PROGRAM, &args[..4], &text, &stopped))?;
    let wav = wav::parse_pcm16_wav(&bytes)?;
    (wav.channels == 1).then_some(Spoken {
        sample_rate: wav.sample_rate,
        pcm: wav.pcm,
    })
}

/// espeak-ng's name for the voice of a locale such as `fr-FR` or `zh-Hans`.
fn voice(locale: &str) -> String {
    let locale = locale.split(['.', '@']).next().unwrap_or_default();
    let tag = locale.to_ascii_lowercase().replace('_', "-");
    match tag.split('-').next().unwrap_or_default() {
        "zh" => "cmn".into(),
        "pt" if tag == "pt-br" => "pt-br".into(),
        primary => primary.into(),
    }
}

/// What `program` writes when fed `text` on its standard input; `None` when it fails or is stopped.
fn run(program: &str, args: &[&str], text: &str, stopped: &dyn Fn() -> bool) -> Option<Vec<u8>> {
    if stopped() {
        return None;
    }
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut input = child.stdin.take()?;
    let mut output = child.stdout.take()?;
    // espeak-ng 1.51 replaces the last byte it reads with the end of its string.
    let text = format!("{text}\n");
    // Both pipes move while this thread watches for the end.
    let writer = thread::spawn(move || input.write_all(text.as_bytes()));
    let reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        output.read_to_end(&mut bytes).map(|_| bytes)
    });
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if !stopped() => thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    writer.join().ok()?.ok()?;
    let bytes = reader.join().ok()?.ok()?;
    status.success().then_some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_text_goes_to_standard_input_and_a_failure_gives_nothing() {
        let never = || false;
        assert_eq!(run("cat", &[], "hé", &never), Some("hé\n".into()));
        assert_eq!(run("false", &[], "text", &never), None);
        assert_eq!(run("codenomad-no-such-program", &[], "text", &never), None);
    }

    #[test]
    fn a_cancelled_synthesis_stops_the_program() {
        let started = Instant::now();
        let cancelled = || started.elapsed() > Duration::from_millis(50);
        assert_eq!(run("sleep", &["30"], "text", &cancelled), None);
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn app_locales_name_espeak_voices() {
        for (locale, name) in [
            ("fr-FR", "fr"),
            ("zh-Hans", "cmn"),
            ("pt_BR.UTF-8", "pt-br"),
        ] {
            assert_eq!(voice(locale), name);
        }
    }
}
