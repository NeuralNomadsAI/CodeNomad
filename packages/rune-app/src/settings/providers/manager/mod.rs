//! State machine, async orchestration, and main view for Preferences -> Providers (Models).
mod accounts_ops;
mod auth_flow;
mod connect;
mod poll;
mod view;

use crate::{backend::Backend, settings::ExternalLink, strings::t};
#[cfg(test)]
use codenomad_client::bounded;
use codenomad_client::{
    Receiver, Sender,
    settings::provider_auth::{
        AccountSelection, AttemptPoll, AuthError, AuthMethod, CatalogSnapshot, OAuthAttempt,
        initial_form_answers,
    },
};
use rune::{TextEdit, Tx};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, atomic::AtomicBool},
};
pub(super) use view::{unique_labels, unique_labels_stable};

const POLL_INTERVAL_S: f64 = 1.0;
const MAX_RENAME_LEN: usize = 256;
#[cfg(test)]
pub(super) const SEARCH_INPUT_MODE: rune::InputMode = rune::InputMode::Search;
#[cfg(test)]
pub(super) const SEARCH_AUTOFILL: rune::Autofill = rune::Autofill::Off;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum PickerId {
    ConnectProvider,
    AuthMethod,
    FormField(String),
    Account(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AuthStage {
    Prompts,
    Authorizing,
    Code,
    Waiting,
    Error,
}

#[derive(Clone, Debug)]
pub(super) enum ErrorCopy {
    Key(&'static str),
    Raw(String),
}

impl ErrorCopy {
    pub(super) fn as_str(&self) -> &str {
        match self {
            Self::Key(key) => t(key),
            Self::Raw(msg) => msg.as_str(),
        }
    }
}

#[derive(Clone, Debug)]
pub(super) enum AccountAction {
    Activate {
        integration_id: String,
        credential_id: String,
    },
    Rename {
        integration_id: String,
        credential_id: String,
        label: String,
        edit_revision: u64,
    },
    Remove {
        integration_id: String,
        credential_id: String,
    },
    AutoSelect {
        integration_id: String,
        enabled: bool,
    },
}

impl AccountAction {
    fn integration_id(&self) -> &str {
        match self {
            Self::Activate { integration_id, .. }
            | Self::Rename { integration_id, .. }
            | Self::Remove { integration_id, .. }
            | Self::AutoSelect { integration_id, .. } => integration_id,
        }
    }
}

pub(super) struct RenameDraft {
    pub text: TextEdit,
    pub dirty: bool,
    pub editing: bool,
    pub revision: u64,
}

pub(super) struct ConnectFlow {
    pub provider_id: String,
    pub methods: Vec<AuthMethod>,
    pub method_index: usize,
    pub stage: AuthStage,
    pub api_key: TextEdit,
    pub oauth_code: TextEdit,
    pub form_answers: BTreeMap<String, Value>,
    pub form_edits: BTreeMap<String, TextEdit>,
    pub form_touched: BTreeSet<String>,
    pub oauth: Option<OAuthAttempt>,
    pub command_attempt: Option<String>,
    pub command_status: Option<String>,
    pub error: Option<ErrorCopy>,
    pub launch_blocked: bool,
    pub link_copied: bool,
    pub return_focus: Option<String>,
    pending_submit: bool,
    pending_code_submit: bool,
    pending_url_launch: bool,
    #[cfg(target_arch = "wasm32")]
    pending_popup: Option<web_sys::Window>,
    next_poll_at: Option<f64>,
    operation_seq: u64,
    active_directory: Option<String>,
    active_workspace: Option<String>,
    active_backend: Option<Backend>,
}

impl ConnectFlow {
    fn new(
        provider_id: String,
        methods: Vec<AuthMethod>,
        return_focus: Option<String>,
        seq: u64,
    ) -> Self {
        let form_fields = methods.first().map(AuthMethod::form).unwrap_or(&[]);
        let form_answers = initial_form_answers(form_fields);
        let form_edits = connect::seed_form_edits(form_fields, &form_answers);
        Self {
            provider_id,
            methods,
            method_index: 0,
            stage: AuthStage::Prompts,
            api_key: TextEdit::new(""),
            oauth_code: TextEdit::new(""),
            form_answers,
            form_edits,
            form_touched: BTreeSet::new(),
            oauth: None,
            command_attempt: None,
            command_status: None,
            error: None,
            launch_blocked: false,
            link_copied: false,
            return_focus,
            pending_submit: false,
            pending_code_submit: false,
            pending_url_launch: false,
            #[cfg(target_arch = "wasm32")]
            pending_popup: None,
            next_poll_at: None,
            operation_seq: seq,
            active_directory: None,
            active_workspace: None,
            active_backend: None,
        }
    }

    pub(super) fn selected_method(&self) -> Option<&AuthMethod> {
        self.methods
            .get(self.method_index)
            .or_else(|| self.methods.first())
    }

    fn close_pending_popup(&mut self) {
        #[cfg(target_arch = "wasm32")]
        if let Some(popup) = self.pending_popup.take()
            && !popup.closed().unwrap_or(true)
        {
            let _ = popup.close();
        }
    }

    fn wipe_secrets(&mut self) {
        self.api_key = TextEdit::new("");
        self.oauth_code = TextEdit::new("");
        self.close_pending_popup();
    }
}

#[cfg(target_arch = "wasm32")]
impl Drop for ConnectFlow {
    fn drop(&mut self) {
        self.close_pending_popup();
    }
}

enum AuthFlightOutcome {
    Done,
    OAuthStarted(OAuthAttempt),
    CommandStarted(String),
    Failed(AuthError),
}

enum AuthHandover {
    Pending,
    Ready(AuthFlightOutcome),
    Cancelled,
}

enum AccountFlightOutcome {
    Done,
    AutoSelect(AccountSelection),
    Failed(AuthError),
}

type CatalogFlight = (Sender<()>, Receiver<Result<CatalogSnapshot, AuthError>>);
type AuthFlight = (u64, Sender<()>, Arc<Mutex<AuthHandover>>);
type PollFlight = (u64, Sender<()>, Receiver<Result<AttemptPoll, AuthError>>);
type AccountFlight = (
    AccountAction,
    Sender<()>,
    Arc<AtomicBool>,
    Receiver<AccountFlightOutcome>,
);

pub(super) struct Manager {
    pub expanded: bool,
    scope: Option<(String, String, Option<String>)>,
    authority: u64,
    seen_location: Option<u64>,
    seen: Option<u64>,
    snapshot_rev: Option<u64>,
    refresh_nonce: u64,
    flight: Option<CatalogFlight>,
    pub snapshot: Option<CatalogSnapshot>,
    pub load_error: Option<ErrorCopy>,
    pub selected_provider_id: Option<String>,
    pub open_picker: Option<PickerId>,
    pub open_info_key: Option<String>,
    pub connect: Option<ConnectFlow>,
    auth_flight: Option<AuthFlight>,
    poll_flight: Option<PollFlight>,
    #[cfg(target_arch = "wasm32")]
    pending_copy: Option<String>,
    #[cfg(target_arch = "wasm32")]
    copy_flight: Option<(u64, Receiver<bool>)>,
    pending_account: Option<AccountAction>,
    account_flight: Option<AccountFlight>,
    #[cfg(target_os = "android")]
    unconfirmed_write: bool,
    pub account_errors: BTreeMap<String, ErrorCopy>,
    renames: BTreeMap<(String, String), RenameDraft>,
    external_link: ExternalLink,
    external_link_key: Option<String>,
    oauth_link: ExternalLink,
    oauth_launch_tracked: bool,
    op_counter: u64,
    clock: f64,
    fallback_edit: TextEdit,
}

impl Default for Manager {
    fn default() -> Self {
        Self {
            expanded: true,
            scope: None,
            authority: 0,
            seen_location: None,
            seen: None,
            snapshot_rev: None,
            refresh_nonce: 0,
            flight: None,
            snapshot: None,
            load_error: None,
            selected_provider_id: None,
            open_picker: None,
            open_info_key: None,
            connect: None,
            auth_flight: None,
            poll_flight: None,
            #[cfg(target_arch = "wasm32")]
            pending_copy: None,
            #[cfg(target_arch = "wasm32")]
            copy_flight: None,
            pending_account: None,
            account_flight: None,
            #[cfg(target_os = "android")]
            unconfirmed_write: false,
            account_errors: BTreeMap::new(),
            renames: BTreeMap::new(),
            external_link: ExternalLink::default(),
            external_link_key: None,
            oauth_link: ExternalLink::default(),
            oauth_launch_tracked: false,
            op_counter: 1,
            clock: 0.0,
            fallback_edit: TextEdit::new(""),
        }
    }
}

impl Manager {
    #[cfg(target_os = "android")]
    pub(super) fn has_unresolved_write(&self) -> bool {
        self.auth_flight.is_some() || self.account_flight.is_some() || self.unconfirmed_write
    }

    pub(super) fn toggle(&mut self) {
        #[cfg(target_os = "android")]
        let unconfirmed_write =
            self.unconfirmed_write || self.auth_flight.is_some() || self.account_flight.is_some();
        self.cancel_remote_attempt();
        self.cancel_account_flight();
        let next = !self.expanded;
        *self = Self {
            expanded: next,
            #[cfg(target_os = "android")]
            unconfirmed_write,
            ..Self::default()
        };
    }

    pub(super) fn suspend(&mut self) {
        #[cfg(target_os = "android")]
        let unconfirmed_write =
            self.unconfirmed_write || self.auth_flight.is_some() || self.account_flight.is_some();
        self.cancel_remote_attempt();
        self.cancel_account_flight();
        let expanded = self.expanded;
        *self = Self {
            expanded,
            #[cfg(target_os = "android")]
            unconfirmed_write,
            ..Self::default()
        };
    }

    pub(super) fn cancel_on_hide(&mut self) -> bool {
        let had_active = self.connect.is_some()
            || self.open_picker.is_some()
            || self.open_info_key.is_some()
            || self.auth_flight.is_some()
            || self.poll_flight.is_some()
            || self.flight.is_some()
            || self.seen.is_some()
            || self.account_flight.is_some()
            || self.pending_account.is_some();
        if !had_active {
            return false;
        }
        #[cfg(target_os = "android")]
        if self.auth_flight.is_some() || self.account_flight.is_some() {
            self.unconfirmed_write = true;
        }
        self.cancel_remote_attempt();
        self.cancel_account_flight();
        if let Some(mut flow) = self.connect.take() {
            flow.wipe_secrets();
        }
        self.open_picker = None;
        self.open_info_key = None;
        self.flight = None;
        self.seen = None;
        self.snapshot_rev = None;
        self.load_error = None;
        self.external_link.clear();
        self.external_link_key = None;
        self.oauth_link.clear();
        self.oauth_launch_tracked = false;
        true
    }

    pub(super) fn modal_open(&self) -> bool {
        self.connect.is_some()
    }

    pub(super) fn dismiss_modal(&mut self, tx: &mut Tx) -> bool {
        if self.connect.is_some() {
            self.close_connect_modal(tx);
            true
        } else {
            self.open_picker.take().is_some()
        }
    }

    pub(super) fn toggle_picker(&mut self, id: PickerId) {
        if self.open_picker.as_ref() == Some(&id) {
            self.open_picker = None;
        } else {
            self.open_picker = Some(id);
        }
    }

    pub(super) fn close_picker(&mut self) {
        self.open_picker = None;
    }

    pub(super) fn toggle_info(&mut self, key: String) {
        if self.open_info_key.as_deref() == Some(key.as_str()) {
            self.open_info_key = None;
        } else {
            self.open_info_key = Some(key);
        }
    }

    pub(super) fn request_refresh(&mut self) {
        self.refresh_nonce = self.refresh_nonce.wrapping_add(1);
        self.seen = None;
        self.load_error = None;
    }

    pub(super) fn select_configurable_provider(&mut self, id: String) {
        self.selected_provider_id = Some(id);
    }

    pub(super) fn provider_name(&self, id: &str) -> String {
        self.snapshot
            .as_ref()
            .and_then(|s| s.providers.iter().find(|p| p.id == id))
            .map(|p| p.name.clone())
            .unwrap_or_else(|| id.to_owned())
    }

    pub(super) fn methods_for(&self, id: &str) -> Vec<AuthMethod> {
        self.snapshot
            .as_ref()
            .and_then(|s| s.providers.iter().find(|p| p.id == id))
            .map(|p| p.methods.clone())
            .unwrap_or_default()
    }

    pub(super) fn any_account_busy(&self) -> bool {
        self.account_flight.is_some() || self.pending_account.is_some()
    }

    pub(super) fn location_stale(&self) -> bool {
        self.flight.is_some() || self.load_error.is_some() || self.snapshot_rev != self.seen
    }

    #[cfg(test)]
    pub(super) fn settled(&self) -> bool {
        self.flight.is_none() && (self.snapshot.is_some() || self.load_error.is_some())
    }

    #[cfg(test)]
    pub(super) fn poll_flight_active(&self) -> bool {
        self.poll_flight.is_some()
    }

    #[cfg(test)]
    pub(super) fn set_loading_for_test(&mut self, loading: bool) {
        self.flight = loading.then(|| {
            let (cancel, _) = bounded(1);
            let (_, rx) = bounded(1);
            (cancel, rx)
        });
    }

    #[cfg(test)]
    pub(super) fn catalog_flight_active(&self) -> bool {
        self.flight.is_some()
    }

    #[cfg(test)]
    pub(super) fn auth_handover_ready(&self) -> bool {
        self.auth_flight.as_ref().is_some_and(|(_, _, handover)| {
            matches!(*handover.lock().unwrap(), AuthHandover::Ready(_))
        })
    }

    fn has_queued_user_write(&self) -> bool {
        self.pending_account.is_some()
            || self
                .connect
                .as_ref()
                .is_some_and(|flow| flow.pending_submit || flow.pending_code_submit)
    }
}
