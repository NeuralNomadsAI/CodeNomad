use super::*;

const STEP: Duration = Duration::from_millis(100);

/// Noise whose loudness moves like syllables.
fn voice(rate: u32, seconds: u32, mut seed: u32) -> Vec<i16> {
    let mut last = 0.0f32;
    (0..rate * seconds)
        .map(|i| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            last = last * 0.8 + (seed as f32 / u32::MAX as f32 - 0.5) * 0.4;
            let syllable = (i as f32 / rate as f32 * 4.0 * std::f32::consts::TAU).sin();
            (last * syllable.max(0.0) * 20_000.0) as i16
        })
        .collect()
}

fn bytes(samples: &[i16]) -> Vec<u8> {
    samples.iter().flat_map(|s| s.to_le_bytes()).collect()
}

fn rms(samples: impl Iterator<Item = i16>) -> f64 {
    let (sum, count) = samples.fold((0.0, 0u32), |(sum, count), s| {
        (sum + f64::from(s) * f64::from(s), count + 1)
    });
    (sum / f64::from(count.max(1))).sqrt()
}

/// The speaker reaches the microphone at 40 % of its level.
const LOUDSPEAKER: Option<f32> = Some(0.4);
const HEADSET: Option<f32> = Some(0.0);

/// Runs a call where the `assistant`, if it speaks, reaches the microphone `delay_ms` later at
/// that level, and the user speaks from the second `user`. Returns the loudness of the
/// microphone and of the cleaned audio over the two seconds that follow `measured`.
fn call(assistant: Option<f32>, user: Option<u32>, measured: usize, delay_ms: u32) -> (f64, f64) {
    const SECONDS: u32 = 8;
    let (input, output) = (16_000, 24_000);
    let spoken = voice(output, SECONDS, 7);
    let said = voice(input, SECONDS, 99);
    let echo = Echo::new(input, output);
    let mut echo = echo.state();
    let t0 = Duration::from_secs(1);
    let (mut mic, mut clean) = (Vec::new(), Vec::new());
    for step in 0..SECONDS * 10 {
        // The provider sends 200 ms at once, ahead of the playback.
        if assistant.is_some() && step.is_multiple_of(2) {
            let from = (step * output / 10) as usize;
            let chunk = &spoken[from..from + output as usize / 5];
            echo.play(&bytes(chunk), t0 + STEP * step);
        }
        let heard: Vec<i16> = (0..input / 10)
            .map(|i| {
                let at = step * input / 10 + i;
                let back = at.checked_sub(input * delay_ms / 1000);
                let echo = back.zip(assistant).map_or(0.0, |(at, level)| {
                    f32::from(spoken[(at * output / input) as usize]) * level
                });
                let speaks = user.is_some_and(|from| at >= from * input);
                let own = if speaks { said[at as usize] } else { 0 };
                echo as i16 + own
            })
            .collect();
        clean.extend(echo.hear(&bytes(&heard), false, t0 + STEP * (step + 1)));
        mic.extend(heard);
    }
    let (from, to) = (input as usize * measured, input as usize * (measured + 2));
    (
        rms(mic[from..to].iter().copied()),
        rms(samples(&clean[from * 2..to * 2])),
    )
}

#[test]
fn the_assistant_is_not_heard_through_the_microphone() {
    for from in [0, 6] {
        let (mic, clean) = call(LOUDSPEAKER, None, from, 130);
        assert!(clean < mic * 0.1, "{from} s: {mic:.0}, left {clean:.0}");
    }
}

#[test]
fn long_delay_echo_is_cancelled() {
    let (mic, clean) = call(LOUDSPEAKER, None, 2, 600);
    assert!(clean < mic * 0.1, "600 ms: {mic:.0}, left {clean:.0}");
}

#[test]
fn resampled_capture_cancels_echo() {
    const SECONDS: u32 = 6;
    let (cap_in, cap_out, output) = (24_000, 16_000, 24_000);
    let spoken = voice(output, SECONDS, 17);
    let echo = Echo::new_resampled(cap_in, cap_out, output);
    let t0 = Duration::from_secs(1);
    let mut played_end = 0usize;
    let (mut cursor, mut mic, mut clean) = (0usize, Vec::new(), Vec::new());
    while cursor + 2048 <= spoken.len() {
        let now = t0 + Duration::from_secs_f64((cursor + 2048) as f64 / f64::from(cap_in));
        while played_end < spoken.len()
            && played_end as f64 / f64::from(output)
                <= (cursor + 2048) as f64 / f64::from(cap_in) + 0.2
        {
            let end = (played_end + 4800).min(spoken.len());
            let start_at = t0 + Duration::from_secs_f64(played_end as f64 / f64::from(output));
            echo.play_at(&bytes(&spoken[played_end..end]), start_at);
            played_end = end;
        }
        let delay = (cap_in * 130 / 1000) as usize;
        let heard: Vec<i16> = (cursor..cursor + 2048)
            .map(|i| {
                i.checked_sub(delay)
                    .map_or(0, |at| (f32::from(spoken[at]) * 0.4) as i16)
            })
            .collect();
        clean.extend(echo.hear_at(&bytes(&heard), false, now));
        mic.extend(heard);
        cursor += 2048;
    }
    let mic_rms = rms(mic[cap_in as usize * 2..].iter().copied());
    let clean_rms = rms(samples(&clean[cap_out as usize * 4..]));
    assert!(
        clean_rms < mic_rms * 0.1,
        "resampled: {mic_rms:.0}, left {clean_rms:.0}"
    );
}

#[test]
fn the_user_is_still_heard_alone_and_over_the_assistant() {
    let (mic, clean) = call(None, Some(0), 6, 130);
    assert!(clean > mic * 0.7, "alone: {mic:.0}, kept {clean:.0}");
    let (_, clean) = call(LOUDSPEAKER, Some(0), 6, 130);
    assert!(
        clean > mic * 0.4,
        "over the assistant: {mic:.0}, kept {clean:.0}"
    );
}

#[test]
fn a_headset_user_is_heard_over_the_assistant_after_four_seconds() {
    for from in [0, 2, 4] {
        let (mic, clean) = call(HEADSET, Some(from), 4, 130);
        assert!(clean > mic * 0.7, "{from} s: {mic:.0}, kept {clean:.0}");
    }
}

#[test]
fn audio_dropped_by_an_interruption_is_no_longer_expected() {
    let echo = Echo::new(16_000, 24_000);
    let mut echo = echo.state();
    let t0 = Duration::from_secs(1);
    echo.play(&bytes(&[1; 24_000]), t0);
    echo.flush(t0 + STEP);
    assert_eq!(echo.playing.len(), 2_400);
}

#[test]
fn microphone_bursts_do_not_move_the_clock() {
    let echo = Echo::new(16_000, 24_000);
    let mut echo = echo.state();
    let (t0, half) = (Duration::from_secs(1), STEP / 2);
    echo.captured(half, t0);
    for burst in 1..20 {
        let now = t0 + STEP * burst;
        let first = echo.captured(half, now);
        let second = echo.captured(half, now);
        assert!(now - first >= STEP - 2 * FRAME / 10, "{:?}", now - first);
        assert_eq!(now - second, half);
    }
}

#[test]
fn a_microphone_that_starts_late_or_stalls_catches_up_with_the_speaker() {
    let echo = Echo::new(16_000, 24_000);
    let mut echo = echo.state();
    let t0 = Duration::from_secs(1);
    // Each sample holds the millisecond at which it plays.
    let spoken: Vec<i16> = (0..48_000).map(|i| (i / 24) as i16).collect();
    echo.play(&bytes(&spoken), t0);
    for now in [500, 600, 1_500] {
        echo.hear(&bytes(&[0; 1_600]), false, t0 + Duration::from_millis(now));
        assert_eq!(echo.playing.front(), Some(&(now as i16)));
    }
}

#[test]
fn a_late_arrival_leaves_no_lasting_shift() {
    let echo = Echo::new(16_000, 24_000);
    let mut echo = echo.state();
    let t0 = Duration::from_secs(1);
    let spoken: Vec<i16> = (0..480_000).map(|i| (i / 24) as i16).collect();
    echo.play(&bytes(&spoken), t0);
    echo.hear(&bytes(&[0; 1_600]), false, t0 + STEP);
    for step in 0..=120 {
        let now = t0 + Duration::from_millis(280) + STEP * step;
        echo.hear(&bytes(&[0; 1_600]), false, now);
    }
    let front = echo.playing.front().copied().unwrap_or_default();
    assert!((12_260..=12_300).contains(&front), "{front}");
}

#[test]
fn a_partial_frame_said_while_muted_is_erased() {
    let echo = Echo::new(16_000, 24_000);
    let mut echo = echo.state();
    assert!(
        echo.hear(&bytes(&[900; 100]), true, Duration::from_secs(1))
            .is_empty()
    );
    assert_eq!(echo.partial, vec![0; 100]);
}

#[test]
fn dithered_path_preserves_silence_and_cancels_echo() {
    let echo = Echo::new_resampled(24_000, 16_000, 24_000);
    let mut echo = echo.state();
    let zero = [0i16; 240];
    let mut clean = [0i16; 160];
    for _ in 0..20 {
        echo.process_dithered(&zero, &zero, &mut clean).unwrap();
        assert!(clean.iter().all(|&s| s == 0));
    }

    const SECONDS: u32 = 4;
    let spoken = voice(24_000, SECONDS, 31);
    let delay = (24_000 * 130 / 1000) as usize;
    let (mut mic, mut out) = (Vec::new(), Vec::new());
    for step in 0..SECONDS as usize * 100 {
        let from = step * 240;
        let played = &spoken[from..from + 240];
        let frame: Vec<i16> = (from..from + 240)
            .map(|i| {
                i.checked_sub(delay)
                    .map_or(0, |at| (f32::from(spoken[at]) * 0.4) as i16)
            })
            .collect();
        echo.process_dithered(played, &frame, &mut clean).unwrap();
        mic.extend(frame);
        out.extend_from_slice(&clean);
    }
    let mic_rms = rms(mic[24_000 * 2..].iter().copied());
    let clean_rms = rms(out[16_000 * 2..].iter().copied());
    assert!(
        clean_rms < mic_rms * 0.1,
        "dithered: {mic_rms:.0}, left {clean_rms:.0}"
    );
}

#[test]
fn headset_user_short_word_and_paused_assistant_are_heard_at_1_6s() {
    for (cap_in, cap_out, output) in [(16_000u32, 16_000u32, 24_000u32), (24_000, 16_000, 24_000)] {
        let spoken = voice(output, 5, 11);
        let said = voice(cap_in, 5, 99);
        let echo = Echo::new_resampled(cap_in, cap_out, output);
        let mut echo = echo.state();
        let t0 = Duration::from_secs(1);
        let (mut mic, mut clean) = (Vec::new(), Vec::new());
        let mut played_end = 0usize;
        for step in 0..50usize {
            let now = t0 + STEP * (step as u32 + 1);
            if step.is_multiple_of(2) {
                let end = (played_end + output as usize / 5).min(spoken.len());
                let start_at = t0 + Duration::from_secs_f64(played_end as f64 / f64::from(output));
                echo.play(&bytes(&spoken[played_end..end]), start_at);
                played_end = end;
            }
            let start_s = step * cap_in as usize / 10;
            let heard: Vec<i16> = (start_s..start_s + cap_in as usize / 10)
                .map(|at| {
                    // 300 ms word at 1.6 s..1.9 s (reproducing the lost "Oui").
                    let ms = at * 1000 / cap_in as usize;
                    if (1_600..1_900).contains(&ms) {
                        said[at]
                    } else {
                        0
                    }
                })
                .collect();
            clean.extend(echo.hear(&bytes(&heard), false, now));
            mic.extend(heard);
        }
        let (mic_from, mic_to) = (cap_in as usize * 16 / 10, cap_in as usize * 19 / 10);
        let (out_from, out_to) = (cap_out as usize * 16 / 10, cap_out as usize * 19 / 10);
        let mic_rms = rms(mic[mic_from..mic_to].iter().copied());
        let clean_rms = rms(samples(&clean[out_from * 2..out_to * 2]));
        assert!(
            clean_rms > mic_rms * 0.7,
            "headset 1.6s ({cap_in}->{cap_out}): mic {mic_rms:.0}, kept {clean_rms:.0}"
        );
    }

    // Assistant pauses between 0.35 s and 0.9 s ("Oui. La lecture..."), user speaks at 1.6 s.
    let (input, output) = (16_000u32, 24_000u32);
    let spoken = voice(output, 5, 19);
    let said = voice(input, 5, 73);
    let echo = Echo::new(input, output);
    let mut echo = echo.state();
    let t0 = Duration::from_secs(1);
    let (mut mic, mut clean) = (Vec::new(), Vec::new());
    for step in 0..50usize {
        let from = step * output as usize / 10;
        let mut chunk = spoken[from..from + output as usize / 10].to_vec();
        if (3..9).contains(&step) {
            chunk = vec![0; chunk.len()];
        }
        echo.play(&bytes(&chunk), t0 + STEP * step as u32);
        let start_s = step * input as usize / 10;
        let heard: Vec<i16> = (start_s..start_s + input as usize / 10)
            .map(|at| {
                let ms = at * 1000 / input as usize;
                if (1_600..2_600).contains(&ms) {
                    said[at]
                } else {
                    0
                }
            })
            .collect();
        clean.extend(echo.hear(&bytes(&heard), false, t0 + STEP * (step as u32 + 1)));
        mic.extend(heard);
    }
    let mic_rms = rms(mic[input as usize * 16 / 10..input as usize * 26 / 10]
        .iter()
        .copied());
    let clean_rms = rms(samples(
        &clean[input as usize * 32 / 10..input as usize * 52 / 10],
    ));
    assert!(
        clean_rms > mic_rms * 0.7,
        "paused assistant 1.6s: mic {mic_rms:.0}, kept {clean_rms:.0}"
    );
}

#[test]
fn loudspeaker_850ms_echo_is_cancelled_and_mid_call_switch_converges() {
    let (mic, clean) = call(LOUDSPEAKER, None, 2, 850);
    assert!(clean < mic * 0.1, "850 ms: {mic:.0}, left {clean:.0}");

    // Zero echo for 1.5 s (triggers early bypass), then speaker echo starts at 1.5 s.
    const SECONDS: u32 = 8;
    let (input, output) = (16_000u32, 24_000u32);
    let spoken = voice(output, SECONDS, 7);
    let echo = Echo::new(input, output);
    let mut echo = echo.state();
    let t0 = Duration::from_secs(1);
    let (mut mic, mut clean) = (Vec::new(), Vec::new());
    for step in 0..SECONDS * 10 {
        if step.is_multiple_of(2) {
            let from = (step * output / 10) as usize;
            let chunk = &spoken[from..from + output as usize / 5];
            echo.play(&bytes(chunk), t0 + STEP * step);
        }
        let heard: Vec<i16> = (0..input / 10)
            .map(|i| {
                let at = step * input / 10 + i;
                if at < input * 15 / 10 {
                    0
                } else {
                    let back = at.checked_sub(input * 130 / 1000);
                    back.map_or(0, |b| {
                        (f32::from(spoken[(b * output / input) as usize]) * 0.4) as i16
                    })
                }
            })
            .collect();
        clean.extend(echo.hear(&bytes(&heard), false, t0 + STEP * (step + 1)));
        mic.extend(heard);
    }
    let (from, to) = (input as usize * 5, input as usize * 7);
    let mic_rms = rms(mic[from..to].iter().copied());
    let clean_rms = rms(samples(&clean[from * 2..to * 2]));
    assert!(
        clean_rms < mic_rms * 0.1,
        "headset->loudspeaker switch: mic {mic_rms:.0}, left {clean_rms:.0}"
    );
}
