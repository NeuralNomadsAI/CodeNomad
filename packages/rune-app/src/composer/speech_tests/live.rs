//! Live transcription of an API dictation, against a server that speaks its socket.
use super::*;
use crate::platform::speech::{capture::mock_tail, wav};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use codenomad_client::live_voice::accept_key;
use serde_json::Value;
use std::{net::TcpStream, sync::Mutex};

/// What the server does with a live dictation.
#[derive(Clone, Copy, PartialEq)]
enum Live {
    Answers,
    Refuses,
    Fails,
    Silent,
}

#[derive(Default)]
struct Seen {
    uploads: AtomicUsize,
    connections: AtomicUsize,
    closed: AtomicUsize,
    audio_bytes: AtomicUsize,
    messages: Mutex<Vec<String>>,
}

fn capabilities() -> Value {
    json!({
        "available": true,
        "configured": true,
        "provider": "openai",
        "supportsStt": true,
        "supportsLiveStt": true,
        "sttConfigured": true,
    })
}

fn serve(live: Live) -> (String, Arc<Seen>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock listener");
    let base = format!(
        "http://{}/",
        listener.local_addr().expect("mock local addr")
    );
    let seen = Arc::new(Seen::default());
    let served = seen.clone();
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let seen = served.clone();
            thread::spawn(move || answer(stream, live, &seen));
        }
    });
    (base, seen)
}

fn answer(mut stream: TcpStream, live: Live, seen: &Seen) {
    let mut head = Vec::new();
    let mut byte = [0];
    while !head.ends_with(b"\r\n\r\n") {
        if stream.read_exact(&mut byte).is_err() {
            return;
        }
        head.push(byte[0]);
    }
    let head = String::from_utf8_lossy(&head).into_owned();
    let header = |name: &str| {
        head.lines().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.eq_ignore_ascii_case(name).then(|| value.trim())
        })
    };
    let mut body = vec![
        0;
        header("content-length")
            .and_then(|v| v.parse().ok())
            .unwrap_or(0)
    ];
    let _ = stream.read_exact(&mut body);
    let reply = |stream: &mut TcpStream, status: &str, body: Value| {
        let body = body.to_string();
        let head = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = stream.write_all((head + &body).as_bytes());
    };
    if head.contains("/api/speech/capabilities") {
        reply(&mut stream, "200 OK", capabilities());
    } else if head.contains("/api/speech/transcribe") {
        seen.uploads.fetch_add(1, Ordering::SeqCst);
        reply(&mut stream, "200 OK", json!({ "text": "uploaded words" }));
    } else {
        seen.connections.fetch_add(1, Ordering::SeqCst);
        let Some(key) = header("sec-websocket-key").filter(|_| live != Live::Refuses) else {
            reply(&mut stream, "503 Service Unavailable", json!({}));
            return;
        };
        let accepted = format!(
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n\r\n",
            accept_key(key)
        );
        let _ = stream.write_all(accepted.as_bytes());
        converse(&mut stream, live, seen);
        seen.closed.fetch_add(1, Ordering::SeqCst);
    }
}

fn converse(stream: &mut TcpStream, live: Live, seen: &Seen) {
    let say = |stream: &mut TcpStream, message: Value| {
        let text = message.to_string();
        let _ = stream.write_all(&[0x81, text.len() as u8]);
        let _ = stream.write_all(text.as_bytes());
    };
    while let Some(message) = read_text(stream) {
        let Ok(message) = serde_json::from_str::<Value>(&message) else {
            return;
        };
        let kind = message["type"].as_str().unwrap_or_default().to_owned();
        seen.messages.lock().unwrap().push(kind.clone());
        match kind.as_str() {
            "start" => say(stream, json!({ "type": "ready" })),
            "audio" => {
                let pcm = message["pcm"]
                    .as_str()
                    .and_then(|pcm| STANDARD.decode(pcm).ok());
                seen.audio_bytes
                    .fetch_add(pcm.map_or(0, |pcm| pcm.len()), Ordering::SeqCst);
                if live == Live::Fails {
                    // Close with a policy code.
                    let _ = stream.write_all(&[0x88, 2, 0x03, 0xF3]);
                    return;
                }
                say(stream, json!({ "type": "partial", "text": "early words" }));
            }
            "audio-end" if live == Live::Answers => {
                say(stream, json!({ "type": "final", "text": "live words" }));
            }
            _ => {}
        }
    }
}

/// The next masked text frame, until the client closes.
fn read_text(stream: &mut TcpStream) -> Option<String> {
    let mut head = [0; 2];
    stream.read_exact(&mut head).ok()?;
    let len = match head[1] & 0x7F {
        126 => {
            let mut len = [0; 2];
            stream.read_exact(&mut len).ok()?;
            usize::from(u16::from_be_bytes(len))
        }
        len => usize::from(len),
    };
    let mut mask = [0; 4];
    stream.read_exact(&mut mask).ok()?;
    let mut payload = vec![0; len];
    stream.read_exact(&mut payload).ok()?;
    for (index, byte) in payload.iter_mut().enumerate() {
        *byte ^= mask[index % 4];
    }
    (head[0] & 0x0F == 1).then(|| String::from_utf8(payload).ok())?
}

fn live_runtime(base: &str) -> Runtime<State> {
    let mut rt = ready_dictation_runtime(base);
    rt.update(|s, _| {
        let backend = s.composer.picker.backend().cloned().expect("backend");
        s.composer.voice.fixture_capabilities_for_backend(
            &backend,
            parse_speech_capabilities(&capabilities()).expect("capabilities"),
        );
    });
    rt.frame(0.02);
    rt
}

/// Presses the microphone and starts the recording.
fn record(rt: &mut Runtime<State>, events: &codenomad_client::Sender<CaptureEvent>) -> (f32, f32) {
    let at = rt.find("composer-voice").expect("voice button");
    rt.pointer_down(at.0, at.1);
    rt.frame(0.02);
    events.try_send(CaptureEvent::Started).expect("started");
    rt.frame(0.02);
    at
}

/// Half of the recording's audio, as the microphone hands it over before the release.
fn speak() {
    let tail = mock_tail();
    tail.set_rate(8_000);
    tail.push(&[1; 1600]);
}

fn release(
    rt: &mut Runtime<State>,
    events: &codenomad_client::Sender<CaptureEvent>,
    at: (f32, f32),
) {
    rt.update(|s, _| age_hold_for_test(s));
    rt.pointer_up(at.0, at.1);
    let audio = RecordedAudio {
        bytes: wav::encode_mono_s16le_wav_at(&[1; 3200], 8_000).expect("wav"),
        mime_type: "audio/wav".into(),
        filename: "prompt-input.wav".into(),
        canonical_wav: false,
    };
    events
        .try_send(CaptureEvent::Finished(Ok(audio)))
        .expect("finished");
}

#[test]
fn the_live_text_is_the_transcription_and_nothing_is_uploaded() {
    let (base, seen) = serve(Live::Answers);
    let (_mic, events, _stop) = mock_deferred_capture();
    let _route = mock_dictation_route(DictationRoute::Api);
    let mut rt = live_runtime(&base);

    let at = record(&mut rt, &events);
    speak();
    wait_until(&mut rt, |s| heard_line(s).is_some());
    release(&mut rt, &events, at);
    wait_until(&mut rt, |s| s.draft.text == "live words");

    // The whole recording went over the socket, once, then its end.
    assert_eq!(seen.audio_bytes.load(Ordering::SeqCst), 3200);
    assert_eq!(seen.messages.lock().unwrap().last().unwrap(), "audio-end");
    assert_eq!(seen.uploads.load(Ordering::SeqCst), 0);
}

#[test]
fn a_refused_or_failed_live_transcription_uploads_the_recording_once() {
    for live in [Live::Refuses, Live::Fails] {
        let (base, seen) = serve(live);
        let (_mic, events, _stop) = mock_deferred_capture();
        let _route = mock_dictation_route(DictationRoute::Api);
        let mut rt = live_runtime(&base);

        let at = record(&mut rt, &events);
        speak();
        wait_until(&mut rt, |_| seen.connections.load(Ordering::SeqCst) == 1);
        release(&mut rt, &events, at);
        wait_until(&mut rt, |s| s.draft.text == "uploaded words");
        rt.frame(0.02);

        assert_eq!(rt.state.draft.text, "uploaded words");
        assert_eq!(seen.uploads.load(Ordering::SeqCst), 1);
        assert!(rt.find("composer-voice-error").is_none());
    }
}

#[test]
fn no_audio_leaves_once_the_device_no_longer_chooses_the_api() {
    let (base, seen) = serve(Live::Answers);
    let (_mic, events, _stop) = mock_deferred_capture();
    let route = mock_dictation_route(DictationRoute::Api);
    let mut rt = live_runtime(&base);

    let at = record(&mut rt, &events);
    drop(route);
    let _route = mock_dictation_route(DictationRoute::HexReady);
    speak();
    release(&mut rt, &events, at);
    wait_until(&mut rt, |s| !s.composer.voice.is_transcribing());

    assert_eq!(seen.connections.load(Ordering::SeqCst), 0);
    assert_eq!(seen.uploads.load(Ordering::SeqCst), 0);
    assert!(rt.state.draft.text.is_empty());
}

#[test]
fn a_recording_over_before_its_tail_had_audio_still_ends_with_its_words() {
    // The silent server makes the composer wait out the whole bound before it uploads.
    for (live, words) in [
        (Live::Answers, "live words"),
        (Live::Silent, "uploaded words"),
    ] {
        let (base, seen) = serve(live);
        let (_mic, events, _stop) = mock_deferred_capture();
        let _route = mock_dictation_route(DictationRoute::Api);
        let mut rt = live_runtime(&base);

        let at = record(&mut rt, &events);
        release(&mut rt, &events, at);
        wait_until(&mut rt, |s| s.draft.text == words);

        // The recording's own bytes went over the socket.
        assert_eq!(seen.audio_bytes.load(Ordering::SeqCst), 3200);
    }
}

#[test]
fn a_change_of_engine_during_the_recording_stops_the_audio_from_leaving() {
    let (base, seen) = serve(Live::Answers);
    let (_mic, events, _stop) = mock_deferred_capture();
    let route = mock_dictation_route(DictationRoute::Api);
    let mut rt = live_runtime(&base);

    let at = record(&mut rt, &events);
    speak();
    wait_until(&mut rt, |s| heard_line(s).is_some());
    drop(route);
    let _route = mock_dictation_route(DictationRoute::HexReady);
    mock_tail().push(&[1; 1600]);
    wait_until(&mut rt, |_| seen.closed.load(Ordering::SeqCst) == 1);
    release(&mut rt, &events, at);
    wait_until(&mut rt, |s| !s.composer.voice.is_transcribing());

    assert_eq!(seen.audio_bytes.load(Ordering::SeqCst), 1600);
    assert_eq!(seen.uploads.load(Ordering::SeqCst), 0);
    assert!(rt.state.draft.text.is_empty());
}

#[test]
fn cancel_ends_the_live_transcription_while_recording_and_while_waiting_for_its_text() {
    for released in [false, true] {
        let (base, seen) = serve(Live::Silent);
        let (_mic, events, _stop) = mock_deferred_capture();
        let _route = mock_dictation_route(DictationRoute::Api);
        let mut rt = live_runtime(&base);

        let at = record(&mut rt, &events);
        speak();
        wait_until(&mut rt, |s| heard_line(s).is_some());
        if released {
            release(&mut rt, &events, at);
            wait_until(&mut rt, |_| {
                seen.messages
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|m| m == "audio-end")
            });
        }
        rt.update(|s, _| {
            s.composer.voice.cancel_dictation();
        });
        wait_until(&mut rt, |_| seen.closed.load(Ordering::SeqCst) == 1);

        assert_eq!(seen.uploads.load(Ordering::SeqCst), 0);
        assert!(rt.state.draft.text.is_empty());
    }
}
