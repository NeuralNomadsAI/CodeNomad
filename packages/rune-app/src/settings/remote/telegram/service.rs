//! Telegram's requests and its own part of the shared card state.
use super::{Action, Telegram, TelegramBridge, TestedDestination};
use crate::{
    backend::Backend,
    settings::{
        Preferences,
        remote::bridge::{Challenge, ErrorKeys, Failure, Reply, Service},
    },
};
use codenomad_client::telegram::{
    self, SetBindingRequest, TelegramStatus, TestMessageRequest, TestMessageResponse,
    UpdateConfigRequest,
};
use rune::{TextEdit, Waker};

fn failure(error: telegram::Error) -> Failure {
    match error {
        telegram::Error::Unauthorized => Failure::Unauthorized,
        telegram::Error::Forbidden | telegram::Error::NotFound => Failure::Refused,
        telegram::Error::Invalid => Failure::Invalid,
        telegram::Error::BadGateway => Failure::BadGateway,
        telegram::Error::Unavailable => Failure::Unavailable,
    }
}

impl Service for Telegram {
    type Status = TelegramStatus;
    type Config = UpdateConfigRequest;
    type Binding = SetBindingRequest;
    type Test = TestMessageRequest;
    type Receipt = TestMessageResponse;
    type Tested = TestedDestination;
    type PairId = i64;

    const ERRORS: ErrorKeys = ErrorKeys {
        invalid_token: "remoteControl.telegram.error.invalidToken",
        invalid_request: "remoteControl.telegram.error.invalidRequest",
        verify_failed: "remoteControl.telegram.error.verifyFailed",
        save_failed: "remoteControl.telegram.error.saveFailed",
        action_failed: "remoteControl.telegram.error.actionFailed",
    };
    const ATTESTS_REFUSED_WRITE: bool = false;

    async fn status(backend: &Backend) -> Result<TelegramStatus, Failure> {
        telegram::status(backend).await.map_err(failure)
    }

    async fn write(backend: &Backend, action: Action) -> Reply<Self> {
        match action {
            Action::Refresh => Reply::Stale,
            Action::UpdateConfig(req) => {
                let had_token = req.bot_token.is_some();
                let status = telegram::update_config(backend, &req).await;
                Reply::Updated(status.map_err(failure), had_token)
            }
            Action::DeleteConfig => {
                Reply::Deleted(telegram::delete_config(backend).await.map_err(failure))
            }
            Action::CreatePairing => {
                let challenge = telegram::create_pairing(backend).await;
                Reply::Paired(challenge.map_err(failure).map(|c| Challenge {
                    code: c.code,
                    expires_at: c.expires_at,
                    status: c.status,
                }))
            }
            Action::CancelPairing => {
                Reply::PairingCancelled(telegram::cancel_pairing(backend).await.map_err(failure))
            }
            Action::Unpair(chat_id) => {
                let status = telegram::unpair_chat(backend, chat_id).await;
                Reply::Unpaired(status.map_err(failure))
            }
            Action::SetBinding { thread_id, request } => {
                let status = telegram::set_binding(backend, &thread_id, &request).await;
                Reply::BindingUpdated(status.map_err(failure))
            }
            Action::RemoveBinding(thread_id) => {
                let status = telegram::remove_binding(backend, &thread_id).await;
                Reply::BindingUpdated(status.map_err(failure))
            }
            Action::SendTest(request) => {
                let thread_id = request.thread_id.clone();
                let receipt = telegram::send_test(backend, &request).await;
                Reply::TestSent(receipt.map_err(failure), thread_id)
            }
        }
    }

    fn take_dirty(prefs: &Preferences) -> bool {
        prefs.take_telegram_dirty()
    }

    fn configured(status: &TelegramStatus) -> bool {
        status.configured
    }

    fn enabled(status: &TelegramStatus) -> bool {
        status.enabled
    }

    fn pairing_expiry(status: &TelegramStatus) -> Option<u64> {
        status.active_pairing.as_ref().map(|p| p.expires_at)
    }

    fn end_pairing(status: &mut TelegramStatus) {
        status.active_pairing = None;
    }

    fn is_paired(status: &TelegramStatus, id: &i64) -> bool {
        status.paired_chats.iter().any(|c| c.chat_id == *id)
    }

    fn is_bound(status: &TelegramStatus, thread_id: &str) -> bool {
        status.bindings.iter().any(|b| b.thread_id == thread_id)
    }

    fn tested(
        status: Option<&TelegramStatus>,
        thread_id: Option<String>,
        receipt: TestMessageResponse,
    ) -> TestedDestination {
        TestedDestination {
            bot_id: status.and_then(|s| s.bot_id),
            thread_id,
            chat_id: receipt.chat_id,
            message_thread_id: receipt.message_thread_id,
        }
    }

    fn still_tested(tested: &TestedDestination, status: &TelegramStatus) -> bool {
        tested.matches_status(status)
    }

    fn wipe(&mut self) {
        self.token = TextEdit::default();
    }

    fn on_unverified(&mut self) {
        self.pairing_qr.get_mut().take();
    }
}

impl TelegramBridge {
    pub(super) fn submit_token(&mut self, prefs: &Preferences, backend: &Backend, wake: &Waker) {
        if !self.accepts_write(prefs, backend) {
            return;
        }
        let token = self.own.token.text.trim().to_owned();
        if token.is_empty() {
            self.token_error = Some(Telegram::ERRORS.invalid_token);
            return;
        }
        self.token_error = None;
        let enable_on_first_setup = !self.status.as_ref().is_some_and(|s| s.configured);
        self.start(
            prefs,
            backend,
            wake,
            Action::UpdateConfig(UpdateConfigRequest {
                bot_token: Some(token),
                enabled: enable_on_first_setup.then_some(true),
                ..UpdateConfigRequest::default()
            }),
        );
    }
}
