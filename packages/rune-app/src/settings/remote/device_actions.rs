//! Paired device card action controls (inline rename editor, rename and revoke buttons).
use super::{Action, Remote};
use crate::{settings::Preferences, strings::t};
use codenomad_client::settings::remote::Device;
use rune::{El, edit::TextEdit};
use rune_theme_codenomad::{form_controls, layout::literal_field, settings as chrome};
use std::{cell::RefCell, rc::Rc};

#[allow(clippy::too_many_arguments)]
pub(super) fn view<S: 'static>(
    remote: &Remote,
    device: &Device,
    origin: &str,
    detail: &str,
    can_edit_device: bool,
    shared: &Rc<RefCell<Preferences>>,
    access: fn(&mut S) -> Option<&mut Remote>,
    edit: fn(&mut S) -> &mut Remote,
    control: &impl Fn(&str, bool, bool, Action) -> El,
) -> El {
    let revoke = t("remoteControl.devices.revoke");
    let rename_label = t("remoteControl.devices.rename");
    if let Some((_, draft)) = remote
        .rename_draft
        .as_ref()
        .filter(|(id, _)| *id == device.id)
    {
        let valid_name = codenomad_client::pairing::validate_device_name(&draft.text)
            .filter(|clean| clean != &device.name);
        let edit_id = device.id.clone();
        let submit_id = device.id.clone();
        let submit_name = valid_name.clone();
        let submit_shared = shared.clone();
        let submit_allowed = can_edit_device && valid_name.is_some();
        let input = form_controls::build_text_input(
            literal_field(draft)
                .label(rename_label)
                .disabled(!can_edit_device)
                .on_edit(move |s: &mut S| {
                    let remote = edit(s);
                    if remote
                        .rename_draft
                        .as_ref()
                        .is_none_or(|(id, _)| *id != edit_id)
                    {
                        remote.rename_draft = Some((edit_id.clone(), TextEdit::default()));
                    }
                    &mut remote.rename_draft.as_mut().unwrap().1
                })
                .on_submit(move |s: &mut S, _| {
                    let Some(name) = submit_name.clone().filter(|_| submit_allowed) else {
                        return;
                    };
                    let Some(state) = access(s) else { return };
                    let prefs = submit_shared.borrow();
                    if let Some(backend) = state.active_backend(&prefs).cloned()
                        && let Some(wake) = prefs.window_wake.as_ref().or(prefs.main_wake.as_ref())
                    {
                        state.start(
                            &prefs,
                            &backend,
                            wake,
                            Action::Rename(submit_id.clone(), name),
                        );
                    }
                })
                .on_key(move |s: &mut S, event, tx| {
                    if event.key == rune::Key::Escape
                        && event.mods == rune::Mods::default()
                        && !tx.key_repeat()
                        && let Some(state) = access(s)
                    {
                        state.cancel_rename();
                        true
                    } else {
                        false
                    }
                }),
        )
        .key(&format!("remote-device-rename-input-{}", device.id));
        let save_btn = control(
            t("settings.memory.save"),
            true,
            valid_name.is_none(),
            Action::Rename(device.id.clone(), valid_name.unwrap_or_default()),
        )
        .key(&format!("remote-device-rename-save-{}", device.id));
        let cancel_btn =
            chrome::secondary_action(t("settings.memory.cancel"), false, move |s: &mut S| {
                if let Some(state) = access(s) {
                    state.cancel_rename();
                }
            })
            .key(&format!("remote-device-rename-cancel-{}", device.id));
        chrome::input_with_actions(input, [save_btn, cancel_btn])
    } else {
        let start_id = device.id.clone();
        let start_name = device.name.clone();
        let rename_btn =
            chrome::secondary_action(rename_label, !can_edit_device, move |s: &mut S| {
                if let Some(state) = access(s) {
                    state.rename_draft = Some((start_id.clone(), TextEdit::new(&start_name)));
                }
            })
            .label(&format!("{rename_label} · {}", device.name))
            .key(&format!("remote-device-rename-{}", device.id));
        let revoke_btn = control(revoke, false, false, Action::Revoke(device.id.clone()))
            .label(&format!("{revoke} · {} · {origin} · {detail}", device.name))
            .key(&format!("remote-device-revoke-{}", device.id));
        chrome::remote_device_actions([rename_btn, revoke_btn])
    }
}
