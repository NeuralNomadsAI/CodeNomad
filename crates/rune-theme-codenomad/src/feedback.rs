//! Shared inline/callout/banner/retry feedback and re-export of `EmptyState`.
pub use crate::empty_state::EmptyState;
use crate::{
    Space, TextRole, Tokens,
    layout::{self, Layout},
    tokens,
};
use rune::{Color, El, col, text};
use rune_kit::{Callout, CalloutAppearance, CalloutVariant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FeedbackTone {
    /// Muted status/informational text (`text-muted` / `surface-inset`).
    Neutral,
    /// Secondary informational callout/banner (`text-secondary` / `surface-inset` / `border-muted`).
    Info,
    /// Warning callout (`status-warning` / `status-starting-bg`).
    Warning,
    /// Error/critical feedback (`status-error` / `status-error-bg`).
    Error,
}

impl FeedbackTone {
    fn callout_variant(self) -> CalloutVariant {
        match self {
            Self::Neutral => CalloutVariant::Neutral,
            Self::Info => CalloutVariant::Info,
            Self::Warning => CalloutVariant::Warning,
            Self::Error => CalloutVariant::Danger,
        }
    }

    fn inline_ink(self, t: &Tokens) -> Color {
        match self {
            Self::Neutral => t.color("text-muted"),
            Self::Info => t.color("text-secondary"),
            Self::Warning => t.color("status-warning"),
            Self::Error => t.color("status-error"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FeedbackStyle {
    Inline,
    Callout,
    Banner,
}

pub struct Feedback {
    tone: FeedbackTone,
    style: FeedbackStyle,
    message: String,
    role: &'static str,
    text_role: TextRole,
    wrap_anywhere: bool,
    key: Option<String>,
    pad: Option<Space>,
    my: Option<Space>,
    color_override: Option<Color>,
    bottom_border_width: Option<f32>,
    bottom_border_token: &'static str,
    fill_override: Option<&'static str>,
}

impl Feedback {
    pub fn inline(tone: FeedbackTone, message: impl Into<String>) -> Self {
        Self {
            tone,
            style: FeedbackStyle::Inline,
            message: message.into(),
            role: if tone == FeedbackTone::Error {
                "alert"
            } else {
                "status"
            },
            text_role: TextRole::Small,
            wrap_anywhere: false,
            key: None,
            pad: None,
            my: None,
            color_override: None,
            bottom_border_width: None,
            bottom_border_token: "border-divider",
            fill_override: None,
        }
    }

    pub fn callout(tone: FeedbackTone, message: impl Into<String>) -> Self {
        Self {
            style: FeedbackStyle::Callout,
            wrap_anywhere: true,
            ..Self::inline(tone, message)
        }
    }

    pub fn banner(tone: FeedbackTone, message: impl Into<String>) -> Self {
        Self {
            style: FeedbackStyle::Banner,
            text_role: TextRole::UiSmall,
            ..Self::inline(tone, message)
        }
    }

    pub fn role(mut self, role: &'static str) -> Self {
        self.role = role;
        self
    }

    pub fn text_role(mut self, role: TextRole) -> Self {
        self.text_role = role;
        self
    }

    pub fn wrap_anywhere(mut self) -> Self {
        self.wrap_anywhere = true;
        self
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn padded(mut self, pad: Space) -> Self {
        self.pad = Some(pad);
        self
    }

    pub fn my(mut self, space: Space) -> Self {
        self.my = Some(space);
        self
    }

    pub(crate) fn color(mut self, color: Color) -> Self {
        self.color_override = Some(color);
        self
    }

    pub(crate) fn bottom_border(mut self, width: f32, token: &'static str) -> Self {
        self.bottom_border_width = Some(width);
        self.bottom_border_token = token;
        self
    }

    pub(crate) fn fill_token(mut self, token: &'static str) -> Self {
        self.fill_override = Some(token);
        self
    }

    fn callout_message(
        message: String,
        text_role: TextRole,
        color: Color,
        wrap_anywhere: bool,
        t: &Tokens,
    ) -> El {
        let msg = text(message)
            .font(t.text(text_role))
            .color(color)
            .w_full()
            .min_w(0.0);
        if wrap_anywhere {
            msg.wrap_anywhere()
        } else {
            msg.wrap()
        }
    }

    pub fn build(self) -> El {
        self.build_for(layout::dark())
    }

    pub fn build_for(self, dark: bool) -> El {
        let t = tokens(dark);
        match self.style {
            FeedbackStyle::Inline => {
                let ink = self
                    .color_override
                    .unwrap_or_else(|| self.tone.inline_ink(t));
                let mut msg = text(self.message)
                    .font(t.text(self.text_role))
                    .color(ink)
                    .role(self.role);
                msg = if self.wrap_anywhere {
                    msg.wrap_anywhere()
                } else {
                    msg.wrap()
                };
                if let Some(pad) = self.pad {
                    msg = msg.full_width().padding(t.space(pad).px());
                }
                if let Some(my) = self.my {
                    msg = msg.my(t.space(my).px());
                }
                if let Some(key) = self.key {
                    msg = msg.key(key);
                }
                msg
            }
            FeedbackStyle::Callout => {
                let k = crate::kit(dark);
                let (bg_override, border, fg) = match self.tone {
                    FeedbackTone::Neutral | FeedbackTone::Info => (
                        Some(t.color("surface-inset")),
                        t.color("border-muted"),
                        t.color("text-secondary"),
                    ),
                    FeedbackTone::Warning => {
                        (None, t.color("status-warning"), t.color("status-warning"))
                    }
                    FeedbackTone::Error => {
                        (None, t.color("status-error"), t.color("status-error-fg"))
                    }
                };
                // `rune_kit::Callout::description` (51bc5b5, containers/callout.rs:267-269)
                // hardcodes `k.ty.ui`, `c.text_base`, `.wrap()` (no `wrap_anywhere`), and
                // `nonblank`, so pass the styled text via `.child(...)`.
                let msg = Self::callout_message(
                    self.message,
                    self.text_role,
                    self.color_override.unwrap_or(fg),
                    self.wrap_anywhere,
                    t,
                );
                let mut box_el = Callout::new()
                    .variant(self.tone.callout_variant())
                    .appearance(CalloutAppearance::Card)
                    .hide_icon()
                    .role(self.role)
                    .child(msg)
                    .build(&k)
                    .min_w(0.0)
                    .px(t.space(Space::Sm).px())
                    .py(t.space(Space::Xs).px())
                    .border(1.0, border);
                if let Some(bg) = bg_override {
                    box_el = box_el.fill(bg);
                }
                if let Some(key) = self.key {
                    box_el = box_el.key(key);
                }
                box_el
            }
            FeedbackStyle::Banner => {
                let k = crate::kit(dark);
                let ink = self
                    .color_override
                    .unwrap_or_else(|| self.tone.inline_ink(t));
                let border_w = self.bottom_border_width.unwrap_or(1.0);
                let msg =
                    Self::callout_message(self.message, self.text_role, ink, self.wrap_anywhere, t);
                let mut bar = Callout::new()
                    .variant(self.tone.callout_variant())
                    .appearance(CalloutAppearance::Banner)
                    .hide_icon()
                    .role(self.role)
                    .child(msg)
                    .build(&k)
                    .min_w(0.0)
                    .px(t.space(Space::Md).px())
                    .py(t.space(self.pad.unwrap_or(Space::Xs)).px())
                    .fill(t.color(self.fill_override.unwrap_or("surface-inset")))
                    .border_sides([0.0, 0.0, border_w, 0.0], t.color(self.bottom_border_token));
                if let Some(key) = self.key {
                    bar = bar.key(key);
                }
                bar
            }
        }
    }
}

/// Inline error announcement (`TextRole::Small`, `status-error`, `role="alert"`).
pub fn inline_error(message: impl Into<String>) -> El {
    Feedback::inline(FeedbackTone::Error, message).build()
}

/// Inline muted status announcement (`TextRole::Small`, `text-muted`, `role="status"`).
pub fn inline_status(message: impl Into<String>) -> El {
    Feedback::inline(FeedbackTone::Neutral, message).build()
}

/// Padded panel status announcement (`TextRole::Small`, `text-muted`, `Space::Md` padding, `role="status"`).
pub fn status_note(message: impl Into<String>) -> El {
    Feedback::inline(FeedbackTone::Neutral, message)
        .padded(Space::Md)
        .build()
}

/// Padded panel error announcement (`TextRole::Small`, `status-error`, `Space::Md` padding, `role="alert"`).
pub fn error_note(message: impl Into<String>) -> El {
    Feedback::inline(FeedbackTone::Error, message)
        .padded(Space::Md)
        .build()
}

/// Neutral high-visibility alert text (confirmation prompts, pairing notices; `role="alert"`).
pub fn inline_alert(message: impl Into<String>) -> El {
    let t = tokens(layout::dark());
    Feedback::inline(FeedbackTone::Info, message)
        .role("alert")
        .text_role(TextRole::Label)
        .color(t.color("text-primary"))
        .build()
}

/// Full-width inset error banner with bottom divider (`role="alert"`).
pub fn error_banner(key: &str, message: impl Into<String>) -> El {
    Feedback::banner(FeedbackTone::Error, message)
        .key(key)
        .build()
}

/// Wrapping inline error message paired with a retry action control.
pub fn retry_row(message: impl Into<String>, retry: El) -> El {
    layout::action_row()
        .child(inline_error(message).shrink().min_w(0.0))
        .child(retry)
}

/// Vertical padded error block with optional secondary alert and optional action row.
pub fn retry_block(primary: impl Into<String>, secondary: Option<&str>, action: Option<El>) -> El {
    let mut block = col()
        .full_width()
        .pad(Space::Sm)
        .separate(Space::Sm)
        .child(inline_error(primary));
    if let Some(extra) = secondary {
        block = block.child(inline_error(extra));
    }
    if let Some(action) = action {
        block = block.child(layout::action_row().child(action));
    }
    block
}

/// Square bordered informational note box (`1px border-base`, non-live).
pub fn note_box(message: &str) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let k = crate::kit(dark);
    let pad = t.space(Space::Md).px();
    Callout::neutral()
        .hide_icon()
        .child(
            text(message)
                .font(t.text(TextRole::Small))
                .color(t.color("text-muted"))
                .w_full()
                .min_w(0.0)
                .wrap(),
        )
        .build(&k)
        .min_w(0.0)
        .px(pad)
        .py(pad)
        .fill(Color::TRANSPARENT)
}

/// Square inset empty-state box (`surface-inset`, `1px border-base`, `role="status"`).
pub fn empty_box(message: impl Into<String>) -> El {
    EmptyState::boxed(message).build()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    #[test]
    fn callout_adopts_kit_callout_roles_and_hides_default_icon() {
        let mut rt = Runtime::new(
            (),
            |_, cx| {
                layout::render(cx, |_| {
                    col()
                        .full_width()
                        .child(
                            Feedback::callout(FeedbackTone::Info, "Info notice")
                                .key("c-info")
                                .build(),
                        )
                        .child(
                            Feedback::callout(FeedbackTone::Warning, "Warn notice")
                                .role("note")
                                .key("c-warn")
                                .build(),
                        )
                        .child(
                            Feedback::callout(FeedbackTone::Error, "Err notice")
                                .key("c-err")
                                .build(),
                        )
                })
            },
            (360.0, 240.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let elements = rt.elements();

        assert!(
            elements.iter().all(|e| e.key.as_deref() != Some("icon")),
            "Feedback::callout must hide rune_kit::Callout's default leading icon"
        );

        let info = elements
            .iter()
            .find(|e| e.key.as_deref() == Some("c-info"))
            .unwrap();
        assert_eq!(info.role, "status");

        let warn = elements
            .iter()
            .find(|e| e.key.as_deref() == Some("c-warn"))
            .unwrap();
        assert_eq!(warn.role, "note");

        let err = elements
            .iter()
            .find(|e| e.key.as_deref() == Some("c-err"))
            .unwrap();
        assert_eq!(err.role, "alert");

        let err_msg = elements
            .iter()
            .find(|e| e.text.as_deref() == Some("Err notice"))
            .unwrap();
        assert!(err_msg.wrap);
    }

    #[test]
    fn banner_and_note_box_preserve_roles_and_hide_default_icons() {
        let mut rt = Runtime::new(
            (),
            |_, cx| {
                layout::render(cx, |_| {
                    col()
                        .full_width()
                        .child(error_banner("b-err", "Load failed"))
                        .child(
                            Feedback::banner(FeedbackTone::Info, "Diff truncated")
                                .key("b-diff")
                                .text_role(TextRole::Label)
                                .padded(Space::Sm)
                                .bottom_border(1.0, "border-base")
                                .fill_token("surface-canvas")
                                .build(),
                        )
                        .child(note_box("Privacy note").key("n-box"))
                })
            },
            (360.0, 240.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let elements = rt.elements();

        assert!(
            elements.iter().all(|e| e.key.as_deref() != Some("icon")),
            "Feedback::banner and note_box must hide default leading icons"
        );

        let err = elements
            .iter()
            .find(|e| e.key.as_deref() == Some("b-err"))
            .unwrap();
        assert_eq!(err.role, "alert");

        let diff = elements
            .iter()
            .find(|e| e.key.as_deref() == Some("b-diff"))
            .unwrap();
        assert_eq!(diff.role, "status");

        let note = elements
            .iter()
            .find(|e| e.key.as_deref() == Some("n-box"))
            .unwrap();
        assert_eq!(note.role, "note");
    }

    #[test]
    fn padded_notes_expose_status_and_alert_roles() {
        let mut rt = Runtime::new(
            (),
            |_, cx| {
                layout::render(cx, |_| {
                    col()
                        .full_width()
                        .child(status_note("Loading items").key("n-status"))
                        .child(error_note("Request failed").key("n-error"))
                })
            },
            (360.0, 160.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let elements = rt.elements();

        let status = elements
            .iter()
            .find(|e| e.key.as_deref() == Some("n-status"))
            .expect("status_note present");
        assert_eq!(status.role, "status");
        assert_eq!(status.text.as_deref(), Some("Loading items"));

        let err = elements
            .iter()
            .find(|e| e.key.as_deref() == Some("n-error"))
            .expect("error_note present");
        assert_eq!(err.role, "alert");
        assert_eq!(err.text.as_deref(), Some("Request failed"));
    }
}
