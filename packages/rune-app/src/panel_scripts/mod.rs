//! Right-panel extensions written in JavaScript/TypeScript (PsychoScript): the packages the
//! backend stores, the one panel each enabled package runs, and the application's side of their
//! permissions.

mod confirmation;
#[cfg(not(target_arch = "wasm32"))]
mod detached;
mod import;
mod poll;
mod runtime;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
#[cfg(not(target_arch = "wasm32"))]
mod viewport_stream;
#[cfg(target_arch = "wasm32")]
mod viewport_stream {
    use std::sync::Arc;

    use super::runtime::Shared;

    pub(super) struct DirectStream;

    impl DirectStream {
        pub(super) fn serves(&self, _session: Option<&str>) -> bool {
            false
        }

        pub(super) fn send_input(&self, _payload: &serde_json::Value) -> SendInput {
            SendInput::Fallback
        }
    }

    pub(super) enum SendInput {
        #[allow(dead_code)]
        Sent,
        #[allow(dead_code)]
        Full,
        Fallback,
    }

    pub(super) struct DirectEndpoint;

    impl DirectEndpoint {
        pub(super) fn from_state(_state: &serde_json::Value) -> Option<Self> {
            None
        }
    }

    pub(super) fn ensure_connected(
        _shared: &Arc<Shared>,
        _integration: &str,
        _endpoint: DirectEndpoint,
        _session: Option<String>,
        _initial_state: Option<serde_json::Value>,
        _wake: codenomad_client::Wake,
    ) {
    }

    pub(super) fn close(shared: &Shared, integration: &str, no_host: bool) {
        if no_host {
            shared.viewport_rgba.lock().unwrap().remove(integration);
            shared.viewport_frames.lock().unwrap().remove(integration);
            let mut pushed = shared.pushed_states.lock().unwrap();
            pushed.retain(|(key, _)| key != integration);
            shared.viewport_states.lock().unwrap().remove(integration);
            drop(pushed);
            *shared.arrived.lock().unwrap() = true;
        }
    }

    pub(super) fn reset(shared: &Shared) {
        shared.viewport_rgba.lock().unwrap().clear();
        shared.viewport_frames.lock().unwrap().clear();
        let mut pushed = shared.pushed_states.lock().unwrap();
        pushed.clear();
        shared.viewport_states.lock().unwrap().clear();
        drop(pushed);
        *shared.arrived.lock().unwrap() = true;
    }
}

use std::{cell::RefCell, collections::HashMap, rc::Rc, sync::Arc};

use codenomad_client::{
    Receiver, bounded,
    panel_scripts::{Installation, Package, transient_inventory_error},
};

use crate::{backend::Backend, platform};

#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) use confirmation::fixture_open as fixture_open_worktree_confirmation;
pub(crate) use confirmation::overlay as worktree_overlay;
pub(crate) fn worktree_confirmation_open(s: &crate::State) -> bool {
    s.panel_scripts.worktree_confirmation.is_some() && !confirmation::blocked_by_higher_modal(s)
}
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use detached::{detach_active, focus_if_detached};
pub(crate) use import::choose_zip;
pub(crate) use poll::poll;
pub(crate) use runtime::view;

type Listing = std::result::Result<Vec<Package>, ()>;
type Mutation = Result<(), &'static str>;
const RETRY_DELAY_SECS: f64 = 4.0;
const MAX_RETRY_DELAY_SECS: f64 = 60.0;
pub(super) const WIDE_THRESHOLD: f32 = 560.0;

pub(super) struct FailedLoad {
    pub(super) digest: String,
    pub(super) retry_once: bool,
}

async fn retry_read<T, F>(read: impl Fn() -> F) -> crate::history::Result<T>
where
    F: std::future::Future<Output = crate::history::Result<T>>,
{
    let result = read().await;
    if result.as_ref().is_err_and(transient_inventory_error) {
        platform::sleep(std::time::Duration::from_millis(250)).await;
        return read().await;
    }
    result
}

pub(crate) enum Catalogue {
    Unread,
    Reading,
    Listed(Vec<Package>),
    Failed,
}

// Written by hand: the style policy reviews every attribute macro, `#[default]` included.
#[allow(clippy::derivable_impls)]
impl Default for Catalogue {
    fn default() -> Self {
        Self::Unread
    }
}

/// One window's panel scripts.
#[derive(Default)]
pub(crate) struct Host {
    backend: Option<Backend>,
    packages: Vec<Package>,
    pub(crate) catalogue: Catalogue,
    listed: bool,
    list_demanded: bool,
    listing: Option<Receiver<crate::history::Result<Vec<Package>>>>,
    list_retry_at: Option<f64>,
    list_retry_failures: u32,
    list_failed: bool,
    cataloguing: Option<Receiver<Listing>>,
    changing: Option<(After, Receiver<Mutation>)>,
    import: import::Import,
    list_generation: u64,
    loading: HashMap<String, (String, u64, Receiver<runtime::Modules>)>,
    failed_loads: HashMap<String, FailedLoad>,
    panels: HashMap<String, runtime::Running>,
    /// The text fields of the panels in this window.
    fields: codenomad_panel_script::Fields,
    #[cfg(not(target_arch = "wasm32"))]
    detached: HashMap<String, detached::DetachedWindow>,
    session: Rc<RefCell<Option<String>>>,
    worktree_confirmation: Option<confirmation::Pending>,
    /// The package whose panel covers the right panel's own tabs.
    pub(crate) active: Option<String>,
    pub(crate) section_open: bool,
    /// What the Extensions section's search field holds.
    pub(crate) query: rune::edit::TextEdit,
    /// The catalogue package whose permissions are being read before installing.
    pub(crate) reviewed: Option<Package>,
    review_source: Option<ReviewSource>,
    /// The installed package as seen when the review opened.
    pub(crate) replaces: Option<Package>,
    /// Whether the review shows the package's repository and digest.
    pub(crate) details_open: bool,
    pub(crate) trusted: bool,
    /// The installed package, by id and digest, whose removal awaits confirmation.
    pub(crate) removal: Option<(String, String)>,
    /// The last change was refused or did not reach the backend.
    error: Option<&'static str>,
}

#[derive(Clone)]
enum ReviewSource {
    Catalogue,
    Integration(String),
    Zip(Arc<[u8]>),
}

/// What closes once a change has succeeded.
enum After {
    Nothing,
    CloseReview,
    CloseRemoval,
}

/// What a one-shot answer holds: `None` while it is awaited, `Some(None)` when its sender went
/// away without answering.
fn settled<T>(receive: &Receiver<T>) -> Option<Option<T>> {
    match receive.try_recv() {
        Ok(answer) => Some(Some(answer)),
        Err(codenomad_client::TryRecvError::Closed) => Some(None),
        Err(codenomad_client::TryRecvError::Empty) => None,
    }
}

fn scope(backend: &Backend) -> (&str, &str) {
    (backend.base.as_str(), backend.workspace.as_str())
}

impl Host {
    pub(super) fn is_detached_panel(&self, id: &str) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        return self.detached.contains_key(id);
        #[cfg(target_arch = "wasm32")]
        {
            let _ = id;
            false
        }
    }

    pub(crate) fn worktrees_changed(&self, workspace_id: &str) {
        if self
            .backend
            .as_ref()
            .is_some_and(|backend| backend.workspace == workspace_id)
        {
            for (id, panel) in &self.panels {
                if self.is_detached_panel(id) {
                    panel.note_suspended_worktrees_changed();
                } else {
                    panel.panel.worktrees_changed();
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            for window in self.detached.values() {
                window.worktrees_changed();
            }
        }
    }

    pub(crate) fn covers_status(&self) -> bool {
        self.active_panel().is_some()
    }

    /// Whether `id` is running and docked (not detached) so it can serve as the default first tab.
    pub(crate) fn can_activate_default(&self, id: &str) -> bool {
        self.panels.contains_key(id) && !self.is_detached_panel(id)
    }

    /// Whether a panel runs in its own floating window.
    pub(crate) fn has_floating(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        return !self.detached.is_empty();
        #[cfg(target_arch = "wasm32")]
        false
    }

    /// Closes any floating detached panel windows and marks their docked copies to resume on the
    /// next poll so switching tabs never orphans floating windows across parked tabs.
    pub(crate) fn close_detached(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            for (id, mut entry) in self.detached.drain() {
                entry.close();
                if let Some(running) = self.panels.get(&id) {
                    running.mark_resumed();
                }
            }
        }
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn is_detached(&self, id: &str) -> bool {
        self.detached.contains_key(id)
    }

    /// Package `id` wrote a note: its panels, docked or floating, read their notes again.
    pub(crate) fn notes_changed(&self, id: &str) {
        if let Some(running) = self.panels.get(id) {
            if self.is_detached_panel(id) {
                running.note_suspended_notes_changed();
            } else {
                running.panel.notes_changed();
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(window) = self.detached.get(id) {
            window.notes_changed();
        }
    }

    /// An OpenCode plugin pushed or invalidated data: notify matching mounted/floating panels.
    /// Session-scoped invalidations only deliver to panels when the window has a matching active
    /// session, never leaking foreign session IDs across workspaces.
    pub(crate) fn plugin_data_changed(
        &self,
        id: Option<&str>,
        plugin_id: &str,
        scope: &str,
        session_id: Option<&str>,
    ) {
        let is_global = scope == "global";
        let current_session = self.session.borrow().clone();
        if !is_global {
            let Some(active) = current_session.as_deref() else {
                return;
            };
            if session_id.is_some_and(|incoming| incoming != active) {
                return;
            }
        }
        let delivered_session = (!is_global).then_some(current_session.as_deref()).flatten();
        for package in &self.packages {
            let matches_package = id.is_some_and(|target| target == package.id)
                || package.plugin_id.as_deref().unwrap_or(&package.id) == plugin_id;
            if !matches_package {
                continue;
            }
            if let Some(running) = self.panels.get(&package.id) {
                if self.is_detached_panel(&package.id) {
                    running.note_suspended_plugin_data(is_global);
                } else {
                    running.panel.plugin_data_changed(scope, delivered_session);
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(window) = self.detached.get(&package.id) {
                window.plugin_data_changed(is_global);
            }
        }
    }

    pub(crate) fn installed(&self) -> &[Package] {
        &self.packages
    }

    pub(crate) fn error(&self) -> Option<&'static str> {
        if !self.failed_loads.is_empty() {
            return self.error.or(Some("panelExtensions.error"));
        }
        self.error
            .or(self.list_failed.then_some("panelExtensions.error"))
    }

    /// A change is under way, or the installed packages are being read: until they are known
    /// again, nothing else may change.
    pub(crate) fn busy(&self) -> bool {
        self.changing.is_some() || self.listing.is_some() || self.import.busy()
    }

    pub(crate) fn can_review(&self) -> bool {
        self.backend.is_some() && self.listed && !self.list_failed && !self.busy()
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn is_listed(&self) -> bool {
        self.listed
    }

    /// Updates the backend handle without starting network reads yet.
    pub(crate) fn attach(&mut self, backend: Option<&Backend>) {
        let backend = backend.filter(|backend| !backend.workspace.is_empty());
        let same = match (&self.backend, backend) {
            (Some(held), Some(next)) => {
                scope(held) == scope(next) && held.client.same_connection(&next.client)
            }
            (None, None) => true,
            _ => false,
        };
        if same {
            self.backend = backend.cloned();
            return;
        }
        *self = Host {
            backend: backend.cloned(),
            ..Host::default()
        };
    }

    /// Reads the installed packages again at the next `poll`: the store is the profile's, and
    /// another project's tab may have changed it while this one was away.
    pub(crate) fn revalidate(&mut self) {
        self.listed = false;
        self.list_retry_at = None;
        self.list_retry_failures = 0;
        self.list_generation = self.list_generation.wrapping_add(1);
        for failed in self.failed_loads.values_mut() {
            failed.retry_once = true;
        }
    }

    fn next_list_retry_delay(&mut self) -> f64 {
        let shift = self.list_retry_failures.min(4);
        self.list_retry_failures = self.list_retry_failures.saturating_add(1);
        (RETRY_DELAY_SECS * f64::from(1u32 << shift)).min(MAX_RETRY_DELAY_SECS)
    }

    pub(crate) fn revalidate_from(&mut self, backend: &Backend) {
        if self.backend.as_ref().is_some_and(|held| {
            held.base == backend.base && held.client.same_connection(&backend.client)
        }) {
            self.revalidate();
        }
    }

    /// Delivers a `panelPluginData` invalidation from the launcher/workspace stream only when it
    /// originates from the backend currently bound to `self.panel_scripts`.
    pub(crate) fn plugin_data_changed_from(
        &self,
        backend: &Backend,
        id: Option<&str>,
        plugin_id: &str,
        scope: &str,
        session_id: Option<&str>,
    ) {
        if self.backend.as_ref().is_some_and(|held| {
            held.base == backend.base && held.client.same_connection(&backend.client)
        }) {
            self.plugin_data_changed(id, plugin_id, scope, session_id);
        }
    }

    /// Follows the conversation's backend: another backend or workspace starts afresh, the
    /// same one only brings its session. Network reads wait until `poll` sees a visible panel.
    pub(crate) fn bind(&mut self, backend: Option<&Backend>) {
        self.attach(backend);
        self.list_generation = self.list_generation.wrapping_add(1);
        self.failed_loads.clear();
    }

    fn list(&mut self, wake: &codenomad_client::Wake) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.listed = true;
        self.list_retry_at = None;
        let ((send, receive), wake) = (bounded(1), wake.clone());
        platform::spawn(async move {
            let _ = send
                .send(retry_read(|| backend.panel_scripts()).await)
                .await;
            wake();
        });
        self.listing = Some(receive);
    }

    /// Shows or hides the Extensions section; its first opening reads the online catalogue.
    pub(crate) fn open_section(&mut self, wake: &codenomad_client::Wake) {
        self.section_open = !self.section_open;
        if self.section_open {
            if matches!(self.catalogue, Catalogue::Unread | Catalogue::Failed) {
                self.read_catalogue(wake);
            }
        } else {
            self.forget_pending();
        }
    }

    fn read_catalogue(&mut self, wake: &codenomad_client::Wake) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let ((send, receive), wake) = (bounded(1), wake.clone());
        platform::spawn(async move {
            let _ = send
                .send(backend.panel_script_catalog().await.map_err(|_| ()))
                .await;
            wake();
        });
        (self.catalogue, self.cataloguing) = (Catalogue::Reading, Some(receive));
    }

    /// Reads the installed packages and the catalogue again.
    pub(crate) fn refresh(&mut self, wake: &codenomad_client::Wake) {
        if self.reading() || self.changing.is_some() {
            return;
        }
        self.error = None;
        self.list_retry_failures = 0;
        self.list_generation = self.list_generation.wrapping_add(1);
        self.failed_loads.clear();
        self.list(wake);
        self.read_catalogue(wake);
    }

    /// Whether the catalogue or the installed packages are being read.
    pub(crate) fn reading(&self) -> bool {
        self.cataloguing.is_some() || self.listing.is_some()
    }

    /// The catalogue's packages, empty until it is read.
    pub(crate) fn offered(&self) -> &[Package] {
        match &self.catalogue {
            Catalogue::Listed(packages) => packages,
            _ => &[],
        }
    }

    /// One change at a time: its outcome is settled in `poll`.
    fn change<F>(
        &mut self,
        wake: &codenomad_client::Wake,
        after: After,
        run: impl FnOnce(Backend) -> F,
    ) where
        F: std::future::Future<Output = Mutation> + platform::TaskBound + 'static,
    {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if !self.can_review() {
            return;
        }
        self.error = None;
        let ((send, receive), wake, work) = (bounded(1), wake.clone(), run(backend));
        platform::spawn(async move {
            let _ = send.send(work.await).await;
            wake();
        });
        self.changing = Some((after, receive));
    }

    /// Shows or hides an installed package's tab: an enabled package runs its panel.
    pub(crate) fn set_enabled(
        &mut self,
        package: &Package,
        enabled: bool,
        wake: &codenomad_client::Wake,
    ) {
        let (id, digest) = (package.id.clone(), package.digest.clone());
        self.change(wake, After::Nothing, |backend| async move {
            backend
                .change_panel_script(&id, &digest, Some(enabled))
                .await
                .map_err(|_| "panelExtensions.error")
        });
    }

    /// Opens the catalogue or integration-bundled package's review before installing.
    pub(crate) fn review(&mut self, package: Package) {
        if self.can_review() {
            let source = match package.integration_id.clone() {
                Some(integration_id) => ReviewSource::Integration(integration_id),
                None => ReviewSource::Catalogue,
            };
            self.review_package(package, source);
        }
    }

    fn review_package(&mut self, package: Package, source: ReviewSource) {
        self.close_review();
        self.error = None;
        self.replaces = self
            .packages
            .iter()
            .find(|installed| installed.id == package.id)
            .cloned();
        (self.reviewed, self.removal) = (Some(package), None);
        self.review_source = Some(source);
    }

    pub(crate) fn close_review(&mut self) {
        (self.reviewed, self.replaces) = (None, None);
        self.review_source = None;
        (self.trusted, self.details_open) = (false, false);
    }

    /// Forgets what was being decided: a review or a removal does not survive its section
    /// being closed.
    pub(crate) fn forget_pending(&mut self) {
        self.close_review();
        self.removal = None;
        self.import = import::Import::default();
    }

    /// Installs the reviewed package once its author is trusted.
    pub(crate) fn install(&mut self, wake: &codenomad_client::Wake) {
        let Some(package) = self.reviewed.clone().filter(|_| self.trusted) else {
            return;
        };
        let Some(source) = self.review_source.clone() else {
            return;
        };
        let enable = self
            .replaces
            .as_ref()
            .is_none_or(|old| old.enabled && old.digest != package.digest);
        let replaces = self.replaces.as_ref().map(|package| package.digest.clone());
        self.change(wake, After::CloseReview, |backend| async move {
            let installed = match source {
                ReviewSource::Catalogue => backend
                    .install_panel_script(&package, replaces.as_deref())
                    .await
                    .map_err(|_| "panelExtensions.error"),
                ReviewSource::Integration(integration_id) => backend
                    .install_integration_panel_script(
                        &integration_id,
                        &package,
                        replaces.as_deref(),
                    )
                    .await
                    .map_err(|_| "panelExtensions.error"),
                ReviewSource::Zip(bytes) => backend
                    .install_panel_script_zip(&bytes, &package, replaces.as_deref())
                    .await
                    .map_err(|error| {
                        if error == codenomad_client::panel_scripts::ZipError::TooLarge {
                            "panelExtensions.error"
                        } else {
                            import::error_key(error)
                        }
                    }),
            }?;
            if installed == Installation::SeparateActivation && enable {
                backend
                    .change_panel_script(&package.id, &package.digest, Some(true))
                    .await
                    .map_err(|_| "panelExtensions.activationFailed")?;
            }
            Ok(())
        });
    }

    /// Asks before removing: `remove` acts on the package named here.
    pub(crate) fn ask_removal(&mut self, package: &Package) {
        self.removal = Some((package.id.clone(), package.digest.clone()));
    }

    pub(crate) fn remove(&mut self, wake: &codenomad_client::Wake) {
        let Some((id, digest)) = self.removal.clone() else {
            return;
        };
        self.change(wake, After::CloseRemoval, |backend| async move {
            backend
                .change_panel_script(&id, &digest, None)
                .await
                .map_err(|_| "panelExtensions.error")
        });
    }
}
