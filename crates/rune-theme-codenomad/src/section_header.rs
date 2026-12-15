//! Shared section and card headers with consistent typography, optional icon,
//! inline info triggers and right-aligned counters, status or actions.
use crate::{
    Length, Space, TextRole,
    chip::{Chip, ChipTone},
    layout::{Layout, dark},
    tokens,
};
use rune::{El, Icon, TextStyle, col, el, icon, row, text};

const LAUNCHER_HEADING_SIZE: f32 = 12.5;

/// Typographic hierarchy for section and card headings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeaderScale {
    /// Settings card heading (`font-size-base` semibold, or 15 px in legacy settings scale).
    Card,
    /// Compact panel card heading (`font-size-sm` semibold — Missions briefing, verdict, playbook).
    Compact,
    /// Inline section or dialog card title (`TextRole::Title`, `text-primary`).
    Title,
    /// Right-panel service sub-section heading (`TextRole::Button`).
    Service,
    /// Quiet section label (`TextRole::Label`, `text-secondary` — tool/task sections).
    Label,
    /// Truncated muted panel sub-section heading (`TextRole::Small`, `text-muted`).
    Panel,
    /// Launcher panel card heading (`12.5px` semibold).
    Launcher,
    /// Uppercase category heading (`TextRole::Small` semibold muted — command palette groups).
    Category,
}

pub(crate) fn heading_style(scale: HeaderScale, legacy: bool, is_dark: bool) -> TextStyle {
    let t = tokens(is_dark);
    match scale {
        HeaderScale::Card => {
            let size = if legacy {
                15.0
            } else {
                t.number("font-size-base").px()
            };
            TextStyle::new(size, t.number("font-weight-semibold").px())
                .lh(size * t.number("line-height-tight").px())
        }
        HeaderScale::Compact => {
            let size = t.number("font-size-sm").px();
            TextStyle::new(size, t.number("font-weight-semibold").px())
                .lh(size * t.number("line-height-tight").px())
        }
        HeaderScale::Title => t.text(TextRole::Title),
        HeaderScale::Service => t.text(TextRole::Button),
        HeaderScale::Label => t.text(TextRole::Label),
        HeaderScale::Panel => t.text(TextRole::Small),
        HeaderScale::Launcher => {
            TextStyle::new(LAUNCHER_HEADING_SIZE, t.number("font-weight-semibold").px())
                .lh(LAUNCHER_HEADING_SIZE * t.number("line-height-tight").px())
        }
        HeaderScale::Category => {
            let base = t.text(TextRole::Small);
            TextStyle {
                weight: 600.0,
                tracking: 0.3,
                ..base
            }
        }
    }
}

fn heading_color_role(scale: HeaderScale) -> &'static str {
    match scale {
        HeaderScale::Card
        | HeaderScale::Compact
        | HeaderScale::Title
        | HeaderScale::Service
        | HeaderScale::Launcher => "text-primary",
        HeaderScale::Label => "text-secondary",
        HeaderScale::Panel | HeaderScale::Category => "text-muted",
    }
}

/// Standalone styled heading text using the shared [`HeaderScale`] typography.
pub fn heading(title: &str, scale: HeaderScale) -> El {
    heading_text(title, scale, false)
}

/// Standalone styled heading text using the shared [`HeaderScale`] typography.
pub fn heading_text(title: &str, scale: HeaderScale, legacy: bool) -> El {
    heading_text_for(title, scale, legacy, dark())
}

pub fn heading_text_for(title: &str, scale: HeaderScale, legacy: bool, is_dark: bool) -> El {
    let t = tokens(is_dark);
    let rendered = if matches!(scale, HeaderScale::Category) {
        text(title.to_uppercase()).label(title)
    } else {
        text(title)
    };
    let styled = rendered
        .role("heading")
        .font(heading_style(scale, legacy, is_dark))
        .color(t.color(heading_color_role(scale)))
        .shrink();
    if matches!(scale, HeaderScale::Panel) {
        styled.truncate().min_w(0.0)
    } else {
        styled.wrap()
    }
}

/// Shared section/card header row: optional leading control or icon, heading + optional
/// subtitle and inline info button on the left, optional status/counter/actions on the right.
pub struct SectionHeader {
    title: String,
    title_key: Option<String>,
    key: Option<String>,
    scale: HeaderScale,
    legacy_scale: bool,
    heading_role: bool,
    truncate_title: bool,
    wrap_anywhere: bool,
    wrap_row: bool,
    gap: Space,
    leading: Option<El>,
    icon: Option<(&'static Icon, &'static str, Option<f32>, bool)>,
    subtitle: Option<String>,
    subtitle_key: Option<String>,
    inline_after_title: Vec<El>,
    status: Option<String>,
    counter: Option<String>,
    trailing: Vec<El>,
}

impl SectionHeader {
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            title_key: None,
            key: None,
            scale: HeaderScale::Card,
            legacy_scale: false,
            heading_role: true,
            truncate_title: false,
            wrap_anywhere: false,
            wrap_row: true,
            gap: Space::Sm,
            leading: None,
            icon: None,
            subtitle: None,
            subtitle_key: None,
            inline_after_title: Vec::new(),
            status: None,
            counter: None,
            trailing: Vec::new(),
        }
    }

    pub fn scale(mut self, scale: HeaderScale) -> Self {
        self.scale = scale;
        self
    }

    pub fn legacy_scale(mut self, legacy: bool) -> Self {
        self.legacy_scale = legacy;
        self
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn title_key(mut self, key: impl Into<String>) -> Self {
        self.title_key = Some(key.into());
        self
    }

    pub fn heading_role(mut self, heading: bool) -> Self {
        self.heading_role = heading;
        self
    }

    pub fn truncate_title(mut self, truncate: bool) -> Self {
        self.truncate_title = truncate;
        self
    }

    pub fn wrap_anywhere(mut self, wrap_anywhere: bool) -> Self {
        self.wrap_anywhere = wrap_anywhere;
        self
    }

    pub fn wrap_row(mut self, wrap_row: bool) -> Self {
        self.wrap_row = wrap_row;
        self
    }

    pub fn separate(mut self, gap: Space) -> Self {
        self.gap = gap;
        self
    }

    pub fn leading(mut self, control: El) -> Self {
        self.leading = Some(control);
        self
    }

    pub fn icon(mut self, glyph: &'static Icon) -> Self {
        self.icon = Some((glyph, "text-muted", None, false));
        self
    }

    pub fn icon_colored(mut self, glyph: &'static Icon, color_role: &'static str) -> Self {
        self.icon = Some((glyph, color_role, None, false));
        self
    }

    pub(crate) fn icon_size_px(mut self, size: f32) -> Self {
        if let Some(entry) = &mut self.icon {
            entry.2 = Some(size);
        }
        self
    }

    pub fn icon_top_aligned(mut self, top: bool) -> Self {
        if let Some(entry) = &mut self.icon {
            entry.3 = top;
        }
        self
    }

    pub fn subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.subtitle = Some(subtitle.into());
        self
    }

    pub fn maybe_subtitle(mut self, subtitle: Option<String>) -> Self {
        self.subtitle = subtitle;
        self
    }

    pub fn subtitle_key(mut self, key: impl Into<String>) -> Self {
        self.subtitle_key = Some(key.into());
        self
    }

    pub fn inline_after_title(mut self, item: El) -> Self {
        self.inline_after_title.push(item);
        self
    }

    pub fn maybe_inline_after_title(mut self, item: Option<El>) -> Self {
        if let Some(item) = item {
            self.inline_after_title.push(item);
        }
        self
    }

    pub fn status(mut self, status: impl Into<String>) -> Self {
        self.status = Some(status.into());
        self
    }

    pub fn maybe_status(mut self, status: Option<&str>) -> Self {
        self.status = status.map(str::to_owned);
        self
    }

    pub fn counter(mut self, counter: impl Into<String>) -> Self {
        self.counter = Some(counter.into());
        self
    }

    pub fn trailing(mut self, item: El) -> Self {
        self.trailing.push(item);
        self
    }

    pub fn maybe_trailing(mut self, item: Option<El>) -> Self {
        if let Some(item) = item {
            self.trailing.push(item);
        }
        self
    }

    pub fn trailing_items(mut self, items: impl IntoIterator<Item = El>) -> Self {
        self.trailing.extend(items);
        self
    }

    pub fn build(self) -> El {
        self.build_for(dark())
    }

    pub fn build_for(self, is_dark: bool) -> El {
        let t = tokens(is_dark);
        let mut title_el = if matches!(self.scale, HeaderScale::Category) {
            text(self.title.to_uppercase()).label(self.title)
        } else {
            text(self.title)
        }
        .font(heading_style(self.scale, self.legacy_scale, is_dark))
        .color(t.color(heading_color_role(self.scale)));
        if let Some(title_key) = self.title_key {
            title_el = title_el.key(title_key);
        }
        if self.heading_role {
            title_el = title_el.role("heading");
        }
        let truncate_title = self.truncate_title
            || (matches!(self.scale, HeaderScale::Panel) && !self.wrap_anywhere);
        title_el = if truncate_title {
            title_el.truncate().shrink().min_w(0.0)
        } else if self.wrap_anywhere {
            title_el.wrap_anywhere().shrink().min_w(0.0)
        } else {
            title_el.wrap().shrink()
        };

        let has_right =
            self.status.is_some() || self.counter.is_some() || !self.trailing.is_empty();
        let icon_top = self.icon.is_some_and(|(_, _, _, top)| top);

        let title_or_stack = if let Some(subtitle) = self.subtitle {
            let mut sub_el = text(subtitle)
                .text_role(TextRole::Small)
                .color(t.color("text-muted"));
            if let Some(sub_key) = self.subtitle_key {
                sub_el = sub_el.key(sub_key);
            }
            sub_el = if self.truncate_title {
                sub_el.truncate()
            } else {
                sub_el.wrap()
            };
            let title_line = if self.inline_after_title.is_empty() {
                title_el
            } else {
                row()
                    .center_y()
                    .min_w(0.0)
                    .shrink()
                    .separate(Space::Xs)
                    .child(title_el)
                    .children(self.inline_after_title)
            };
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .separate(Space::Xxs)
                .child(title_line)
                .child(sub_el)
        } else if !self.inline_after_title.is_empty() {
            row()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .center_y()
                .separate(Space::Xs)
                .child(title_el)
                .children(self.inline_after_title)
        } else if truncate_title && self.icon.is_none() && self.leading.is_none() {
            title_el.grow(1.0)
        } else {
            title_el
        };

        let left_group = if let Some((glyph, color_role, size, top)) = self.icon {
            let icon_size = size.unwrap_or_else(|| t.length(Length::Icon).px());
            let glyph_el = icon(glyph, icon_size)
                .color(t.color(color_role))
                .a11y_hidden();
            let glyph_slot = if top {
                el().pt(2.0).a11y_hidden().child(glyph_el)
            } else {
                glyph_el
            };
            let mut group = row()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .separate(self.gap)
                .child(glyph_slot)
                .child(title_or_stack);
            if !top {
                group = group.center_y();
            }
            group
        } else {
            title_or_stack
        };

        let mut header = row().full_width().min_w(0.0).separate(self.gap);
        if let Some(key) = self.key {
            header = header.key(key);
        }
        if !icon_top {
            header = header.center_y();
        }
        if self.wrap_row {
            header = header.flex_wrap();
        }
        if has_right {
            header = header.justify_between();
        }
        if let Some(leading) = self.leading {
            header = header.child(leading);
        }
        header = header.child(left_group);

        let mut right_items = Vec::new();
        if let Some(status) = self.status {
            right_items.push(
                text(status)
                    .text_role(TextRole::Small)
                    .color(t.color("text-muted"))
                    .role("status")
                    .wrap(),
            );
        }
        if let Some(counter) = self.counter {
            right_items.push(
                Chip::new(counter)
                    .tone(ChipTone::InsetBordered)
                    .text_role(TextRole::Small)
                    .build_for(is_dark),
            );
        }
        right_items.extend(self.trailing);

        match right_items.len() {
            0 => header,
            1 => header.child(right_items.pop().unwrap()),
            _ => header.child(row().center_y().separate(self.gap).children(right_items)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout;
    use rune::{Env, Runtime};

    #[test]
    fn heading_scales_preserve_role_wrapping_truncation_and_category_label() {
        let mut rt = Runtime::new(
            (),
            |_, cx| {
                layout::render(cx, |_| {
                    col()
                        .w(320.0)
                        .child(heading("Catalog", HeaderScale::Title).key("h-title"))
                        .child(heading("Attention", HeaderScale::Service).key("h-service"))
                        .child(heading("Models", HeaderScale::Panel).key("h-panel"))
                        .child(heading("Navigation", HeaderScale::Category).key("h-cat"))
                })
            },
            (360.0, 240.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let elements = rt.elements();

        let title = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("h-title"))
            .expect("title heading");
        assert_eq!(title.role, "heading");
        assert!(title.wrap);

        let service = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("h-service"))
            .expect("service heading");
        assert_eq!(service.role, "heading");
        assert!(service.wrap);

        let panel = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("h-panel"))
            .expect("panel heading");
        assert_eq!(panel.role, "heading");
        assert!(panel.truncate);

        let category = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("h-cat"))
            .expect("category heading");
        assert_eq!(category.role, "heading");
        assert_eq!(category.text.as_deref(), Some("NAVIGATION"));
        assert_eq!(category.label.as_deref(), Some("Navigation"));
    }

    #[test]
    fn section_header_composes_inline_trigger_status_and_counter() {
        let mut rt = Runtime::new(
            (),
            |_, cx| {
                layout::render(cx, |_| {
                    col()
                        .w(320.0)
                        .child(
                            SectionHeader::new("Defaults")
                                .key("sec-row")
                                .title_key("sec-title")
                                .scale(HeaderScale::Title)
                                .inline_after_title(
                                    el().key("sec-info").role("button").label("Defaults info"),
                                )
                                .status("Ready")
                                .counter("2")
                                .build(),
                        )
                        .child(
                            SectionHeader::new("Models")
                                .title_key("sec-panel-title")
                                .scale(HeaderScale::Panel)
                                .build(),
                        )
                })
            },
            (360.0, 160.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let elements = rt.elements();

        let title = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("sec-title"))
            .expect("section title");
        assert_eq!(title.role, "heading");
        assert_eq!(title.text.as_deref(), Some("Defaults"));

        let panel_title = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("sec-panel-title"))
            .expect("panel section title");
        assert_eq!(panel_title.role, "heading");
        assert!(
            panel_title.truncate,
            "HeaderScale::Panel in SectionHeader must truncate like heading()"
        );

        assert!(
            elements
                .iter()
                .any(|el| el.key.as_deref() == Some("sec-info") && el.role == "button"),
            "inline_after_title control must render beside the heading"
        );
        assert!(
            elements
                .iter()
                .any(|el| el.role == "status" && el.text.as_deref() == Some("Ready")),
            "status text must keep role=status"
        );
        assert!(
            elements.iter().any(|el| el.text.as_deref() == Some("2")),
            "counter chip must render"
        );
    }
}
