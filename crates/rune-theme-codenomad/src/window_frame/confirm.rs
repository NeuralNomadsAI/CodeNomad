//! Shared inline confirmation `alertdialog` card for destructive and service confirmations
//! mounted inside a settings section, right-panel card, or popover.
use crate::{
    Space, TextRole,
    button::{Button, ButtonVariant, confirm_footer},
    card::Card,
    feedback::{Feedback, FeedbackTone},
    layout::dark,
    section_header::{self, HeaderScale},
    tokens,
};
use rune::{El, Key, Mods, Tx, text};
use std::rc::Rc;

type Action<S> = Rc<dyn Fn(&mut S, &mut Tx)>;

/// Visible heading treatment inside [`InlineConfirm`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InlineConfirmHeading {
    /// Standard service-scale heading (`section_header::heading(..., HeaderScale::Service)`).
    #[default]
    Service,
    /// Title-scale heading (`section_header::heading(..., HeaderScale::Title)`).
    Title,
    /// High-visibility neutral alert heading (`role="alert"`, `TextRole::Label`, `text-primary`).
    Alert,
    /// No visible heading text; `title` still provides the `alertdialog`'s accessible `label`.
    Hidden,
}

/// Inline modal confirmation card (`Card::inset()`, `role="alertdialog"`) with autofocused
/// Cancel, primary or destructive Confirm, optional inline error, `focus_return`, and busy
/// dismissal lock (disabling both actions, Escape, and outside clicks while in flight).
pub struct InlineConfirm<S: 'static> {
    key: String,
    title: String,
    heading: InlineConfirmHeading,
    message: Option<String>,
    description: Option<String>,
    wrap_anywhere: bool,
    error: Option<String>,
    busy: bool,
    click_outside: bool,
    focus_return: Option<String>,
    cancel_label: String,
    cancel_key: Option<String>,
    cancel_disabled: bool,
    cancel_action: Option<Action<S>>,
    confirm_label: String,
    confirm_key: Option<String>,
    confirm_variant: ButtonVariant,
    confirm_disabled: bool,
    confirm_action: Option<Action<S>>,
    dismiss_action: Option<Action<S>>,
}

impl<S: 'static> InlineConfirm<S> {
    pub fn new(key: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            title: title.into(),
            heading: InlineConfirmHeading::Service,
            message: None,
            description: None,
            wrap_anywhere: false,
            error: None,
            busy: false,
            click_outside: true,
            focus_return: None,
            cancel_label: String::new(),
            cancel_key: None,
            cancel_disabled: false,
            cancel_action: None,
            confirm_label: String::new(),
            confirm_key: None,
            confirm_variant: ButtonVariant::Danger,
            confirm_disabled: false,
            confirm_action: None,
            dismiss_action: None,
        }
    }

    pub fn heading(mut self, heading: InlineConfirmHeading) -> Self {
        self.heading = heading;
        self
    }

    pub fn message(mut self, message: impl Into<String>) -> Self {
        self.message = Some(message.into());
        self
    }

    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    pub fn wrap_anywhere(mut self, wrap: bool) -> Self {
        self.wrap_anywhere = wrap;
        self
    }

    pub fn error(mut self, error: impl Into<String>) -> Self {
        self.error = Some(error.into());
        self
    }

    pub fn maybe_error(mut self, error: Option<String>) -> Self {
        self.error = error;
        self
    }

    /// Locks dismissal and disables both buttons while an async confirmation is in flight.
    pub fn busy(mut self, busy: bool) -> Self {
        self.busy = busy;
        self
    }

    /// Whether clicking outside the inline confirmation dismisses it (`true` by default).
    pub fn click_outside(mut self, close: bool) -> Self {
        self.click_outside = close;
        self
    }

    pub fn focus_return(mut self, key: impl Into<String>) -> Self {
        self.focus_return = Some(key.into());
        self
    }

    pub fn cancel(self, label: impl Into<String>, on_cancel: impl Fn(&mut S) + 'static) -> Self {
        self.cancel_tx(label, move |s, _| on_cancel(s))
    }

    pub fn cancel_tx(
        mut self,
        label: impl Into<String>,
        on_cancel: impl Fn(&mut S, &mut Tx) + 'static,
    ) -> Self {
        self.cancel_label = label.into();
        self.cancel_action = Some(Rc::new(on_cancel));
        self
    }

    pub fn cancel_key(mut self, key: impl Into<String>) -> Self {
        self.cancel_key = Some(key.into());
        self
    }

    pub fn cancel_disabled(mut self, disabled: bool) -> Self {
        self.cancel_disabled = disabled;
        self
    }

    pub fn confirm_primary(
        self,
        label: impl Into<String>,
        on_confirm: impl Fn(&mut S) + 'static,
    ) -> Self {
        self.confirm_primary_tx(label, move |s, _| on_confirm(s))
    }

    pub fn confirm_primary_tx(
        mut self,
        label: impl Into<String>,
        on_confirm: impl Fn(&mut S, &mut Tx) + 'static,
    ) -> Self {
        self.confirm_label = label.into();
        self.confirm_variant = ButtonVariant::Primary;
        self.confirm_action = Some(Rc::new(on_confirm));
        self
    }

    pub fn confirm_danger(
        self,
        label: impl Into<String>,
        on_confirm: impl Fn(&mut S) + 'static,
    ) -> Self {
        self.confirm_danger_tx(label, move |s, _| on_confirm(s))
    }

    pub fn confirm_danger_tx(
        mut self,
        label: impl Into<String>,
        on_confirm: impl Fn(&mut S, &mut Tx) + 'static,
    ) -> Self {
        self.confirm_label = label.into();
        self.confirm_variant = ButtonVariant::Danger;
        self.confirm_action = Some(Rc::new(on_confirm));
        self
    }

    pub fn confirm_key(mut self, key: impl Into<String>) -> Self {
        self.confirm_key = Some(key.into());
        self
    }

    pub fn confirm_disabled(mut self, disabled: bool) -> Self {
        self.confirm_disabled = disabled;
        self
    }

    /// Overrides the dismissal callback used for Escape and outside clicks. When unset, dismissal
    /// invokes the cancel callback.
    pub fn on_dismiss_tx(mut self, on_dismiss: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.dismiss_action = Some(Rc::new(on_dismiss));
        self
    }

    pub fn build(self) -> El {
        self.build_for(dark())
    }

    pub fn build_for(self, is_dark: bool) -> El {
        let t = tokens(is_dark);
        let dismiss = self.dismiss_action.or_else(|| self.cancel_action.clone());

        let mut cancel_btn = Button::<S>::secondary(self.cancel_label)
            .disabled(self.busy || self.cancel_disabled)
            .autofocus(true);
        if let Some(key) = self.cancel_key {
            cancel_btn = cancel_btn.key(key);
        }
        if let Some(action) = self.cancel_action {
            cancel_btn = cancel_btn.on_press_tx(move |s, tx| action(s, tx));
        }

        let mut confirm_btn = Button::<S>::new(self.confirm_label, self.confirm_variant)
            .disabled(self.busy || self.confirm_disabled);
        if let Some(key) = self.confirm_key {
            confirm_btn = confirm_btn.key(key);
        }
        if let Some(action) = self.confirm_action {
            confirm_btn = confirm_btn.on_press_tx(move |s, tx| action(s, tx));
        }

        let mut card = Card::inset()
            .key(self.key)
            .separate(Space::Xs)
            .role("alertdialog")
            .label(&self.title);
        if let Some(description) = self.description.as_deref().or(self.message.as_deref()) {
            card = card.description(description);
        }
        match self.heading {
            InlineConfirmHeading::Service => {
                card = card.child(section_header::heading_text_for(
                    &self.title,
                    HeaderScale::Service,
                    false,
                    is_dark,
                ));
            }
            InlineConfirmHeading::Title => {
                card = card.child(section_header::heading_text_for(
                    &self.title,
                    HeaderScale::Title,
                    false,
                    is_dark,
                ));
            }
            InlineConfirmHeading::Alert => {
                card = card.child(
                    Feedback::inline(FeedbackTone::Info, &self.title)
                        .role("alert")
                        .text_role(TextRole::Label)
                        .color(t.color("text-primary"))
                        .build_for(is_dark),
                );
            }
            InlineConfirmHeading::Hidden => {}
        }
        if let Some(message) = self.message {
            let body = text(message).font(t.text(TextRole::Small));
            let body = if self.wrap_anywhere {
                body.wrap_anywhere()
            } else {
                body.wrap()
            };
            card = card.child(body);
        }
        if let Some(error) = self.error {
            card = card.child(Feedback::inline(FeedbackTone::Error, error).build_for(is_dark));
        }
        let mut el = card
            .child(confirm_footer(
                cancel_btn.build_for(is_dark),
                confirm_btn.build_for(is_dark),
            ))
            .build_for(is_dark)
            .on_key(|_: &mut S, event, _| {
                // Reflex Enter on the card itself never triggers a destructive action.
                event.key == Key::Enter && event.mods == Mods::default()
            });
        if let Some(target) = self.focus_return {
            el = el.focus_return(target);
        }
        match (self.busy, dismiss) {
            (false, Some(on_dismiss)) => {
                el.modal_tx(self.click_outside, move |s: &mut S, tx| on_dismiss(s, tx))
            }
            _ => el.modal_trap(),
        }
    }
}
