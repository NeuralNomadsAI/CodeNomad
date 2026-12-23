//! Discord's requests and its own part of the shared card state.
use super::{Action, Discord, DiscordBridge, TestedDestination};
use crate::{
    backend::Backend,
    settings::{
        Preferences,
        remote::bridge::{Challenge, ErrorKeys, Failure, Reply, Service},
    },
};
use codenomad_client::discord::{
    self, DiscordStatus, SetBindingRequest, TestMessageRequest, TestMessageResponse,
    UpdateConfigRequest,
};
use rune::{TextEdit, Waker};

fn failure(error: discord::Error) -> Failure {
    match error {
        discord::Error::Unauthorized => Failure::Unauthorized,
        discord::Error::Forbidden | discord::Error::NotFound => Failure::Refused,
        discord::Error::Invalid => Failure::Invalid,
        discord::Error::BadGateway => Failure::BadGateway,
        discord::Error::Unavailable => Failure::Unavailable,
    }
}

impl Service for Discord {
    type Status = DiscordStatus;
    type Config = UpdateConfigRequest;
    type Binding = SetBindingRequest;
    type Test = TestMessageRequest;
    type Receipt = TestMessageResponse;
    type Tested = TestedDestination;
    type PairId = String;

    const ERRORS: ErrorKeys = ErrorKeys {
        invalid_token: "remoteControl.discord.error.invalidToken",
        invalid_request: "remoteControl.discord.error.invalidRequest",
        verify_failed: "remoteControl.discord.error.verifyFailed",
        save_failed: "remoteControl.discord.error.saveFailed",
        action_failed: "remoteControl.discord.error.actionFailed",
    };
    const ATTESTS_REFUSED_WRITE: bool = true;

    async fn status(backend: &Backend) -> Result<DiscordStatus, Failure> {
        discord::status(backend).await.map_err(failure)
    }

    async fn write(backend: &Backend, action: Action) -> Reply<Self> {
        match action {
            Action::Refresh => Reply::Stale,
            Action::UpdateConfig(req) => {
                let had_token = req.bot_token.is_some();
                let status = discord::update_config(backend, &req).await;
                Reply::Updated(status.map_err(failure), had_token)
            }
            Action::DeleteConfig => {
                Reply::Deleted(discord::delete_config(backend).await.map_err(failure))
            }
            Action::CreatePairing => {
                let challenge = discord::create_pairing(backend).await;
                Reply::Paired(challenge.map_err(failure).map(|c| Challenge {
                    code: c.code,
                    expires_at: c.expires_at,
                    status: c.status,
                }))
            }
            Action::CancelPairing => {
                Reply::PairingCancelled(discord::cancel_pairing(backend).await.map_err(failure))
            }
            Action::Unpair(channel_id) => {
                let status = discord::unpair_channel(backend, &channel_id).await;
                Reply::Unpaired(status.map_err(failure))
            }
            Action::SetBinding { thread_id, request } => {
                let status = discord::set_binding(backend, &thread_id, &request).await;
                Reply::BindingUpdated(status.map_err(failure))
            }
            Action::RemoveBinding(thread_id) => {
                let status = discord::remove_binding(backend, &thread_id).await;
                Reply::BindingUpdated(status.map_err(failure))
            }
            Action::SendTest(req) => {
                let thread_id = req.thread_id.clone();
                let receipt = discord::send_test(backend, &req).await;
                Reply::TestSent(receipt.map_err(failure), thread_id)
            }
        }
    }

    fn take_dirty(prefs: &Preferences) -> bool {
        prefs.take_discord_dirty()
    }

    fn configured(status: &DiscordStatus) -> bool {
        status.configured
    }

    fn enabled(status: &DiscordStatus) -> bool {
        status.enabled
    }

    fn pairing_expiry(status: &DiscordStatus) -> Option<u64> {
        status.active_pairing.as_ref().map(|p| p.expires_at)
    }

    fn end_pairing(status: &mut DiscordStatus) {
        status.active_pairing = None;
    }

    fn is_paired(status: &DiscordStatus, id: &String) -> bool {
        status.paired_channels.iter().any(|c| c.channel_id == *id)
    }

    fn is_bound(status: &DiscordStatus, thread_id: &str) -> bool {
        status.bindings.iter().any(|b| b.thread_id == thread_id)
    }

    fn tested(
        status: Option<&DiscordStatus>,
        thread_id: Option<String>,
        receipt: TestMessageResponse,
    ) -> TestedDestination {
        TestedDestination {
            bot_id: status.and_then(|s| s.bot_id.clone()),
            thread_id,
            channel_id: receipt.channel_id,
        }
    }

    fn still_tested(tested: &TestedDestination, status: &DiscordStatus) -> bool {
        tested.matches_status(status)
    }

    fn wipe(&mut self) {
        self.token = TextEdit::default();
    }

    fn settle_form(bridge: &mut DiscordBridge, next: &DiscordStatus) {
        bridge.settle_token_form(next.configured, next.last_error.is_none());
    }
}

impl DiscordBridge {
    pub(super) fn submit_token(&mut self, prefs: &Preferences, backend: &Backend, wake: &Waker) {
        if !self.accepts_write(prefs, backend) {
            return;
        }
        let token = self.own.token.text.trim().to_owned();
        if token.is_empty() {
            self.token_error = Some(Discord::ERRORS.invalid_token);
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
