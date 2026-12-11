//! Shared loading indicators: `rune_kit::Loader`, inline/card loading status and conversation skeleton.
use crate::{
    Length, Space, TextRole,
    layout::{self, Layout},
    tokens,
};
use rune::{Color, El, col, el, row, text};

pub const DEFAULT_SPIN_SECONDS: f64 = 1.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LoaderSize {
    /// 12 px compact inline glyph.
    Small,
    /// 15 px glyph inside compact toolbar/composer buttons.
    Control,
    /// 16 px (`Length::Icon`) standard icon glyph.
    Icon,
    /// Explicit tokenized metric size (e.g. `workspaceTree` `busy`).
    Custom(f32),
}

pub struct LoadingIndicator {
    size: LoaderSize,
    seconds: f64,
    color: Option<Color>,
    key: Option<String>,
    label: Option<String>,
}

impl LoadingIndicator {
    pub fn spinner() -> Self {
        Self {
            size: LoaderSize::Icon,
            seconds: DEFAULT_SPIN_SECONDS,
            color: None,
            key: None,
            label: None,
        }
    }

    pub fn size(mut self, size: LoaderSize) -> Self {
        self.size = size;
        self
    }

    pub fn seconds(mut self, seconds: f64) -> Self {
        self.seconds = seconds;
        self
    }

    pub fn color(mut self, color: Color) -> Self {
        self.color = Some(color);
        self
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn build(self) -> El {
        self.build_for(layout::dark())
    }

    pub fn build_for(self, dark: bool) -> El {
        let t = tokens(dark);
        let k = crate::kit(dark);
        let side = match self.size {
            LoaderSize::Small => 12.0,
            LoaderSize::Control => 15.0,
            LoaderSize::Icon => t.length(Length::Icon).px(),
            LoaderSize::Custom(px) => px,
        };
        let mut loader = rune_kit::Loader::new().size(side).period(self.seconds);
        if let Some(color) = self.color {
            loader = loader.color(color);
        }
        let mut built = loader.build(&k);
        if let Some(key) = self.key {
            built = built.key(key);
        }
        if let Some(label) = self.label {
            built.role("status").label(label)
        } else {
            built.a11y_hidden()
        }
    }
}

/// Inline muted loading status announcement (`role="status"`).
pub fn status(message: impl Into<String>) -> El {
    crate::feedback::inline_status(message)
}

/// Square inset loading status card (`surface-inset`, `border-base`, `role="status"`).
pub fn card(message: impl Into<String>) -> El {
    let t = tokens(layout::dark());
    el().full_width()
        .min_w(0.0)
        .pad(Space::Sm)
        .fill(t.color("surface-inset"))
        .border(1.0, t.color("border-base"))
        .role("status")
        .child(
            text(message.into())
                .text_role(TextRole::Small)
                .color(t.color("text-muted"))
                .wrap(),
        )
}

/// Non-black progressive loading placeholder inside the conversation reading area:
/// uses `--surface-canvas` with understated square-cornered `--surface-inset` skeleton rows
/// and a screen-reader-accessible `role="status"` loading indicator.
pub fn conversation_skeleton(loading_label: &'static str) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let k = crate::kit(dark);
    let pad = t.space(Space::Lg).px();
    let gap = t.space(Space::Md).px();
    let card_pad = t.space(Space::Md).px();
    let bar_gap = t.space(Space::Sm).px();
    let border = t.color("border-base");
    let bar_fill = Color {
        a: border.a * 0.32,
        ..border
    };
    let card_bg = t.color("surface-inset");
    let muted = t.color("text-muted");
    let skeleton_bar = |width_frac: f32, height: f32| {
        rune_kit::Skeleton::new()
            .height(height)
            .radius(0.0)
            .color(bar_fill)
            .build(&k)
            .w_frac(width_frac)
    };
    let skeleton_card = |lines: &[(f32, f32)]| {
        let mut card = col()
            .w_full()
            .padding(card_pad)
            .gap(bar_gap)
            .fill(card_bg)
            .border(1.0, border)
            .a11y_hidden();
        for &(w, h) in lines {
            card = card.child(skeleton_bar(w, h));
        }
        card
    };
    col()
        .key("history-loading-skeleton")
        .w_full()
        .h_full()
        .reading_surface()
        .padding(pad)
        .gap(gap)
        .justify_end()
        .child(skeleton_card(&[(0.22, 12.0), (0.86, 14.0), (0.64, 14.0)]))
        .child(skeleton_card(&[
            (0.18, 12.0),
            (0.92, 14.0),
            (0.78, 14.0),
            (0.45, 14.0),
        ]))
        .child(
            row()
                .w_full()
                .justify_center()
                .pt(t.space(Space::Xs).px())
                .child(
                    text(loading_label)
                        .font(t.text(TextRole::Small))
                        .color(muted)
                        .role("status")
                        .label_static(loading_label),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    #[test]
    fn spinner_and_card_preserve_roles_and_square_geometry() {
        let mut rt = Runtime::new(
            (),
            |_, cx| {
                layout::render(cx, |_| {
                    col()
                        .w_full()
                        .child(
                            LoadingIndicator::spinner()
                                .size(LoaderSize::Control)
                                .key("spin")
                                .build(),
                        )
                        .child(card("Loading...").key("load-card"))
                })
            },
            (240.0, 120.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let els = rt.elements();
        let spin = els
            .iter()
            .find(|n| n.key.as_deref() == Some("spin"))
            .expect("spinner");
        assert_eq!(spin.rect[2], 15.0);
        assert_eq!(spin.rect[3], 15.0);
        let load_card = els
            .iter()
            .find(|n| n.key.as_deref() == Some("load-card"))
            .expect("loading card");
        assert_eq!(load_card.role, "status");
        assert_eq!(load_card.radius, 0.0);
    }
}
