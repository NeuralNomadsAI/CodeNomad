//! Dictation by the browser's speech recognition (`SpeechRecognition`), which owns the
//! microphone. The browser ends its sessions on its own: one dictation takes as many as needed.
use super::{CaptureError, CaptureEvent};

#[cfg(target_arch = "wasm32")]
pub(super) use browser::{available, start};

/// This many sessions in a row that end sooner than this without a word: the browser refuses.
const SHORT_SESSION_MS: f64 = 1000.0;
const MAX_SHORT_SESSIONS: u32 = 5;
const EVENT_CAPACITY: usize = 32;

/// Never evicts: previews leave room for `Started` and for the ending.
fn push_event(events: &codenomad_client::Sender<CaptureEvent>, event: CaptureEvent) {
    if !matches!(event, CaptureEvent::Partial(_)) || events.len() + 2 < EVENT_CAPACITY {
        let _ = events.try_send(event);
    }
}

/// What a report of the browser asks for.
#[derive(Debug, PartialEq, Eq)]
enum Step {
    Wait,
    Tell(CaptureEvent),
    /// Start the browser's next session.
    Again,
    Stop,
    /// The last event of the dictation.
    Last(CaptureEvent),
}

struct Dictation {
    /// Android's Chrome repeats a phrase in each longer final result.
    cumulative: bool,
    /// The words of the sessions that ended.
    kept: String,
    /// The words of the running session.
    current: String,
    started: bool,
    stopping: bool,
    session_began: f64,
    short_sessions: u32,
}

impl Dictation {
    fn new(cumulative: bool, now: f64) -> Self {
        Self {
            cumulative,
            kept: String::new(),
            current: String::new(),
            started: false,
            stopping: false,
            session_began: now,
            short_sessions: 0,
        }
    }

    fn words(&self) -> String {
        let mut words = self.kept.clone();
        join(&mut words, &self.current);
        words
    }

    fn stop(&mut self) -> Step {
        if self.stopping {
            return Step::Wait;
        }
        self.stopping = true;
        Step::Stop
    }

    /// How a dictation the browser cannot continue ends: on its words, else as a failure.
    fn give_up(&self) -> CaptureEvent {
        let words = self.words();
        if words.is_empty() {
            CaptureEvent::Finished(Err(CaptureError::Failed))
        } else {
            CaptureEvent::Heard(words)
        }
    }

    /// `kind` is the script's name for the report, `detail` an error code or the session's final
    /// results, NUL separated, and `guess` what it still hears.
    fn report(&mut self, kind: &str, detail: &str, guess: &str, now: f64) -> Step {
        match kind {
            "start" if !self.started => {
                self.started = true;
                Step::Tell(CaptureEvent::Started)
            }
            "result" => {
                self.current = session_words(detail, guess, self.cumulative);
                Step::Tell(CaptureEvent::Partial(self.words()))
            }
            "error" => match detail {
                // Silence or an interruption: the end of the session follows.
                "no-speech" | "aborted" => Step::Wait,
                // A failed last flush keeps what was heard.
                _ if self.stopping && !self.words().is_empty() => Step::Wait,
                code => Step::Last(CaptureEvent::Finished(Err(capture_error(code)))),
            },
            "end" if self.stopping => Step::Last(CaptureEvent::Heard(self.words())),
            "end" => {
                if self.current.is_empty() && now - self.session_began < SHORT_SESSION_MS {
                    self.short_sessions += 1;
                } else {
                    self.short_sessions = 0;
                }
                self.kept = self.words();
                self.current.clear();
                self.session_began = now;
                if self.short_sessions < MAX_SHORT_SESSIONS {
                    Step::Again
                } else {
                    Step::Last(self.give_up())
                }
            }
            // The recording limit.
            "limit" => self.stop(),
            // No end came after the stop.
            "overdue" => Step::Last(CaptureEvent::Heard(self.words())),
            _ => Step::Wait,
        }
    }
}

fn capture_error(code: &str) -> CaptureError {
    match code {
        "not-allowed" | "service-not-allowed" => CaptureError::PermissionDenied,
        "audio-capture" => CaptureError::Unavailable,
        _ => CaptureError::Failed,
    }
}

/// The words of one session: its final results, NUL separated, then its guess.
fn session_words(finals: &str, guess: &str, cumulative: bool) -> String {
    let mut phrases: Vec<&str> = Vec::new();
    for phrase in finals.split('\0').chain([guess]) {
        if phrase.trim().is_empty() {
            continue;
        }
        if cumulative
            && phrases
                .last()
                .is_some_and(|last| phrase.trim_start().starts_with(last.trim_start()))
        {
            phrases.pop();
        }
        phrases.push(phrase);
    }
    let mut words = String::new();
    for phrase in phrases {
        join(&mut words, phrase);
    }
    words
}

/// Appends `phrase` after a space, which Chinese and Japanese do without.
fn join(words: &mut String, phrase: &str) {
    let unspaced = |c: char| matches!(c, '\u{3000}'..='\u{9fff}' | '\u{ff00}'..='\u{ffef}');
    if let (Some(last), Some(first)) = (words.chars().last(), phrase.chars().next())
        && !(last.is_whitespace() || first.is_whitespace() || unspaced(last) || unspaced(first))
    {
        words.push(' ');
    }
    words.push_str(phrase);
}

#[cfg(target_arch = "wasm32")]
mod browser {
    use std::{cell::RefCell, rc::Rc};

    use codenomad_client::{Sender, Wake};
    use wasm_bindgen::{JsCast, JsValue, closure::Closure, prelude::wasm_bindgen};

    use super::{CaptureError, CaptureEvent, Dictation, EVENT_CAPACITY, Step, push_event};
    use crate::platform::speech::{capture::CaptureHandle, wav};

    /// How long a released microphone waits for the last words.
    const LAST_WORDS_MS: u32 = 3000;

    #[wasm_bindgen(inline_js = r#"
export function speechRecognitionAvailable() {
    return typeof (window.SpeechRecognition || window.webkitSpeechRecognition) === 'function'
}

export function openSpeechRecognition(language, limitMs, report) {
    const Recognition = window.SpeechRecognition || window.webkitSpeechRecognition
    const recognition = new Recognition()
    recognition.continuous = true
    recognition.interimResults = true
    const resolved = language || navigator.languages?.[0] || navigator.language || ''
    if (resolved) recognition.lang = resolved
    recognition.onstart = () => report('start', '', '')
    recognition.onresult = event => {
        const finals = []
        let guess = ''
        for (const result of Array.from(event.results)) {
            const text = result[0]?.transcript ?? ''
            if (result.isFinal) finals.push(text)
            else guess += text
        }
        report('result', finals.join('\u0000'), guess)
    }
    recognition.onerror = event => report('error', String(event.error), '')
    recognition.onend = () => report('end', '', '')
    return { recognition, report, timer: setTimeout(() => report('limit', '', ''), limitMs) }
}

export function startSpeechRecognition(listening) {
    listening.recognition.start()
}

export function stopSpeechRecognition(listening, waitMs) {
    clearTimeout(listening.timer)
    listening.timer = setTimeout(() => listening.report('overdue', '', ''), waitMs)
    listening.recognition.stop()
}

export function closeSpeechRecognition(listening) {
    clearTimeout(listening.timer)
    const recognition = listening.recognition
    recognition.onstart = recognition.onresult = recognition.onerror = recognition.onend = null
    recognition.abort()
}
"#)]
    extern "C" {
        #[wasm_bindgen(catch, js_name = speechRecognitionAvailable)]
        fn js_available() -> Result<bool, JsValue>;
        #[wasm_bindgen(catch, js_name = openSpeechRecognition)]
        fn js_open(
            language: &str,
            limit_ms: u32,
            report: &js_sys::Function,
        ) -> Result<JsValue, JsValue>;
        #[wasm_bindgen(catch, js_name = startSpeechRecognition)]
        fn js_start(listening: &JsValue) -> Result<(), JsValue>;
        #[wasm_bindgen(catch, js_name = stopSpeechRecognition)]
        fn js_stop(listening: &JsValue, wait_ms: u32) -> Result<(), JsValue>;
        #[wasm_bindgen(catch, js_name = closeSpeechRecognition)]
        fn js_close(listening: &JsValue) -> Result<(), JsValue>;
    }

    struct Session {
        dictation: Dictation,
        listening: JsValue,
        /// The script's way back, gone once the dictation is over. It holds the session.
        report: Option<Closure<dyn FnMut(String, String, String)>>,
        events: Sender<CaptureEvent>,
        wake: Wake,
    }

    impl Session {
        fn tell(&self, event: CaptureEvent) {
            push_event(&self.events, event);
            (self.wake)();
        }
    }

    // No borrow of the session is held while the script runs: it may report back at once.
    fn run_step(owner: &RefCell<Session>, step: Step) {
        match step {
            Step::Wait => {}
            Step::Tell(event) => owner.borrow().tell(event),
            Step::Again => {
                let listening = owner.borrow().listening.clone();
                if js_start(&listening).is_err() {
                    finish_failed(owner);
                }
            }
            Step::Stop => {
                let listening = owner.borrow().listening.clone();
                if js_stop(&listening, LAST_WORDS_MS).is_err() {
                    finish_failed(owner);
                }
            }
            Step::Last(event) => {
                close_session(owner);
                owner.borrow().tell(event);
            }
        }
    }

    fn close_session(owner: &RefCell<Session>) {
        let (report, listening) = {
            let mut session = owner.borrow_mut();
            let Some(report) = session.report.take() else {
                return;
            };
            (report, session.listening.clone())
        };
        let _ = js_close(&listening);
        // It may be the closure running now.
        wasm_bindgen_futures::spawn_local(async move {
            drop(report);
        });
    }

    fn finish_failed(owner: &RefCell<Session>) {
        let event = owner.borrow().dictation.give_up();
        close_session(owner);
        owner.borrow().tell(event);
    }

    pub(in crate::platform::speech::capture) fn available() -> bool {
        js_available().unwrap_or(false)
    }

    pub(in crate::platform::speech::capture) fn start(
        language: Option<&str>,
        wake: Wake,
    ) -> Result<CaptureHandle, CaptureError> {
        // Browsers name Chinese by region.
        let language = match language {
            Some("zh-Hans") => "zh-CN",
            other => other.unwrap_or_default(),
        };
        let android = web_sys::window()
            .and_then(|window| window.navigator().user_agent().ok())
            .is_some_and(|agent| agent.contains("Android"));
        let (events, heard) = codenomad_client::bounded(EVENT_CAPACITY);
        let session = Rc::new(RefCell::new(Session {
            dictation: Dictation::new(android, js_sys::Date::now()),
            listening: JsValue::NULL,
            report: None,
            events,
            wake,
        }));
        let owner = session.clone();
        let report = Closure::<dyn FnMut(String, String, String)>::new(
            move |kind: String, detail: String, guess: String| {
                let step = {
                    let mut session = owner.borrow_mut();
                    if session.report.is_none() {
                        return;
                    }
                    let now = js_sys::Date::now();
                    session.dictation.report(&kind, &detail, &guess, now)
                };
                run_step(&owner, step);
            },
        );
        let limit_ms = wav::MAX_RECORDING_SECONDS as u32 * 1000;
        let listening = js_open(language, limit_ms, report.as_ref().unchecked_ref())
            .map_err(|_| CaptureError::Unavailable)?;
        {
            let mut opened = session.borrow_mut();
            opened.listening = listening.clone();
            opened.report = Some(report);
        }
        if js_start(&listening).is_err() {
            close_session(&session);
            return Err(CaptureError::Failed);
        }
        Ok(CaptureHandle {
            events: heard,
            stop_fn: Some(Box::new(move |finish| {
                if session.borrow().report.is_none() {
                    return;
                }
                if finish {
                    let step = session.borrow_mut().dictation.stop();
                    run_step(&session, step);
                } else {
                    close_session(&session);
                }
            })),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn partial(step: Step) -> String {
        match step {
            Step::Tell(CaptureEvent::Partial(words)) => words,
            other => panic!("{other:?}"),
        }
    }

    fn heard(words: &str) -> Step {
        Step::Last(CaptureEvent::Heard(words.into()))
    }

    #[test]
    fn final_and_guessed_words_follow_those_of_earlier_sessions() {
        let mut dictation = Dictation::new(false, 0.0);
        assert_eq!(
            dictation.report("start", "", "", 0.0),
            Step::Tell(CaptureEvent::Started)
        );
        assert_eq!(partial(dictation.report("result", "", "hel", 0.0)), "hel");
        assert_eq!(
            partial(dictation.report("result", "hello\0 there", " you", 0.0)),
            "hello there you"
        );
        assert_eq!(dictation.report("end", "", "", 9000.0), Step::Again);
        assert_eq!(dictation.report("start", "", "", 9000.0), Step::Wait);
        assert_eq!(
            partial(dictation.report("result", "again", "", 9500.0)),
            "hello there you again"
        );
        assert_eq!(dictation.stop(), Step::Stop);
        assert_eq!(
            dictation.report("end", "", "", 9600.0),
            heard("hello there you again")
        );
    }

    #[test]
    fn a_phrase_android_repeats_counts_once() {
        let finals = "I'm\0I'm doing\0I'm doing okay";
        assert_eq!(session_words(finals, "", true), "I'm doing okay");
        assert_eq!(
            session_words("very\0 very good", "", false),
            "very very good"
        );
        assert_eq!(
            session_words("今日は\0いい天気", "", false),
            "今日はいい天気"
        );
    }

    #[test]
    fn sessions_ending_at_once_stop_restarting() {
        let mut dictation = Dictation::new(false, 0.0);
        for now in 1..MAX_SHORT_SESSIONS {
            assert_eq!(dictation.report("end", "", "", f64::from(now)), Step::Again);
        }
        assert_eq!(
            dictation.report("end", "", "", 10.0),
            Step::Last(CaptureEvent::Finished(Err(CaptureError::Failed)))
        );
        // Silence that lasts is not a refusal.
        let mut dictation = Dictation::new(false, 0.0);
        for session in 1..20 {
            let now = f64::from(session) * 8000.0;
            assert_eq!(dictation.report("error", "no-speech", "", now), Step::Wait);
            assert_eq!(dictation.report("end", "", "", now), Step::Again);
        }
    }

    #[test]
    fn previews_never_displace_the_start_or_the_ending() {
        let (events, heard) = codenomad_client::bounded(EVENT_CAPACITY);
        push_event(&events, CaptureEvent::Started);
        for n in 0..50 {
            push_event(&events, CaptureEvent::Partial(n.to_string()));
        }
        push_event(&events, CaptureEvent::Heard("final".into()));
        let received: Vec<_> = std::iter::from_fn(|| heard.try_recv().ok()).collect();
        assert_eq!(received.first(), Some(&CaptureEvent::Started));
        assert_eq!(received.last(), Some(&CaptureEvent::Heard("final".into())));
    }

    #[test]
    fn a_stop_after_the_limit_waits() {
        let mut dictation = Dictation::new(false, 0.0);
        assert_eq!(dictation.report("limit", "", "", 0.0), Step::Stop);
        assert_eq!(dictation.stop(), Step::Wait);
    }

    #[test]
    fn a_failure_says_why_and_a_failed_flush_keeps_the_words() {
        let failed = |code| Dictation::new(false, 0.0).report("error", code, "", 0.0);
        let error = |error| Step::Last(CaptureEvent::Finished(Err(error)));
        assert_eq!(failed("not-allowed"), error(CaptureError::PermissionDenied));
        assert_eq!(
            failed("service-not-allowed"),
            error(CaptureError::PermissionDenied)
        );
        assert_eq!(failed("audio-capture"), error(CaptureError::Unavailable));
        assert_eq!(failed("network"), error(CaptureError::Failed));
        assert_eq!(failed("aborted"), Step::Wait);

        let mut dictation = Dictation::new(false, 0.0);
        dictation.report("result", "", "so far", 0.0);
        assert_eq!(dictation.report("limit", "", "", 0.0), Step::Stop);
        assert_eq!(dictation.report("error", "network", "", 0.0), Step::Wait);
        assert_eq!(dictation.report("overdue", "", "", 0.0), heard("so far"));
    }
}
