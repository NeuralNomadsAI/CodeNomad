use std::sync::Arc;

use codenomad_client::{
    Receiver, Sender, bounded,
    live_voice::{
        LiveVoiceClientMessage, LiveVoiceEngine, LiveVoiceEvent, LiveVoiceServerMessage,
        LiveVoiceSocket, LiveVoiceTool,
    },
};
use rune::Runtime;

use super::{tests::desktop_runtime, *};
use crate::{
    composer::live_voice::{self, LivePhase, Owner},
    platform::speech::live_audio,
};

struct Call {
    rt: Runtime<State>,
    events: Sender<LiveVoiceEvent>,
    sent: Receiver<String>,
    _guard: live_audio::test_mock::LiveAudioMockGuard,
}

impl Call {
    fn start() -> Self {
        Self::with(None)
    }

    fn with(conversation: Option<Option<String>>) -> Self {
        let mut rt = desktop_runtime((1100.0, 800.0));
        let (_guard, _) = live_audio::test_mock::install_mock();
        let audio = live_audio::start_live_audio(16_000, 24_000, false, Arc::new(|| {})).unwrap();
        let (events, rx) = bounded(16);
        let (tx, sent) = bounded(16);
        rt.update(|s, _| {
            live_voice::connect_test_socket(
                s,
                Owner::Direct,
                LiveVoiceEngine::GeminiLive,
                LiveVoiceSocket::from_test_channels(rx, tx),
                audio,
                LiveVoiceClientMessage::StartDirect {
                    conversation,
                    memory: None,
                },
            );
        });
        let mut call = Self {
            rt,
            events,
            sent,
            _guard,
        };
        call.receive(LiveVoiceEvent::Connected);
        call.receive(LiveVoiceEvent::Message(LiveVoiceServerMessage::Ready {
            input_rate: 16_000,
            output_rate: 24_000,
        }));
        call
    }

    fn receive(&mut self, event: LiveVoiceEvent) {
        self.events.try_send(event).unwrap();
        self.rt.update_if(crate::shell::direct::poll);
        self.settle();
    }

    fn phase(&self) -> LivePhase {
        self.rt.state.direct_call.phase()
    }

    fn settle(&mut self) {
        for _ in 0..8 {
            self.rt.frame(1.0 / 60.0);
        }
    }

    fn click(&mut self, key: &str) {
        let (x, y) = self
            .rt
            .find(key)
            .unwrap_or_else(|| panic!("missing `{key}`"));
        self.rt.pointer_down(x, y);
        self.rt.pointer_up(x, y);
        self.settle();
    }
}

#[test]
fn a_call_outlives_the_session_it_was_started_from_and_ends_with_its_server() {
    let mut call = Call::start();
    assert_eq!(
        call.sent.try_recv().unwrap(),
        r#"{"scope":"direct","type":"start"}"#
    );

    // Changing tab resets the composer, which ends a session's own call only.
    call.rt.update(|s, _| {
        s.composer.live_voice.reset();
        s.input_scope = std::rc::Rc::new(());
    });
    call.rt.update_if(crate::shell::direct::poll);
    assert_eq!(call.phase(), LivePhase::Live(LiveVoiceEngine::GeminiLive));

    // Closed or open, Direct shows the running call and can end it.
    assert!(call.rt.find("live-voice-status").is_some());
    call.rt.update(open_inbox);
    call.settle();
    call.click("direct-call-mute");
    assert!(call.sent.try_recv().unwrap().contains("audio-end"));
    call.click("direct-call-hang-up");
    assert_eq!(call.phase(), LivePhase::Closed);
    // Its audio mock is exclusive: the next call would wait for it forever.
    drop(call);

    let mut call = Call::start();
    call.rt.update(|s, _| {
        let other = crate::backend::Backend::unauthenticated("http://127.0.0.1:19/").unwrap();
        s.screen.launcher_mut().unwrap().connection = Some(other);
    });
    call.rt.update_if(crate::shell::direct::poll);
    assert_eq!(call.phase(), LivePhase::Closed);
}

#[test]
fn a_direct_call_never_writes_in_the_open_session() {
    let mut call = Call::start();
    let _ = call.sent.try_recv();
    call.receive(LiveVoiceEvent::Message(LiveVoiceServerMessage::ToolCall {
        id: "call".into(),
        response_id: None,
        tool: LiveVoiceTool::SendToAgent {
            text: "hello".into(),
        },
    }));
    assert!(call.sent.is_empty());
    assert_eq!(call.phase(), LivePhase::Live(LiveVoiceEngine::GeminiLive));
}

#[test]
fn a_call_follows_the_open_conversation_of_its_own_server_only() {
    let mut call = Call::with(Some(None));
    assert!(
        call.sent
            .try_recv()
            .unwrap()
            .contains(r#""conversation":null"#)
    );
    while call.sent.try_recv().is_ok() {}

    let mut open = |other: Option<&str>| {
        call.rt.update(|s, _| {
            let mut backend = match other {
                Some(base) => crate::backend::Backend::unauthenticated(base).unwrap(),
                None => s.screen.launcher().unwrap().connection.clone().unwrap(),
            };
            backend.session = "ses_open".into();
            s.composer.picker.bind(backend);
            s.screen.show_chat();
        });
        call.rt.update_if(crate::shell::direct::poll);
        call.sent.try_recv().unwrap()
    };
    assert_eq!(
        open(None),
        r#"{"sessionId":"ses_open","type":"conversation"}"#
    );
    assert_eq!(
        open(Some("http://127.0.0.1:19/")),
        r#"{"sessionId":null,"type":"conversation"}"#
    );
}

#[test]
fn hanging_up_keeps_memory_for_same_server_and_server_switch_clears_it() {
    let mut call = Call::start();
    let backend = call
        .rt
        .state
        .screen
        .launcher()
        .unwrap()
        .connection
        .clone()
        .unwrap();
    call.rt.update(|s, _| {
        s.direct_call.bind_memory_for_test(Owner::Direct, &backend);
    });
    call.receive(LiveVoiceEvent::Message(
        LiveVoiceServerMessage::Transcript {
            role: codenomad_client::live_voice::LiveVoiceTranscriptRole::User,
            text: "Summarize Orion".into(),
            finalized: true,
            item_id: None,
            replace: false,
        },
    ));
    call.rt.update(|s, _| super::call::hang_up(s));
    let recalled = call
        .rt
        .state
        .direct_call
        .recall_memory(Owner::Direct, &backend);
    assert_eq!(recalled.as_deref(), Some("User: Summarize Orion"));

    // A server switch clears the stored memory.
    call.rt.update(|s, _| {
        let other = crate::backend::Backend::unauthenticated("http://127.0.0.1:19/").unwrap();
        s.screen.launcher_mut().unwrap().connection = Some(other);
    });
    call.rt.update_if(crate::shell::direct::poll);
    assert!(
        call.rt
            .state
            .direct_call
            .recall_memory(Owner::Direct, &backend)
            .is_none()
    );
}
