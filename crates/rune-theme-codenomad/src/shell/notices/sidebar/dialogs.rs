use crate::{Space, layout, tokens};
use rune::{El, KeyEvent, Tx};
use std::rc::Rc;

#[allow(clippy::too_many_arguments)]
pub fn rename_dialog<S: 'static>(
    title: &str,
    description: &str,
    field_label: &str,
    input: El,
    close_control: El,
    cancel_label: &str,
    confirm_label: &str,
    confirm_disabled: bool,
    submitting: bool,
    viewport: (f32, f32),
    on_key: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static,
    on_cancel: impl Fn(&mut S, &mut Tx) + 'static,
    on_confirm: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let inset = t.space(Space::Md).px();
    let vw = if viewport.0 > 0.0 { viewport.0 } else { 1400.0 };
    let vh = if viewport.1 > 0.0 { viewport.1 } else { 900.0 };
    let on_cancel: Rc<dyn Fn(&mut S, &mut Tx)> = Rc::new(on_cancel);
    let (elevated, width) = crate::shell::dialogs::rename_dialog_card(
        title,
        description,
        field_label,
        input,
        close_control,
        cancel_label,
        confirm_label,
        confirm_disabled,
        submitting,
        viewport,
        on_cancel.clone(),
        on_confirm,
    );
    let left = ((vw - width) / 2.0).max(inset);
    let top = (vh * 0.16).clamp(inset, 128.0);
    elevated
        .pin(Some(left), Some(top), None, None)
        .on_key(on_key)
        .modal_tx(true, move |s, tx| on_cancel(s, tx))
        .raise()
}

#[allow(clippy::too_many_arguments)]
pub fn delete_dialog<S: 'static>(
    title: &str,
    message: &str,
    detail: Option<&str>,
    cancel_label: &str,
    confirm_label: &str,
    viewport: (f32, f32),
    on_key: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static,
    on_cancel: impl Fn(&mut S, &mut Tx) + 'static,
    on_confirm: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let inset = t.space(Space::Md).px();
    let vw = if viewport.0 > 0.0 { viewport.0 } else { 1400.0 };
    let vh = if viewport.1 > 0.0 { viewport.1 } else { 900.0 };
    let (elevated, width) = crate::shell::dialogs::delete_dialog_card(
        title,
        message,
        detail,
        cancel_label,
        confirm_label,
        viewport,
        on_cancel,
        on_confirm,
    );
    let left = ((vw - width) / 2.0).max(inset);
    let top = (vh * 0.16).clamp(inset, 128.0);
    elevated
        .pin(Some(left), Some(top), None, None)
        .on_key(on_key)
        .modal_tx(true, |_: &mut S, _: &mut Tx| {})
        .raise()
}
