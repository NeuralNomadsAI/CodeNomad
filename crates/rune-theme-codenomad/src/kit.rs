//! Map shared CodeNomad surface roles onto rune-kit's generic semantic schema.
//! Component geometry, glyphs and spring-curve parity remain explicit qualification gaps.
use crate::{
    Length, MotionRole, Space, TextRole, document,
    palettes::{CustomPalette, ResolvedPalette},
    tokens,
};
use rune::{Color, Spring, TextStyle};
use rune_kit::{
    ButtonMetrics, BySize, CheckboxColors, DialogMetrics, Elevation, FieldMetrics, IconButtonLook,
    IconButtonMetrics, ImageZoomMetrics, KeybindMetrics, Kit, MenuCheckPlacement, MenuMetrics,
    Metrics, Motion, Palette, PopoverMetrics, PopupRowMetrics, ProgressMetrics, Radius,
    SegmentedMetrics, SelectMetrics, StateColors, SwitchLook, SwitchMetrics, TextAreaMetrics, Type,
    css, glyphs,
};
use std::{ops::Deref, rc::Rc, sync::OnceLock};

pub(crate) enum DynamicKit {
    Base,
    Field,
    Code,
}

enum KitRefInner {
    Static(&'static Kit),
    Dynamic(Rc<CustomPalette>, DynamicKit),
}

pub struct KitRef(KitRefInner);

impl KitRef {
    pub(crate) fn static_kit(kit: &'static Kit) -> Self {
        Self(KitRefInner::Static(kit))
    }

    pub(crate) fn dynamic(palette: Rc<CustomPalette>, variant: DynamicKit) -> Self {
        Self(KitRefInner::Dynamic(palette, variant))
    }
}

impl Deref for KitRef {
    type Target = Kit;
    fn deref(&self) -> &Kit {
        match &self.0 {
            KitRefInner::Static(kit) => kit,
            KitRefInner::Dynamic(palette, DynamicKit::Base) => palette.kit(),
            KitRefInner::Dynamic(palette, DynamicKit::Field) => palette.field_kit(),
            KitRefInner::Dynamic(palette, DynamicKit::Code) => palette.code_kit(),
        }
    }
}

impl AsRef<Kit> for KitRef {
    fn as_ref(&self) -> &Kit {
        self
    }
}

pub fn kit(dark: bool) -> KitRef {
    if let Some(palette) = crate::palettes::active(dark) {
        return match palette {
            ResolvedPalette::BuiltIn(palette) => {
                KitRef::static_kit(palette.kit.get_or_init(|| build(dark)))
            }
            ResolvedPalette::Custom(palette) => KitRef::dynamic(palette, DynamicKit::Base),
        };
    }
    static KITS: [OnceLock<Box<Kit>>; 4] = [const { OnceLock::new() }; 4];
    KitRef::static_kit(KITS[crate::palette_index(dark)].get_or_init(|| build(dark)))
}
pub fn field_kit(dark: bool) -> KitRef {
    if let Some(palette) = crate::palettes::active(dark) {
        return match palette {
            ResolvedPalette::BuiltIn(palette) => {
                KitRef::static_kit(palette.field.get_or_init(|| build_field_kit(&kit(dark))))
            }
            ResolvedPalette::Custom(palette) => KitRef::dynamic(palette, DynamicKit::Field),
        };
    }
    static FIELDS: [OnceLock<Box<Kit>>; 4] = [const { OnceLock::new() }; 4];
    KitRef::static_kit(
        FIELDS[crate::palette_index(dark)].get_or_init(|| build_field_kit(&kit(dark))),
    )
}
#[inline(never)]
pub(crate) fn build_field_kit(base: &Kit) -> Box<Kit> {
    let mut kit = Box::new(base.clone());
    kit.c.bg_base = kit.c.surface_base;
    kit
}
pub(crate) fn field_metrics(dark: bool) -> FieldMetrics {
    field_kit(dark)
        .metrics
        .field
        .expect("field_kit defines field metrics")
}
#[inline(never)]
pub(crate) fn build(dark: bool) -> Box<Kit> {
    let t = tokens(dark);
    let shadows = if crate::layout::source_palette() {
        &document()["product"][t.mode()]["shadows"]
    } else {
        &document()["shadows"][t.mode()]
    };
    let active = crate::palettes::active(dark);
    build_from(dark, &|name| t.color(name), &|name| {
        active.as_ref().map_or_else(
            || shadows[name].as_str().expect("generated CSS shadow"),
            |p| p.shadow(name),
        )
    })
}

#[inline(never)]
fn build_palette(dark: bool, c: &dyn Fn(&str) -> Color) -> Palette {
    let state = |bg, fg| StateColors {
        bg: c(bg),
        fg: c(fg),
        border: c(fg),
        icon: c(fg),
    };
    Palette {
        page: c("surface-canvas"),
        bg_base: c("surface-canvas"),
        bg_deep: c("surface-inset"),
        layer_01: c("surface-secondary"),
        layer_02: c("surface-overlay"),
        layer_03: c("surface-overlay"),
        // Distinct off-track capsule surface for rune_kit::Switch across every palette.
        layer_04: crate::palettes::mix_oklab_color(
            c("text-muted"),
            if dark { 0.34 } else { 0.28 },
            c("surface-secondary"),
        ),
        bg_inverse: c("text-primary"),
        bg_contrast: c("accent-primary"),
        bg_button_neutral: c("surface-control"),
        bg_icon_button_contrast: c("accent-primary"),
        bg_accent: c("accent-primary"),
        // CodeNomad's primary button is flat; its computed stylesheet has no gradient sheen.
        submit_highlight: Color::TRANSPARENT,
        submit_hover: c("accent-hover"),
        submit_fg: c("text-on-accent"),
        submit_icon: c("text-on-accent"),
        text_base: c("text-primary"),
        text_muted: c("text-secondary"),
        text_faint: c("text-muted"),
        text_inverse: c("text-inverted"),
        text_contrast: c("text-on-accent"),
        text_accent: c("accent-primary"),
        icon_base: c("text-primary"),
        icon_muted: c("text-secondary"),
        icon_faint: c("text-muted"),
        icon_inverse: c("text-inverted"),
        icon_contrast: c("text-on-accent"),
        icon_accent: c("accent-primary"),
        border_muted: c("border-muted"),
        border_base: c("border-base"),
        border_strong: c("border-strong"),
        border_focus: c("focus-ring-color"),
        hover: c("surface-hover-overlay"),
        pressed: c("surface-hover-overlay"),
        contrast_hover: c("accent-hover"),
        contrast_pressed: c("accent-hover"),
        scrim: c("overlay-scrim"),
        depth_top: Color::TRANSPARENT,
        depth_bottom: Color::TRANSPARENT,
        white: c("text-on-accent").alpha(1.0),
        black: c("overlay-scrim").alpha(1.0),
        knob: if dark {
            c("text-primary")
        } else {
            c("surface-field")
        },
        knob_on: crate::selection_controls::selection_mark_on(c("accent-primary")),
        success: state("status-ready-bg", "status-ready-fg"),
        warning: state("status-starting-bg", "status-starting-fg"),
        danger: state("status-error-bg", "status-error-fg"),
        info: state("badge-neutral-bg", "accent-primary"),
        surface_base: c("surface-field"),
        surface_weak: c("surface-muted"),
        surface_hover: c("surface-hover"),
        surface_raised: c("surface-overlay"),
        surface_raised_base: c("surface-overlay"),
        surface_raised_hover: c("surface-hover"),
        surface_float: c("surface-overlay"),
        surface_disabled: c("surface-control"),
        border_weak: c("border-muted"),
        border_hover: c("border-strong"),
        border_active: c("accent-primary"),
        border_disabled: c("border-muted"),
        text_strong: c("text-primary"),
        text_weak: c("text-secondary"),
        text_invert_strong: c("text-inverted"),
        icon_weaker: c("text-muted"),
        std_border: c("border-base"),
        std_icon: c("text-primary"),
        std_icon_invert: c("text-inverted"),
        std_icon_strong: c("text-primary"),
        std_text: c("text-primary"),
    }
}

#[inline(never)]
fn build_elevation(
    c: &dyn Fn(&str) -> Color,
    shadow_css: &dyn Fn(&str) -> &'static str,
) -> Elevation {
    let shadow = |name| css::box_shadows(shadow_css(name), |color| color);
    let border = vec![rune::Shadow {
        spread: 1.0,
        color: c("border-base"),
        inset: true,
        ..rune::Shadow::default()
    }];
    let mut elevation = Elevation::default().with_input(border.clone());
    elevation.button_neutral = border;
    elevation.raised = shadow("panel-shadow");
    elevation.floating = shadow("popover-shadow");
    elevation.overlay = shadow("panel-shadow-strong");
    elevation.md = shadow("panel-shadow");
    elevation
}

#[inline(never)]
fn build_type(dark: bool) -> Type {
    let t = tokens(dark);
    let medium = |role| {
        let mut style = t.text(role);
        style.weight = t.number("font-weight-medium").px();
        style
    };
    Type {
        ui: t.text(TextRole::Body),
        ui_medium: t.text(TextRole::Button),
        ui_compact: t.text(TextRole::Label),
        small: t.text(TextRole::Small),
        small_medium: medium(TextRole::Small),
        body: t.text(TextRole::Body),
        body_medium: medium(TextRole::Body),
        text_small: t.text(TextRole::Body),
        text_small_medium: medium(TextRole::Body),
        text_xsmall: t.text(TextRole::Label),
        text_xsmall_medium: t.text(TextRole::Button),
        mono: t.text(TextRole::Mono),
    }
}

#[inline(never)]
fn fill_control_metrics(
    metrics: &mut Metrics,
    dark: bool,
    c: &dyn Fn(&str) -> Color,
    radius: &Radius,
) {
    let t = tokens(dark);
    let button_radius = t.number("button-radius").px();
    let pad_xxs = t.space(Space::Xxs).px();
    let pad_xs = t.space(Space::Xs).px();
    let pad_sm = t.space(Space::Sm).px();
    let pad_md = t.length(Length::ButtonPadX).px();
    let pad_lg = t.space(Space::Lg).px();
    let control_height = t.length(Length::Control).px();
    let mini_height = t.length(Length::ControlSmall).px() - pad_xs;
    let icon_sm = t.space(Space::Md).px();
    let icon_md = t.length(Length::Icon).px();
    let icon_lg = t.space(Space::Lg).px();
    let switch_inset = pad_xxs;
    let switch = |track_width, track_height| {
        let knob = track_height - 2.0 * switch_inset;
        SwitchMetrics {
            track_width,
            track_height,
            knob_width: knob,
            knob_height: knob,
            inset: switch_inset,
        }
    };
    metrics.button = Some(BySize {
        mini: ButtonMetrics {
            height: mini_height,
            padding_x: pad_sm,
            radius: button_radius,
            icon: icon_sm,
        },
        small: ButtonMetrics {
            height: t.length(Length::ControlSmall).px(),
            padding_x: pad_sm,
            radius: button_radius,
            icon: icon_md,
        },
        regular: ButtonMetrics {
            height: control_height,
            padding_x: pad_md,
            radius: button_radius,
            icon: icon_md,
        },
        large: ButtonMetrics {
            height: t.length(Length::TouchCompact).px(),
            padding_x: pad_md,
            radius: button_radius,
            icon: icon_lg,
        },
        extra_large: ButtonMetrics {
            height: t.length(Length::TouchTarget).px(),
            padding_x: pad_lg,
            radius: button_radius,
            icon: icon_lg,
        },
    });
    let (active, hover) = crate::Tokens::toggle_fills(c("icon-toggle-active-bg"));
    metrics.icon_button_look = Some(IconButtonLook {
        active_fill: Some(active),
        active_hover: Some(hover),
        active_ink: Some(c("text-primary")),
    });
    metrics.icon_button = Some(BySize {
        mini: IconButtonMetrics {
            size: mini_height,
            radius: button_radius,
            icon: icon_sm,
        },
        small: IconButtonMetrics {
            size: t.length(Length::IconButton).px(),
            radius: button_radius,
            icon: icon_md,
        },
        regular: IconButtonMetrics {
            size: control_height,
            radius: button_radius,
            icon: icon_md,
        },
        large: IconButtonMetrics {
            size: t.length(Length::TouchCompact).px(),
            radius: button_radius,
            icon: icon_lg,
        },
        extra_large: IconButtonMetrics {
            size: t.length(Length::TouchTarget).px(),
            radius: button_radius,
            icon: icon_lg,
        },
    });
    // Circular thumb (knob_width == knob_height) inside a capsule track, matching switches.css.
    metrics.switch = Some(BySize {
        mini: switch(control_height, pad_lg),
        small: switch(t.length(Length::TouchCompact).px(), mini_height),
        regular: switch(
            t.length(Length::Selector).px(),
            t.length(Length::ControlSmall).px(),
        ),
        large: switch(t.length(Length::TouchTarget).px(), control_height),
        extra_large: switch(
            t.length(Length::TouchTarget).px() + pad_sm,
            t.length(Length::TouchCompact).px(),
        ),
    });
    metrics.switch_look = Some(SwitchLook {
        sheen: false,
        knob_depth: false,
        track_border: 1.0,
        track_border_off: c("border-base"),
        track_border_on: c("accent-primary"),
    });
    // Keep the 1px inset focus ring so full-width fields inside scroll clips stay unclipped.
    metrics.field = Some(FieldMetrics {
        height: control_height,
        large_height: t.length(Length::TouchCompact).px(),
        padding_x: pad_sm,
        radius: radius.md,
        focus_width: 1.0,
        focus_offset: -1.0,
    });
    metrics.text_area = Some(TextAreaMetrics {
        style: t.text(TextRole::Body),
        padding: pad_sm,
    });
    metrics.checkbox = Some(CheckboxColors {
        fill: c("accent-primary"),
        border: c("accent-primary"),
        mark: crate::selection_controls::selection_mark_on(c("accent-primary")),
        unchecked_fill: Some(c("surface-field")),
        unchecked_border: Some(crate::selection_controls::unchecked_border(dark, c)),
        size: 16.0,
        radius: radius.sm,
        border_width: 1.0,
    });
    metrics.segmented = Some(SegmentedMetrics {
        height: control_height,
        padding_x: pad_md,
        radius: button_radius,
        inset: 0.0,
        gap: 0.0,
    });
    metrics.disclosure_header_height = Some(control_height);
    metrics.progress = Some(ProgressMetrics {
        height: pad_sm,
        border_width: 1.0,
        track_radius: radius.sm,
        fill_radius: radius.sm,
    });
    metrics.divider_thickness = Some(1.0);
}

#[inline(never)]
fn fill_overlay_metrics(
    metrics: &mut Metrics,
    dark: bool,
    c: &dyn Fn(&str) -> Color,
    ty: &Type,
    radius: &Radius,
) {
    let t = tokens(dark);
    let pad_xxs = t.space(Space::Xxs).px();
    let pad_xs = t.space(Space::Xs).px();
    let pad_lg = t.space(Space::Lg).px();
    let control_height = t.length(Length::Control).px();
    let mini_height = t.length(Length::ControlSmall).px() - pad_xs;
    let icon_sm = t.space(Space::Md).px();
    metrics.keybind = Some(KeybindMetrics {
        height: mini_height,
        padding_x: pad_xs + pad_xxs,
        radius: radius.sm,
        border_width: 1.0,
        border_color: c("kbd-border"),
        label: TextStyle {
            line_height: t.number("font-size-xs").px(),
            ..ty.small_medium
        },
        fill: None,
        text_color: None,
    });
    metrics.dialog = Some(DialogMetrics {
        radius: radius.md,
        padding: pad_lg,
        title: Some(t.text(TextRole::Title)),
        fill: None,
        border_width: 0.0,
        border_color: None,
        close_button_size: None,
    });
    metrics.image_zoom = Some(ImageZoomMetrics {
        bar_radius: radius.lg,
        preview_bar_fill: Some(c("surface-overlay")),
        stage_backdrop_fill: Some(c("surface-canvas")),
        stage_bar_fill: Some(c("surface-overlay")),
        stage_bar_border_width: t.metric("actionMenu", "borderTopWidth").px(),
        stage_bar_border_color: Some(c("border-base")),
    });
    metrics.popup_row = Some(PopupRowMetrics {
        height: control_height,
        radius: radius.sm,
        selected_fill: None,
    });
    metrics.select = Some(SelectMetrics {
        chevron: icon_sm,
        chevron_box: mini_height,
    });
    metrics.popover = Some(PopoverMetrics {
        min_width: t.metric("actionMenu", "minWidth").px(),
        max_width: 320.0,
        border_width: 1.0,
        border_color: None,
    });
    metrics.menu = Some(MenuMetrics {
        padding: pad_xxs,
        standard_padding: t.metric("actionMenu", "paddingTop").px(),
        separator_above: pad_xxs,
        separator_below: pad_xxs,
        standard_separator_above: pad_xs,
        standard_separator_below: pad_xs,
        standard_inner_border: t.metric("actionMenu", "borderTopWidth").px(),
        border_width: 0.0,
        border_color: None,
        fill: None,
        check_placement: MenuCheckPlacement::Trailing,
        check_color: None,
        selected_fill: None,
    });
}

#[inline(never)]
pub(crate) fn build_from(
    dark: bool,
    color_of: &dyn Fn(&str) -> Color,
    shadow_css: &dyn Fn(&str) -> &'static str,
) -> Box<Kit> {
    let t = tokens(dark);
    let radius = Radius {
        xs: t.number("radius-xs").px(),
        sm: t.number("radius-sm").px(),
        md: t.number("radius-md").px(),
        lg: t.number("radius-lg").px(),
        xl: t.number("radius-xl").px(),
    };
    let mut kit = Box::new(Kit {
        dark,
        c: build_palette(dark, color_of),
        elevation: build_elevation(color_of, shadow_css),
        glyph: glyphs::DEFAULT,
        // Text roles fall back to the palette (`Kit::c`).
        roles: Default::default(),
        ty: build_type(dark),
        radius,
        // Source durations are exact; CSS easing and spring curves require separate qualification.
        motion: Motion {
            control: Spring::new(t.duration_seconds(MotionRole::Control), 0.0),
            overlay: Spring::new(t.duration_seconds(MotionRole::Control), 0.0),
            disclosure: Spring::new(t.duration_seconds(MotionRole::Disclosure), 0.0),
            hover: None,
            press: None,
        },
        blend_over: Some(color_of("surface-canvas")),
        ring: None,
        invalid_text: false,
        segments_fit_labels: false,
        popover_escape: false,
        forced: None,
        metrics: Metrics::default(),
        extensions: Default::default(),
    });
    fill_control_metrics(&mut kit.metrics, dark, color_of, &kit.radius);
    fill_overlay_metrics(&mut kit.metrics, dark, color_of, &kit.ty, &kit.radius);
    kit
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Cx, El, Env, Runtime, TextEdit, col};
    use rune_kit::{Button, Checkbox, ControlSize, Switch, TextInput};

    #[test]
    fn toggle_hover_icon_uses_palette_accent_primary_in_every_palette() {
        let check = |id: &str, dark: bool| {
            let t = tokens(dark);
            assert_eq!(
                kit(dark).c.icon_accent,
                t.color("accent-primary"),
                "{id} icon_accent must match accent-primary"
            );
        };
        for palette in crate::palettes::built_in() {
            crate::palettes::with_palette(Some(palette), || check(palette.id, palette.dark));
            if let Some(hc) = crate::palettes::increased_contrast(Some(palette), palette.dark) {
                crate::palettes::with_palette(Some(hc), || check(hc.id, hc.dark));
            }
        }
    }

    #[test]
    fn kit_metrics_follow_generated_tokens_and_drive_rendered_controls() {
        for dark in [false, true] {
            let k = kit(dark);
            let t = tokens(dark);
            let buttons = k.metrics.button.expect("button metrics");
            assert_eq!(buttons.small.height, t.length(Length::ControlSmall).px());
            assert_eq!(buttons.regular.height, t.length(Length::Control).px());
            assert_eq!(buttons.large.height, t.length(Length::TouchCompact).px());
            assert_eq!(
                buttons.extra_large.height,
                t.length(Length::TouchTarget).px()
            );
            assert_eq!(buttons.regular.padding_x, t.length(Length::ButtonPadX).px());
            assert_eq!(buttons.regular.radius, 0.0);

            let switches = k.metrics.switch.expect("switch metrics");
            for size in [
                ControlSize::Mini,
                ControlSize::Small,
                ControlSize::Regular,
                ControlSize::Large,
                ControlSize::ExtraLarge,
            ] {
                let s = switches.get(size);
                assert_eq!(s.knob_width, s.knob_height, "circular switch thumb");
                assert_eq!(s.knob_height, s.track_height - 2.0 * s.inset);
                assert!(s.track_width > s.knob_width + 2.0 * s.inset);
            }

            let field = k.metrics.field.expect("field metrics");
            assert_eq!(field.height, t.length(Length::Control).px());
            assert_eq!(field.large_height, t.length(Length::TouchCompact).px());
            assert_eq!(field.padding_x, t.space(Space::Sm).px());
            assert_eq!(field.radius, 0.0);

            let area = k.metrics.text_area.expect("text_area metrics");
            assert_eq!(area.style, t.text(TextRole::Body));
            assert_eq!(area.padding, t.space(Space::Sm).px());

            let checkbox = k.metrics.checkbox.expect("checkbox colours");
            assert_eq!(checkbox.fill, t.color("accent-primary"));
            assert_eq!(checkbox.border, t.color("accent-primary"));
            assert_eq!(
                checkbox.mark,
                crate::selection_controls::selection_mark_on(t.color("accent-primary"))
            );

            let code_area = crate::document_reader::editor::metrics(dark);
            assert_eq!(code_area.style, crate::document_reader::source_font(dark));
            assert_eq!(code_area.padding, t.space(Space::Sm).px());

            fn view(edit: &TextEdit, cx: &mut Cx<TextEdit>) -> El {
                crate::layout::render(cx, |cx| {
                    let dark = cx.system_dark();
                    let k = kit(dark);
                    col()
                        .w_full()
                        .h_full()
                        .child(Button::new("Default").build(&k).key("btn-default"))
                        .child(
                            Button::new("Small")
                                .control_size(ControlSize::Small)
                                .build(&k)
                                .key("btn-small"),
                        )
                        .child(
                            Button::new("Regular")
                                .control_size(ControlSize::Regular)
                                .build(&k)
                                .key("btn-regular"),
                        )
                        .child(
                            TextInput::new(edit)
                                .label("Field")
                                .build(&field_kit(dark))
                                .key("field-box"),
                        )
                        .child(
                            TextInput::new(edit)
                                .label("Large field")
                                .large()
                                .build(&field_kit(dark))
                                .key("field-large"),
                        )
                        .child(
                            Switch::new(true)
                                .label("Toggle")
                                .build(&k)
                                .key("switch-box"),
                        )
                        .child(
                            Checkbox::new(true)
                                .label("Checked")
                                .build(&k)
                                .key("check-box"),
                        )
                })
            }

            let mut rt = Runtime::new(
                TextEdit::new("hello"),
                view,
                (360.0, 320.0),
                Env::new(dark, 1.0),
            );
            rt.frame(0.0);
            let elements = rt.elements();
            let rect = |key| {
                elements
                    .iter()
                    .find(|node| node.key.as_deref() == Some(key))
                    .unwrap_or_else(|| panic!("missing {key}"))
                    .rect
            };
            assert_eq!(rect("btn-default")[3], buttons.regular.height);
            assert_eq!(rect("btn-small")[3], buttons.small.height);
            assert_eq!(rect("btn-regular")[3], buttons.regular.height);
            let field_floor = k.ty.ui_compact.line_px() + 12.0;
            assert_eq!(rect("field-box")[3], field.height.max(field_floor));
            assert_eq!(rect("field-large")[3], field.large_height.max(field_floor));
            assert!(
                elements.iter().any(|node| {
                    node.path.contains("/check-box/") && node.fill == checkbox.fill
                }),
                "checked checkbox must paint accent-primary fill"
            );
            assert!(
                elements.iter().any(|node| {
                    node.path.contains("/switch-box/")
                        && (node.rect[2] - switches.mini.track_width).abs() < 0.01
                        && (node.rect[3] - switches.mini.track_height).abs() < 0.01
                }),
                "compact switch must render theme-owned track dimensions"
            );
        }
    }

    #[test]
    fn kit_control_and_overlay_metrics_match_codenomad_tokens() {
        for dark in [false, true] {
            let k = kit(dark);
            let t = tokens(dark);
            let control_h = t.length(Length::Control).px();
            let mini_h = t.length(Length::ControlSmall).px() - t.space(Space::Xs).px();

            assert_eq!(
                k.metrics.segmented,
                Some(SegmentedMetrics {
                    height: control_h,
                    padding_x: t.length(Length::ButtonPadX).px(),
                    radius: 0.0,
                    inset: 0.0,
                    gap: 0.0,
                })
            );
            assert_eq!(k.metrics.disclosure_header_height, Some(control_h));
            assert_eq!(
                k.metrics.progress,
                Some(ProgressMetrics {
                    height: t.space(Space::Sm).px(),
                    border_width: 1.0,
                    track_radius: 0.0,
                    fill_radius: 0.0,
                })
            );
            assert_eq!(k.metrics.divider_thickness, Some(1.0));
            assert_eq!(
                k.metrics.keybind,
                Some(KeybindMetrics {
                    height: mini_h,
                    padding_x: t.space(Space::Xs).px() + t.space(Space::Xxs).px(),
                    radius: 0.0,
                    border_width: 1.0,
                    border_color: t.color("kbd-border"),
                    label: TextStyle {
                        line_height: t.number("font-size-xs").px(),
                        ..k.ty.small_medium
                    },
                    fill: None,
                    text_color: None,
                })
            );
            assert_eq!(
                k.metrics.dialog,
                Some(DialogMetrics {
                    radius: 0.0,
                    padding: t.space(Space::Lg).px(),
                    title: Some(t.text(TextRole::Title)),
                    fill: None,
                    border_width: 0.0,
                    border_color: None,
                    close_button_size: None,
                })
            );
            assert_eq!(
                k.metrics.popup_row,
                Some(PopupRowMetrics {
                    height: control_h,
                    radius: 0.0,
                    selected_fill: None,
                })
            );
            assert_eq!(
                k.metrics.select,
                Some(SelectMetrics {
                    chevron: t.space(Space::Md).px(),
                    chevron_box: mini_h,
                })
            );
            assert_eq!(
                k.metrics.popover,
                Some(PopoverMetrics {
                    min_width: t.metric("actionMenu", "minWidth").px(),
                    max_width: 320.0,
                    border_width: 1.0,
                    border_color: None,
                })
            );
            assert_eq!(
                k.metrics.menu,
                Some(MenuMetrics {
                    padding: t.space(Space::Xxs).px(),
                    standard_padding: t.metric("actionMenu", "paddingTop").px(),
                    separator_above: t.space(Space::Xxs).px(),
                    separator_below: t.space(Space::Xxs).px(),
                    standard_separator_above: t.space(Space::Xs).px(),
                    standard_separator_below: t.space(Space::Xs).px(),
                    standard_inner_border: t.metric("actionMenu", "borderTopWidth").px(),
                    border_width: 0.0,
                    border_color: None,
                    fill: None,
                    check_placement: MenuCheckPlacement::Trailing,
                    check_color: None,
                    selected_fill: None,
                })
            );
        }
    }
}
