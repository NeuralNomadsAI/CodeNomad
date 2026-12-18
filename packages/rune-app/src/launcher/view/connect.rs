use crate::{State, launcher, screen, strings::t};
use rune::{El, col, text};
use rune_theme_codenomad::{
    Space, form_controls, launcher as theme,
    layout::{self, Layout, literal_field},
};

fn connect_form(s: &State, l: &launcher::Launcher, busy: bool) -> El {
    let scope = s.input_scope.clone();
    #[cfg(target_arch = "wasm32")]
    let password = !crate::platform::pairing::available();
    #[cfg(not(target_arch = "wasm32"))]
    let password = launcher::show_password_field(
        &l.address.text,
        &l.password.text,
        l.authentication_required,
        l.password_required,
        l.is_paired_session(),
        cfg!(mobile),
    );
    let address_disabled = l.authentication_required && !l.is_paired_session();
    #[cfg(not(target_arch = "wasm32"))]
    let address_disabled = address_disabled || l.access_request.active();
    let address_label = t("folderSelection.browseMenu.addField");
    let action_busy = busy || l.is_qr_scan_pending();

    let address_input = form_controls::build_text_input(
        literal_field(&l.address)
            .disabled(address_disabled)
            .label(address_label)
            .input_mode(rune::InputMode::Url)
            .on_edit(screen::edit(&scope, screen::Editor::Address))
            .on_submit(screen::action_tx(&scope, launcher::connect)),
    )
    .key("server-address");
    #[cfg(not(target_arch = "wasm32"))]
    let address_control = theme::connect_address_row(
        address_input,
        launcher::qr_scan_available(address_disabled, l.qr_scan_platform_enabled()).then(|| {
            theme::ConnectAddressAction {
                key: "scan-qr-code",
                glyph: &theme::SCAN_QR_CODE,
                label: t("remoteControl.pairing.qrAlt"),
                disabled: action_busy,
                on_press: Box::new(screen::action_tx(&scope, launcher::start_qr_scan)),
            }
        }),
    );
    #[cfg(target_arch = "wasm32")]
    let address_control = address_input;

    let mut form = col()
        .full_width()
        .separate(Space::Sm)
        .child(text(address_label))
        .child(address_control);
    if password {
        form = form.child(text(t("authRecovery.password"))).child(
            form_controls::build_text_input(
                literal_field(&l.password)
                    .label(t("authRecovery.password"))
                    .secure()
                    .autofill(rune::Autofill::CurrentPassword)
                    .on_edit(screen::edit(&scope, screen::Editor::Password))
                    .on_submit(screen::action_tx(&scope, launcher::connect)),
            )
            .key("server-password"),
        );
    }
    let actions = layout::action_row().separate(Space::Sm).child(
        layout::button_tx(
            t("folderSelection.servers.dialog.connect"),
            action_busy,
            screen::action_tx(&scope, launcher::connect),
        )
        .key("connect"),
    );
    form = form.child(actions);
    #[cfg(not(target_arch = "wasm32"))]
    {
        form = form.children(launcher::access_request::view(s, l, action_busy));
    }
    theme::section_padding(form)
}

pub(super) fn card(s: &State, l: &launcher::Launcher, busy: bool) -> El {
    theme::card(
        "launcher-connect-card",
        t("folderSelection.servers.dialog.title"),
        t("folderSelection.servers.dialog.title"),
        None,
        None,
        connect_form(s, l, busy),
        None,
        false,
    )
}
