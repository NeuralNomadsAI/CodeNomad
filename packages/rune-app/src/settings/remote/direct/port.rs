use super::{DirectAccess, ErrorText, Preferences, Remote};
use crate::{backend::Backend, strings::t};
use codenomad_client::settings::remote::{DEFAULT_HTTPS_PORT, DirectSetting, parse_https_port};
use rune::{El, Waker};
use rune_theme_codenomad::{form_controls, layout, settings as chrome};
use std::{cell::RefCell, rc::Rc};

pub(super) fn port_text(port: Option<u16>) -> String {
    port.map(|port| port.to_string()).unwrap_or_default()
}

impl DirectAccess {
    fn submit_port(&mut self, prefs: &Preferences, backend: &Backend, wake: &Waker) {
        let saved = self.meta.as_ref().and_then(|m| m.saved_https_port);
        match parse_https_port(&self.port.text) {
            Some(port) if port == saved => {}
            Some(port) => self.start_setting(prefs, backend, wake, DirectSetting::HttpsPort(port)),
            None => self.mode_error = Some(ErrorText::Key("remoteAccess.port.invalid")),
        }
    }

    pub(super) fn port_field<S: 'static>(
        &self,
        shared: &Rc<RefCell<Preferences>>,
        disabled: bool,
        access: fn(&mut S) -> Option<&mut Remote>,
        edit: fn(&mut S) -> &mut Remote,
    ) -> El {
        let label = t("remoteAccess.port.label");
        let saved = self.meta.as_ref().and_then(|m| m.saved_https_port);
        let unchanged = parse_https_port(&self.port.text) == Some(saved);
        let submit = |shared: Rc<RefCell<Preferences>>| {
            move |s: &mut S| {
                let Some(state) = access(s) else { return };
                let prefs = shared.borrow();
                if let Some(backend) = prefs.backend.as_ref().filter(|_| prefs.can_retry())
                    && let Some(wake) = prefs.window_wake.as_ref().or(prefs.main_wake.as_ref())
                {
                    state.direct.submit_port(&prefs, backend, wake);
                }
            }
        };
        let submit_on_enter = submit(shared.clone());
        let input = form_controls::build_text_input(
            layout::hinted_literal_field(&self.port, &DEFAULT_HTTPS_PORT.to_string())
                .label(label)
                .disabled(disabled)
                .on_edit(move |s: &mut S| {
                    let direct = &mut edit(s).direct;
                    direct.mode_error = None;
                    &mut direct.port
                })
                .on_submit(move |s: &mut S, _| submit_on_enter(s)),
        )
        .key("remote-https-port");
        let save = chrome::secondary_action(
            t("remoteAccess.port.save"),
            disabled || unchanged,
            submit(shared.clone()),
        )
        .key("remote-https-port-save");
        form_controls::labeled_field(label, chrome::input_action_row(input, save))
    }
}
