use super::super::super::Preferences;
use super::super::Status;
use super::{Failure, State};
use crate::strings::t;
use codenomad_client::settings::LoginStartState;
use rune::{El, col, text};
use rune_theme_codenomad::{
    Space, TextRole, info_trigger,
    layout::{self, Layout},
    settings as chrome,
};
use std::{cell::RefCell, rc::Rc};

impl State {
    #[cfg(test)]
    pub(in crate::settings::opencode) fn view<S: 'static>(
        &self,
        prefs: &Preferences,
        shared: &Rc<RefCell<Preferences>>,
        wake: Option<rune::Waker>,
        access: fn(&mut S) -> &mut Status,
    ) -> El {
        self.view_target(
            prefs.opencode_transport_generation().is_some(),
            shared,
            wake,
            access,
        )
    }

    pub(in crate::settings::opencode) fn view_target<S: 'static>(
        &self,
        online: bool,
        shared: &Rc<RefCell<Preferences>>,
        wake: Option<rune::Waker>,
        access: fn(&mut S) -> &mut Status,
    ) -> El {
        let title = t("settings.loginStart.title");
        let unavailable = self.status == Some(LoginStartState::Unavailable);
        let checked = self.status == Some(LoginStartState::On);
        let toggle_shared = shared.clone();
        let toggle_wake = wake.clone();
        let switch = rune_theme_codenomad::selection_controls::Switch::new(title, checked)
            .disabled(!self.can_toggle(online))
            .on_toggle(move |s: &mut S| {
                let prefs = toggle_shared.borrow();
                access(s).toggle_login_start(&prefs, toggle_wake.clone(), !checked);
            })
            .build()
            .key("opencode-login-start-switch");
        let info = info_trigger::tip(
            title,
            t("settings.loginStart.info"),
            self.info_open,
            move |s: &mut S| {
                let state = &mut access(s).login_start;
                state.info_open = !state.info_open;
            },
        )
        .key("opencode-login-start-info");

        let mut card = col()
            .full_width()
            .separate(Space::Sm)
            .child(chrome::setting_row_with_info(title, Some(info), switch));

        if unavailable {
            card = card.child(
                text(t("settings.loginStart.unavailable"))
                    .text_role(TextRole::Small)
                    .wrap()
                    .role("status")
                    .key("opencode-login-start-unavailable"),
            );
        }
        if let Some(failure) = self.failure {
            let mut row = layout::action_row().child(
                rune_theme_codenomad::feedback::inline_error(t(failure.key()))
                    .key("opencode-login-start-error"),
            );
            if failure == Failure::Read {
                let retry_shared = shared.clone();
                let retry_wake = wake;
                row = row.child(
                    chrome::secondary_action(
                        t("settings.loginStart.retry"),
                        self.read_flight.is_some() || !online,
                        move |s: &mut S| {
                            let prefs = retry_shared.borrow();
                            access(s).reload_login_start(&prefs, retry_wake.as_ref());
                        },
                    )
                    .key("opencode-login-start-retry"),
                );
            }
            card = card.child(row);
        }
        chrome::card(card)
    }
}
