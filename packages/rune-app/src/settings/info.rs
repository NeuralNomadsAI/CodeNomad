use super::{ExternalLink, Preferences};
use crate::{platform, strings::t};
use codenomad_client::{
    Receiver, Sender, TryRecvError, bounded,
    settings::{
        info::{metadata, metadata_across_restart},
        server_admin::{self as server_admin_client, INSTALL_TIMEOUT},
    },
};
use rune::{El, Waker};
#[cfg(any(target_arch = "wasm32", mobile, test))]
use rune_theme_codenomad::layout;
use rune_theme_codenomad::settings as chrome;
use serde_json::Value;

#[cfg(not(target_arch = "wasm32"))]
use platform::updater::{CheckResult, UpdateFeed};

mod connectivity;
mod diagnostics;
mod server_admin;
mod updater;
mod view;
use connectivity::{addresses, listening_mode, server_os};
#[cfg(not(target_arch = "wasm32"))]
use updater::{DesktopRelease, DesktopUpdateStatus};

#[cfg(all(test, not(any(target_arch = "wasm32", mobile))))]
mod connected_tests;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod update_tests;

const FEEDS: [&str; 3] = ["stable", "preview", "alpha"];

fn read_meta(
    backend: &crate::backend::Backend,
    wake: &Waker,
    restarting: bool,
    expected: Option<String>,
    restart_start_id: Option<Value>,
) -> (Sender<()>, Receiver<Result<Value, &'static str>>) {
    let (cancel, cancelled) = bounded(1);
    let (out, reply) = bounded(1);
    let (backend, wake) = (backend.clone(), wake.clone());
    platform::spawn(async move {
        let read = async {
            if restarting
                && expected.is_none()
                && let Some(before) = restart_start_id.as_ref()
            {
                return server_admin_client::wait_for_restart(&backend, before)
                    .await
                    .map_err(|lost| {
                        if lost {
                            "remoteBrowse.unreachable"
                        } else {
                            "settings.info.actions.failed"
                        }
                    });
            }
            let mut delay = 2;
            let mut unchanged = std::time::Duration::ZERO;
            loop {
                if !restarting {
                    return metadata(&backend)
                        .await
                        .map_err(|_| "settings.info.connectivity.loadFailed");
                }
                if let Ok(meta) = metadata_across_restart(&backend).await {
                    if expected
                        .as_ref()
                        .is_none_or(|version| meta["serverVersion"] == *version)
                    {
                        return Ok(meta);
                    }
                    // A lost receipt can precede a long download. Only count answers
                    // from an idle host before offering a manual retry.
                    if meta["updateInProgress"] == true {
                        unchanged = std::time::Duration::ZERO;
                    } else if unchanged >= INSTALL_TIMEOUT {
                        return Err("settings.info.connectivity.loadFailed");
                    } else {
                        unchanged += std::time::Duration::from_secs(delay);
                    }
                } else {
                    unchanged = std::time::Duration::ZERO;
                }
                platform::sleep(std::time::Duration::from_secs(delay)).await;
                delay = (delay * 2).min(16);
            }
        };
        if let Some(value) = platform::reads::cancellable(&cancelled, read).await
            && out.send(value).await.is_ok()
        {
            wake();
        }
    });
    (cancel, reply)
}

#[derive(Default)]
pub(super) struct Info {
    owner: Option<String>,
    value: Option<Value>,
    flight: Option<(Sender<()>, Receiver<Result<Value, &'static str>>)>,
    failed: bool,
    refresh: bool,
    feed_unconfirmed: bool,
    feed_picker_open: bool,
    support_open: ExternalLink,
    release_open: ExternalLink,
    diagnostics: diagnostics::Diagnostics,
    server_admin: server_admin::ServerAdmin,
    #[cfg(not(target_arch = "wasm32"))]
    updater_check: Option<Receiver<CheckResult>>,
    #[cfg(not(target_arch = "wasm32"))]
    updater_install: Option<Receiver<platform::updater::InstallProgress>>,
    #[cfg(not(target_arch = "wasm32"))]
    updater_release: Option<DesktopRelease>,
    #[cfg(not(target_arch = "wasm32"))]
    updater_status: Option<DesktopUpdateStatus>,
    #[cfg(not(target_arch = "wasm32"))]
    updater_checked_feed: Option<UpdateFeed>,
    #[cfg(not(target_arch = "wasm32"))]
    updater_trigger: bool,
    #[cfg(not(target_arch = "wasm32"))]
    install_requested: bool,
    #[cfg(all(test, not(any(target_arch = "wasm32", mobile))))]
    simulate_install: bool,
    #[cfg(mobile)]
    apk_open: Option<(String, Receiver<Result<bool, String>>)>,
    #[cfg(any(target_arch = "wasm32", mobile, test))]
    announced: [Option<&'static str>; 4],
}

impl Info {
    #[cfg(any(target_arch = "wasm32", mobile, test))]
    pub fn announce(&mut self, prefs: &Preferences, tx: &mut rune::Tx) {
        let notices = [
            self.release_open
                .failed()
                .then_some("settings.info.actions.failed"),
            prefs
                .update_feed_failed()
                .then_some("settings.info.updates.feed.saveFailed"),
            self.failed
                .then_some("settings.info.connectivity.loadFailed"),
            self.diagnostics.feedback(),
        ];
        let changed: Vec<_> = notices
            .into_iter()
            .zip(self.announced)
            .filter_map(|(next, old)| next.filter(|key| Some(*key) != old))
            .collect();
        if !changed.is_empty() {
            // Rune keeps one announcement per frame. Say new notices together.
            let message = changed
                .iter()
                .map(|key| t(key))
                .collect::<Vec<_>>()
                .join(" · ");
            if changed.iter().all(|key| key.ends_with(".copied")) {
                layout::announce_polite(tx, message);
            } else {
                layout::announce_alert(tx, &message);
            }
        }
        self.announced = notices;
    }

    pub fn close(&mut self) {
        let mut release_open = std::mem::take(&mut self.release_open);
        release_open.clear();
        let mut support_open = std::mem::take(&mut self.support_open);
        support_open.clear();
        let mut diagnostics = std::mem::take(&mut self.diagnostics);
        diagnostics.reset();
        *self = Self {
            release_open,
            support_open,
            diagnostics,
            ..Self::default()
        };
    }

    pub(super) fn poll_with_servers(
        &mut self,
        prefs: &Preferences,
        servers_support: super::opencode::remote::ServersSupport,
        wake: &Waker,
    ) -> bool {
        let backend = prefs.backend.as_ref().filter(|_| prefs.can_retry());
        let owner = backend.map(|backend| backend.client_id.as_str());
        let mut changed = owner != self.owner.as_deref();
        if changed {
            self.close();
            self.owner = owner.map(str::to_owned);
            self.refresh = true;
        }
        changed |= self.diagnostics.poll(backend, wake);
        // Consume a completed read before polling the controls. An idle browser
        // may have no further frame in which to check that computer's offer.
        if let Some((_, reply)) = &self.flight
            && let result @ (Ok(_) | Err(TryRecvError::Closed)) = reply.try_recv()
        {
            let outcome = result.unwrap_or(Err("settings.info.connectivity.loadFailed"));
            self.flight = None;
            self.failed = matches!(
                outcome,
                Err("settings.info.connectivity.loadFailed" | "remoteBrowse.unreachable")
            );
            if self.server_admin.is_local() {
                self.server_admin
                    .metadata_finished(outcome.as_ref().err().copied());
            }
            if let Ok(value) = outcome {
                self.feed_unconfirmed = !has_reported_feed(&value)
                    && (value.get("updateFeed").is_some()
                        || self.feed_unconfirmed
                        || self.value.as_ref().is_some_and(has_reported_feed));
                self.value = Some(value);
            }
            changed = true;
        }
        let local_meta = self.current(prefs).cloned();
        changed |= self
            .server_admin
            .poll(prefs, servers_support, wake, local_meta.as_ref());
        if self.server_admin.take_local_refresh() {
            if self.server_admin.awaiting_restart {
                self.flight = None;
            }
            self.refresh = true;
            changed = true;
        }
        if self.flight.is_some() || prefs.update_feed_pending() {
            return changed;
        }
        if let Some(backend) = backend
            && std::mem::take(&mut self.refresh)
        {
            let restarting = self.server_admin.is_local() && self.server_admin.awaiting_restart;
            self.flight = Some(read_meta(
                backend,
                wake,
                restarting,
                self.server_admin.expected_version.clone(),
                self.server_admin.restart_start_id.clone(),
            ));
            changed = true;
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let start_check = |feed| platform::updater::check_async(feed, wake.clone());
            // Play Store builds update outside the app; direct Android APKs and iOS check GitHub.
            let mobile_updates_disabled =
                cfg!(target_os = "android") && !platform::updater::supported_for_current_install();
            let enabled = !cfg!(test)
                && !mobile_updates_disabled
                && !rune_theme_codenomad::shell::is_headless();
            changed |= self.poll_desktop_updater(wake, enabled.then_some(start_check), backend);
        }
        changed
    }

    pub(super) fn current<'a>(&'a self, prefs: &Preferences) -> Option<&'a Value> {
        let owner = prefs.backend.as_ref().filter(|_| prefs.can_retry())?;
        if self.owner.as_deref() != Some(&owner.client_id) {
            return None;
        }
        self.value.as_ref()
    }

    #[cfg(test)]
    pub(super) fn fixture_meta(&mut self, prefs: &Preferences, value: Value) {
        self.owner = prefs.backend.as_ref().map(|b| b.client_id.clone());
        self.value = Some(value);
        self.failed = false;
        self.flight = None;
    }

    pub(super) fn change_feed(&mut self, prefs: &mut Preferences, feed: &'static str) {
        if !self.failed
            && self.flight.is_none()
            && !prefs.update_feed_pending()
            && self
                .current(prefs)
                .is_some_and(|value| value["updateFeed"] != feed)
        {
            prefs.stage_update_feed(feed);
            self.feed_unconfirmed = true;
            self.refresh = true;
        }
    }
}

fn row(label: &str, value: Option<&str>) -> El {
    chrome::info_row(t(label), value.unwrap_or("—"), value.is_none())
}

fn value_text(value: &Value) -> Option<&str> {
    value.as_str().filter(|value| {
        !value.is_empty() && value.len() <= 4096 && !value.contains(char::is_control)
    })
}

fn ui_version(meta: &Value) -> Option<&str> {
    let version = value_text(&meta["ui"]["version"]);
    #[cfg(not(target_arch = "wasm32"))]
    let version = version
        .filter(|_| !cfg!(mobile))
        .or_else(|| Some(platform::updater::current_app_version()));
    version
}

fn has_reported_feed(meta: &Value) -> bool {
    value_text(&meta["updateFeed"]).is_some_and(|feed| FEEDS.contains(&feed))
}
