//! Local view rendering for Settings -> Info.
use super::{FEEDS, Info, Preferences, connectivity::connectivity, row, ui_version, value_text};
use crate::{
    platform,
    strings::{locale, t},
};
use rune::{El, col, text};
use rune_theme_codenomad::{
    info_trigger,
    layout::{self, Layout},
    settings as chrome,
};
use serde_json::Value;
use std::{cell::RefCell, rc::Rc};

#[cfg(not(target_arch = "wasm32"))]
use super::updater::DesktopUpdateStatus;

impl Info {
    pub(super) fn local_view<S: 'static>(
        &self,
        shared: &Rc<RefCell<Preferences>>,
        layers: &mut Vec<El>,
        access: fn(&mut S) -> Option<&mut Info>,
        remote: Option<fn(&mut S)>,
    ) -> El {
        let prefs = shared.borrow();
        let value = self.current(&prefs).unwrap_or(&Value::Null);
        let feed = FEEDS.iter().position(|feed| value["updateFeed"] == *feed);
        #[cfg(not(target_arch = "wasm32"))]
        let updater_busy = self.updater_check.is_some() || self.updater_install.is_some();
        #[cfg(target_arch = "wasm32")]
        let updater_busy = false;
        #[cfg(mobile)]
        let updater_busy = updater_busy || self.apk_open.is_some();
        let busy = self.flight.is_some() || prefs.update_feed_pending() || updater_busy;
        let (latest, download_link, can_install) = self.update_release(value);
        #[cfg(not(target_arch = "wasm32"))]
        let can_install = can_install && self.install_ready(prefs.backend.as_ref(), value);
        #[cfg(not(target_arch = "wasm32"))]
        let desktop_status = self
            .updater_status
            .as_ref()
            .filter(|_| self.check_matches(value) || self.updater_install.is_some());
        let version =
            value_text(&value["serverVersion"]).or_else(|| value_text(&value["ui"]["version"]));
        let ui = ui_version(value);
        let ui_source = value_text(&value["ui"]["source"]).filter(|source| *source != "missing");
        let client = platform::diagnostics::Client::snapshot();
        let mut about_rows = vec![row("settings.info.version.app", version)];
        if let Some(version) = ui {
            about_rows.push(row("settings.info.version.ui", Some(version)));
        }
        if let Some(source) = ui_source {
            about_rows.push(row("settings.info.version.uiSource", Some(source)));
        }
        about_rows.push(row("settings.info.runtime.type", Some(client.runtime)));
        about_rows.push(row("settings.info.runtime.platform", Some(client.platform)));
        about_rows.push(row(
            "settings.info.runtime.os",
            Some(&self.diagnostics.os()),
        ));
        let about = rune_theme_codenomad::card::Card::section()
            .child(chrome::card_title_with_icon(
                t("settings.section.info.title"),
                chrome::INFO_CARD_ICON,
            ))
            .child(chrome::divided_rows(about_rows))
            .build();

        let update = shared.clone();
        let mut update_actions = layout::action_row();
        let mut has_download_button = false;
        if can_install {
            #[cfg(not(target_arch = "wasm32"))]
            {
                update_actions = update_actions.child(layout::button(
                    t("releases.desktop.install"),
                    busy || self.failed,
                    move |s: &mut S| {
                        if let Some(info) = access(s) {
                            info.install_requested = true;
                            info.release_open.clear();
                        }
                    },
                ));
            }
        } else if let Some(url) = download_link {
            has_download_button = true;
            #[cfg(mobile)]
            let download_prefs = shared.clone();
            update_actions = update_actions.child(layout::button_tx(
                t(if cfg!(mobile) {
                    "settings.info.updates.downloadApk"
                } else {
                    "settings.info.updates.download"
                }),
                busy || self.failed,
                move |s: &mut S, tx| {
                    if let Some(info) = access(s) {
                        #[cfg(mobile)]
                        if info.check_apk_feed(&download_prefs.borrow(), &url) {
                            return;
                        }
                        info.release_open
                            .open(&url, tx, move |s| access(s).map(|i| &mut i.release_open));
                    }
                },
            ));
        }
        #[cfg(target_arch = "wasm32")]
        let _ = has_download_button;
        #[cfg(not(target_arch = "wasm32"))]
        if !has_download_button
            && let Some(DesktopUpdateStatus::Failed { release_url }) = desktop_status
            && !release_url.is_empty()
        {
            let fallback_url = release_url.clone();
            update_actions = update_actions.child(layout::button_tx(
                t("settings.info.updates.download"),
                busy || self.failed,
                move |s: &mut S, tx| {
                    if let Some(info) = access(s) {
                        info.release_open.open(&fallback_url, tx, move |s| {
                            access(s).map(|i| &mut i.release_open)
                        });
                    }
                },
            ));
        }
        update_actions = update_actions.child(
            layout::button(
                t("settings.info.updates.refresh"),
                busy || !prefs.can_retry() && !cfg!(mobile),
                move |s: &mut S| {
                    if let Some(info) = access(s) {
                        info.refresh = true;
                        info.release_open.clear();
                        #[cfg(not(target_arch = "wasm32"))]
                        {
                            info.updater_trigger = true;
                        }
                    }
                },
            )
            .key("info-update-refresh"),
        );
        #[cfg(not(target_arch = "wasm32"))]
        let desktop_notice = desktop_status.map(|status| match status {
            DesktopUpdateStatus::Checking => {
                text(t("releases.desktop.checking")).role("status").wrap()
            }
            DesktopUpdateStatus::Downloading => text(t("releases.desktop.downloading"))
                .role("status")
                .wrap(),
            DesktopUpdateStatus::Restarting => {
                rune_theme_codenomad::feedback::inline_status(t("releases.desktop.restarting"))
            }
            DesktopUpdateStatus::Busy => {
                rune_theme_codenomad::feedback::inline_status(t("releases.desktop.busy"))
            }
            DesktopUpdateStatus::Failed { .. } => {
                rune_theme_codenomad::feedback::inline_error(t("releases.desktop.failed"))
            }
        });
        #[cfg(target_arch = "wasm32")]
        let desktop_notice: Option<El> = None;
        let updates = rune_theme_codenomad::card::Card::section()
            .child(chrome::card_title(t("settings.info.updates.title")))
            .child(chrome::divided_rows([row(
                "settings.info.updates.latest",
                latest,
            )]))
            .child(update_actions)
            .maybe_child(desktop_notice)
            .maybe_child(self.release_open.failed().then(|| {
                rune_theme_codenomad::feedback::inline_error(t("settings.info.actions.failed"))
            }))
            .maybe_child(feed.map(|feed| {
                let feed_labels = [
                    t("settings.info.updates.feed.stable"),
                    t("settings.info.updates.feed.preview"),
                    t("settings.info.updates.feed.alpha"),
                ];
                let feed_disabled = busy || self.failed;
                let feed_info = info_trigger::link(
                    t("settings.info.updates.feed"),
                    t("settings.info.updates.feed.help"),
                    move |s: &mut S, tx| {
                        if let Some(info) = access(s) {
                            let url = format!(
                                "https://codenomad.neuralnomadsai.org/{}/updates.html#feed",
                                locale()
                            );
                            info.release_open
                                .open(&url, tx, move |s| access(s).map(|i| &mut i.release_open));
                        }
                    },
                )
                .key("info-update-feed-info");
                let feed_picker = chrome::build_stacked_picker(
                    chrome::stepping_picker(
                        "info-update-feed",
                        t("settings.info.updates.feed"),
                        &feed_labels,
                    )
                    .current(feed_labels.get(feed).copied())
                    .disabled(feed_disabled)
                    .open(self.feed_picker_open && !feed_disabled)
                    .on_toggle(move |s: &mut S| {
                        if let Some(info) = access(s) {
                            info.feed_picker_open = !info.feed_picker_open;
                        }
                    })
                    .on_close(move |s: &mut S| {
                        if let Some(info) = access(s) {
                            info.feed_picker_open = false;
                        }
                    })
                    .on_choose(move |s: &mut S, chosen, _| {
                        let Some(info) = access(s) else {
                            return;
                        };
                        info.feed_picker_open = false;
                        if let Some(index) = feed_labels.iter().position(|lbl| *lbl == chosen)
                            && let Some(&next_feed) = FEEDS.get(index)
                        {
                            let mut prefs = update.borrow_mut();
                            info.change_feed(&mut prefs, next_feed);
                        }
                    }),
                    layers,
                );
                chrome::picker_row(
                    t("settings.info.updates.feed"),
                    Some(feed_info),
                    feed_picker,
                )
            }))
            .maybe_child(prefs.update_feed_failed().then(|| {
                rune_theme_codenomad::feedback::inline_error(t(
                    "settings.info.updates.feed.saveFailed",
                ))
            }))
            .build();

        let sponsor = format!(
            "https://codenomad.neuralnomadsai.org/{}/sponsor.html",
            locale()
        );
        let support = rune_theme_codenomad::card::Card::section()
            .child(chrome::card_title(t("settings.info.support.title")))
            .maybe_child(self.support_open.failed().then(|| {
                rune_theme_codenomad::feedback::inline_error(
                    t("commands.openSponsor.failed").replace("{url}", &sponsor),
                )
            }))
            .child(layout::action_row().child(layout::button_tx(
                t("settings.info.support.open"),
                false,
                move |s: &mut S, tx| {
                    if let Some(info) = access(s) {
                        info.support_open.open(&sponsor, tx, move |s| {
                            access(s).map(|i| &mut i.support_open)
                        });
                    }
                },
            )))
            .build();

        let connectivity = rune_theme_codenomad::card::Card::section()
            .child(chrome::card_title_with_icon(
                t("settings.info.connectivity.title"),
                chrome::CONNECTIVITY_CARD_ICON,
            ))
            .maybe_child(self.failed.then(|| {
                rune_theme_codenomad::feedback::inline_error(t(
                    "settings.info.connectivity.loadFailed",
                ))
            }))
            .maybe_child(
                self.flight
                    .is_some()
                    .then(|| text(t("remoteAccess.addresses.loading")).role("status")),
            )
            .maybe_child(value.as_object().map(|_| connectivity(value)))
            .maybe_child(remote.map(|open| {
                layout::action_row().child(
                    layout::button(t("settings.nav.remote"), false, open).key("info-open-remote"),
                )
            }))
            .build();
        let server_controls = self
            .server_admin
            .controls_card(value, shared, layers, access);
        col()
            .full_width()
            .children([about, updates, support])
            .children(server_controls)
            .child(
                self.diagnostics
                    .view(shared, access, value.as_object().is_some()),
            )
            .child(connectivity)
    }
}
