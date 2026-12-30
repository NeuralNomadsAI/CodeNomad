//! The folded part of Settings → Info that restarts or stops the selected server.
use super::{Preferences, ServerAdmin, capable};
use crate::strings::t;
use rune::{El, col};
use rune_theme_codenomad::{
    Space,
    layout::{self, Layout},
    settings as chrome,
};
use serde_json::Value;
use std::{cell::RefCell, rc::Rc};

impl ServerAdmin {
    /// Restart and stop, folded away: nobody needs them while the server works.
    pub(in crate::settings::info) fn troubleshooting_card<S: 'static>(
        &self,
        meta: &Value,
        shared: &Rc<RefCell<Preferences>>,
        layers: &mut Vec<El>,
        access: fn(&mut S) -> Option<&mut crate::settings::info::Info>,
    ) -> Option<El> {
        let can_restart = capable(meta, "server-restart");
        let can_stop = capable(meta, "server-shutdown");
        let notice = self
            .notice
            .as_ref()
            .filter(|_| self.notice_below)
            .map(|notice| Self::notice_line(notice, false));
        if !can_restart && !can_stop {
            return notice.map(chrome::card);
        }
        let busy = self.busy();
        let mut actions = layout::action_row();
        if can_restart {
            let restart_shared = shared.clone();
            actions = actions.child(
                chrome::secondary_action(
                    t("settings.info.server.restart"),
                    busy,
                    move |s: &mut S| {
                        let Some(info) = access(s) else { return };
                        let prefs = restart_shared.borrow();
                        if let Some(backend) = info.server_admin.active_backend(&prefs).cloned()
                            && let Some(wake) =
                                prefs.window_wake.clone().or(prefs.main_wake.clone())
                        {
                            info.server_admin.start_restart(backend, wake);
                        }
                    },
                )
                .key("info-server-restart"),
            );
        }
        if can_stop {
            actions = actions.child(
                chrome::secondary_action(t("settings.info.server.stop"), busy, move |s: &mut S| {
                    if let Some(info) = access(s) {
                        info.server_admin.confirm_stop = true;
                    }
                })
                .key("info-server-stop"),
            );
        }
        if can_stop && self.confirm_stop {
            let stop_shared = shared.clone();
            layers.push(layout::confirmation_danger(
                t("settings.info.server.stop.confirm"),
                t("alertDialog.actions.cancel"),
                t("settings.info.server.stop"),
                move |s: &mut S, accept, _| {
                    let Some(info) = access(s) else { return };
                    info.server_admin.confirm_stop = false;
                    let prefs = stop_shared.borrow();
                    if accept
                        && let Some(backend) = info.server_admin.active_backend(&prefs).cloned()
                        && let Some(wake) = prefs.window_wake.clone().or(prefs.main_wake.clone())
                    {
                        info.server_admin.start_shutdown(backend, wake);
                    }
                },
            ));
        }
        let section = chrome::disclosure(
            t("settings.opencode.setup.troubleshooting"),
            self.troubleshooting_open,
            actions,
            move |s: &mut S| {
                if let Some(info) = access(s) {
                    info.server_admin.troubleshooting_open =
                        !info.server_admin.troubleshooting_open;
                }
            },
        )
        .key("info-server-troubleshooting");
        Some(chrome::card(
            col()
                .full_width()
                .separate(Space::Sm)
                .child(section)
                .children(notice),
        ))
    }
}
