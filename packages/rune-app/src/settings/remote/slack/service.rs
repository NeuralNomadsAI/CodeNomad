//! Slack's requests and its own part of the shared card state.
use super::{Action, Slack, SlackBridge, TestedDestination};
use crate::{
    backend::Backend,
    settings::{
        Preferences,
        remote::bridge::{Challenge, ErrorKeys, Failure, Reply, Service},
    },
};
use codenomad_client::slack::{
    self, SetBindingRequest, SlackStatus, TestMessageRequest, TestMessageResponse,
    UpdateConfigRequest,
};
use rune::{TextEdit, Waker};

fn failure(error: slack::Error) -> Failure {
    match error {
        slack::Error::Unauthorized => Failure::Unauthorized,
        slack::Error::Forbidden | slack::Error::NotFound => Failure::Refused,
        slack::Error::Invalid => Failure::Invalid,
        slack::Error::BadGateway => Failure::BadGateway,
        slack::Error::Unavailable => Failure::Unavailable,
    }
}

impl Service for Slack {
    type Status = SlackStatus;
    type Config = UpdateConfigRequest;
    type Binding = SetBindingRequest;
    type Test = TestMessageRequest;
    type Receipt = TestMessageResponse;
    type Tested = TestedDestination;
    type PairId = String;

    const ERRORS: ErrorKeys = ErrorKeys {
        invalid_token: "remoteControl.slack.error.invalidTokens",
        invalid_request: "remoteControl.slack.error.invalidRequest",
        verify_failed: "remoteControl.slack.error.verifyFailed",
        save_failed: "remoteControl.slack.error.saveFailed",
        action_failed: "remoteControl.slack.error.actionFailed",
    };
    const ATTESTS_REFUSED_WRITE: bool = true;

    async fn status(backend: &Backend) -> Result<SlackStatus, Failure> {
        slack::status(backend).await.map_err(failure)
    }

    async fn write(backend: &Backend, action: Action) -> Reply<Self> {
        match action {
            Action::Refresh => Reply::Stale,
            Action::UpdateConfig(req) => {
                let had_tokens = req.bot_token.is_some() || req.app_token.is_some();
                let status = slack::update_config(backend, &req).await;
                Reply::Updated(status.map_err(failure), had_tokens)
            }
            Action::DeleteConfig => {
                Reply::Deleted(slack::delete_config(backend).await.map_err(failure))
            }
            Action::CreatePairing => {
                let challenge = slack::create_pairing(backend).await;
                Reply::Paired(challenge.map_err(failure).map(|c| Challenge {
                    code: c.code,
                    expires_at: c.expires_at,
                    status: c.status,
                }))
            }
            Action::CancelPairing => {
                Reply::PairingCancelled(slack::cancel_pairing(backend).await.map_err(failure))
            }
            Action::Unpair(channel_id) => {
                let status = slack::unpair_channel(backend, &channel_id).await;
                Reply::Unpaired(status.map_err(failure))
            }
            Action::SetBinding { thread_id, request } => {
                let status = slack::set_binding(backend, &thread_id, &request).await;
                Reply::BindingUpdated(status.map_err(failure))
            }
            Action::RemoveBinding(thread_id) => {
                let status = slack::remove_binding(backend, &thread_id).await;
                Reply::BindingUpdated(status.map_err(failure))
            }
            Action::SendTest(req) => {
                let thread_id = req.thread_id.clone();
                let receipt = slack::send_test(backend, &req).await;
                Reply::TestSent(receipt.map_err(failure), thread_id)
            }
        }
    }

    fn take_dirty(prefs: &Preferences) -> bool {
        prefs.take_slack_dirty()
    }

    fn configured(status: &SlackStatus) -> bool {
        status.configured
    }

    fn enabled(status: &SlackStatus) -> bool {
        status.enabled
    }

    fn pairing_expiry(status: &SlackStatus) -> Option<u64> {
        status.active_pairing.as_ref().map(|p| p.expires_at)
    }

    fn end_pairing(status: &mut SlackStatus) {
        status.active_pairing = None;
    }

    fn is_paired(status: &SlackStatus, id: &String) -> bool {
        status.paired_channels.iter().any(|c| c.channel_id == *id)
    }

    fn is_bound(status: &SlackStatus, thread_id: &str) -> bool {
        status.bindings.iter().any(|b| b.thread_id == thread_id)
    }

    fn tested(
        status: Option<&SlackStatus>,
        thread_id: Option<String>,
        receipt: TestMessageResponse,
    ) -> TestedDestination {
        TestedDestination {
            bot_id: status.and_then(|s| s.bot_id.clone()),
            team_id: status.and_then(|s| s.team_id.clone()),
            thread_id,
            channel_id: receipt.channel_id,
            thread_ts: receipt.thread_ts,
        }
    }

    fn still_tested(tested: &TestedDestination, status: &SlackStatus) -> bool {
        tested.matches_status(status)
    }

    fn wipe(&mut self) {
        self.bot_token = TextEdit::default();
        self.app_token = TextEdit::default();
    }

    fn settle_form(bridge: &mut SlackBridge, next: &SlackStatus) {
        bridge.settle_token_form(next.configured, next.last_error.is_none());
    }
}

impl SlackBridge {
    pub(super) fn submit_tokens(&mut self, prefs: &Preferences, backend: &Backend, wake: &Waker) {
        if !self.accepts_write(prefs, backend) {
            return;
        }
        let configured = self.status.as_ref().is_some_and(|s| s.configured);
        let bot = self.own.bot_token.text.trim().to_owned();
        let app = self.own.app_token.text.trim().to_owned();
        if (!configured && (bot.is_empty() || app.is_empty()))
            || (configured && bot.is_empty() && app.is_empty())
        {
            self.token_error = Some(Slack::ERRORS.invalid_token);
            return;
        }
        self.token_error = None;
        self.start(
            prefs,
            backend,
            wake,
            Action::UpdateConfig(UpdateConfigRequest {
                bot_token: (!bot.is_empty()).then_some(bot),
                app_token: (!app.is_empty()).then_some(app),
                enabled: (!configured).then_some(true),
                ..UpdateConfigRequest::default()
            }),
        );
    }
}
