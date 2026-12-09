//! Shared inline/callout/banner/retry feedback and re-export of `EmptyState`.
pub use crate::empty_state::EmptyState;
use crate::{
    Space, TextRole,
    layout::{self, Layout},
    tokens,
};
use rune::{Color, El, col, el, row, text};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FeedbackTone {
    /// Muted status/informational text (`text-muted` / `surface-inset`).
    Neutral,
    /// Secondary informational callout/banner (`text-secondary` / `surface-inset` / `border-muted`).
    Info,
    /// Warning callout (`status-warning` / `status-starting-bg`).
    Warning,
    /// Error/critical feedback (`status-error` / `status-error-bg` / `border-critical`).
    Error,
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

    pub fn color(mut self, color: Color) -> Self {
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

    pub fn build(self) -> El {
        self.build_for(layout::dark())
    }

    pub fn build_for(self, dark: bool) -> El {
        let t = tokens(dark);
        match self.style {
            FeedbackStyle::Inline => {
                let ink = self.color_override.unwrap_or_else(|| match self.tone {
                    FeedbackTone::Neutral => t.color("text-muted"),
                    FeedbackTone::Info => t.color("text-secondary"),
                    FeedbackTone::Warning => t.color("status-warning"),
                    FeedbackTone::Error => t.color("status-error"),
                });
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
                let (bg, border, fg) = match self.tone {
                    FeedbackTone::Neutral | FeedbackTone::Info => (
                        t.color("surface-inset"),
                        t.color("border-muted"),
                        t.color("text-secondary"),
                    ),
                    FeedbackTone::Warning => (
                        t.color("status-starting-bg"),
                        t.color("status-warning"),
                        t.color("status-warning"),
                    ),
                    FeedbackTone::Error => (
                        t.color("status-error-bg"),
                        t.color("border-critical"),
                        t.color("status-error-fg"),
                    ),
                };
                let mut msg = text(self.message)
                    .font(t.text(self.text_role))
                    .color(self.color_override.unwrap_or(fg))
                    .remaining()
                    .min_w(0.0);
                msg = if self.wrap_anywhere {
                    msg.wrap_anywhere()
                } else {
                    msg.wrap()
                };
                let mut box_el = row()
                    .full_width()
                    .min_w(0.0)
                    .px(t.space(Space::Sm).px())
                    .py(t.space(Space::Xs).px())
                    .fill(bg)
                    .border(1.0, border)
                    .role(self.role)
                    .child(msg);
                if let Some(key) = self.key {
                    box_el = box_el.key(key);
                }
                box_el
            }
            FeedbackStyle::Banner => {
                let ink = self.color_override.unwrap_or_else(|| match self.tone {
                    FeedbackTone::Neutral => t.color("text-muted"),
                    FeedbackTone::Info => t.color("text-secondary"),
                    FeedbackTone::Warning => t.color("status-warning"),
                    FeedbackTone::Error => t.color("status-error"),
                });
                let mut msg = text(self.message)
                    .font(t.text(self.text_role))
                    .color(ink)
                    .remaining()
                    .min_w(0.0);
                msg = if self.wrap_anywhere {
                    msg.wrap_anywhere()
                } else {
                    msg.wrap()
                };
                let border_w = self.bottom_border_width.unwrap_or(1.0);
                let mut bar = row()
                    .role(self.role)
                    .full_width()
                    .min_w(0.0)
                    .px(t.space(Space::Md).px())
                    .py(t.space(self.pad.unwrap_or(Space::Xs)).px())
                    .border_sides([0.0, 0.0, border_w, 0.0], t.color(self.bottom_border_token))
                    .child(msg);
                if let Some(fill_token) = self.fill_override {
                    bar = bar.fill(t.color(fill_token));
                } else {
                    bar = bar.fill(t.color("surface-inset"));
                }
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
    let t = tokens(layout::dark());
    el().full_width()
        .min_w(0.0)
        .pad(Space::Md)
        .border(1.0, t.color("border-base"))
        .border_layout()
        .child(
            text(message)
                .text_role(TextRole::Small)
                .color(t.color("text-muted"))
                .wrap(),
        )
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
    fn feedback_variants_keep_square_corners_and_live_roles() {
        for dark in [false, true] {
            let t = tokens(dark);
            let mut rt = Runtime::new(
                (),
                |_, cx| {
                    layout::render(cx, |_| {
                        col()
                            .w_full()
                            .child(inline_error("Save failed").key("err"))
                            .child(
                                Feedback::callout(FeedbackTone::Warning, "Stale")
                                    .key("warn")
                                    .build(),
                            )
                            .child(error_banner("banner", "Load failed"))
                            .child(empty_box("Nothing here").key("empty-box"))
                    })
                },
                (320.0, 240.0),
                Env::new(dark, 1.0),
            );
            rt.frame(0.0);
            let els = rt.elements();
            let err = els
                .iter()
                .find(|n| n.key.as_deref() == Some("err"))
                .expect("inline error");
            assert_eq!(err.role, "alert");
            assert_eq!(err.text_color, Some(t.color("status-error")));

            let warn = els
                .iter()
                .find(|n| n.key.as_deref() == Some("warn"))
                .expect("warning callout");
            assert_eq!(warn.role, "status");
            assert_eq!(warn.radius, 0.0);
            assert_eq!(warn.fill, t.color("status-starting-bg"));

            let banner = els
                .iter()
                .find(|n| n.key.as_deref() == Some("banner"))
                .expect("error banner");
            assert_eq!(banner.role, "alert");
            assert_eq!(banner.radius, 0.0);

            let empty = els
                .iter()
                .find(|n| n.key.as_deref() == Some("empty-box"))
                .expect("empty box");
            assert_eq!(empty.radius, 0.0);
            assert_eq!(empty.fill, t.color("surface-inset"));
        }
    }
}
