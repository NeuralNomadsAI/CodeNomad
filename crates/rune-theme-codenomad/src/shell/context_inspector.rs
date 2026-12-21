//! On-demand session context usage inspector dialog.
mod sections;
#[cfg(test)]
mod tests;

use self::sections::{
    render_breakdown_section, render_cache_compaction_section, render_steps_section,
    render_window_section,
};
use crate::{
    Space, TextRole,
    button::{Button, ControlSize},
    card::{Card, CardBorder, CardPadding},
    feedback::{Feedback, FeedbackTone},
    icons::REFRESH_CW,
    layout::{self, Layout},
    loading::{LoaderSize, LoadingIndicator},
    tokens,
    window_control::{CloseKind, close_button},
    window_frame::{
        CenteredDialog, HeaderSurface, UtilityHeader, WindowElevation, WindowFrame,
        clamped_modal_width,
    },
};
use rune::{El, KeyEvent, ScrollSpec, Tx, col, row, text};
use std::rc::Rc;

pub const DIALOG_KEY: &str = "context-inspector-dialog";
pub const CLOSE_KEY: &str = "context-inspector-close";
pub const REFRESH_KEY: &str = "context-inspector-refresh";
pub const CANCEL_KEY: &str = "context-inspector-cancel";
pub const RETRY_KEY: &str = "context-inspector-retry";
pub const BREAKDOWN_INFO_KEY: &str = "context-inspector-breakdown-info";
pub const STEPS_PROMPT_CHART_KEY: &str = "context-inspector-steps-prompt";
pub const STEPS_DELTA_CHART_KEY: &str = "context-inspector-steps-delta";

const MODAL_MAX_WIDTH: f32 = 560.0;
const MODAL_FALLBACK_VIEWPORT_W: f32 = 1400.0;
const MODAL_FALLBACK_VIEWPORT_H: f32 = 900.0;
const MODAL_MIN_HEIGHT: f32 = 240.0;
const NARROW_STACK_BREAKPOINT: f32 = 440.0;

pub struct WindowSummaryView<'a> {
    pub section_title: &'a str,
    pub progress_label: &'a str,
    pub progress_value_text: Option<String>,
    /// `None` when the model's context limit is unknown (`limit == 0`).
    pub ratio: Option<f32>,
    pub rows: Vec<(&'a str, String)>,
}

pub struct BucketRowView {
    pub label: String,
    /// Preserves literal LTR rendering when `label` falls back to an unknown raw bucket ID.
    pub literal_label: bool,
    pub count_label: String,
    pub tokens_label: String,
    pub share: Option<f32>,
    pub share_label: Option<String>,
}

pub struct BreakdownView<'a> {
    pub section_title: &'a str,
    pub estimated_total_chip: String,
    pub info_label: &'a str,
    pub info_tip: &'a str,
    pub info_open: bool,
    pub empty_label: &'a str,
    pub buckets: Vec<BucketRowView>,
}

pub struct CacheCompactionView<'a> {
    pub section_title: &'a str,
    pub compaction_badge: String,
    pub compacted: bool,
    pub rows: Vec<(&'a str, String)>,
}

pub struct StepPointView {
    pub label: String,
    pub prompt: f32,
    pub delta: f32,
}

pub struct StepsView<'a> {
    pub section_title: &'a str,
    pub prompt_series_label: &'a str,
    pub delta_series_label: &'a str,
    pub empty_label: &'a str,
    pub latest_summary: Option<String>,
    pub tail_note: Option<String>,
    pub points: Vec<StepPointView>,
    pub hovered_prompt: Option<usize>,
    pub hovered_delta: Option<usize>,
    pub locale: &'static str,
}

pub enum InspectorBody<'a> {
    Loading {
        message: &'a str,
    },
    Cancelled {
        message: &'a str,
        retry_label: &'a str,
    },
    Unavailable {
        message: &'a str,
    },
    Empty {
        message: &'a str,
    },
    Error {
        message: &'a str,
        retry_label: Option<&'a str>,
    },
    Ready {
        loading_banner: Option<&'a str>,
        error_banner: Option<(&'a str, Option<&'a str>)>,
        window: WindowSummaryView<'a>,
        breakdown: BreakdownView<'a>,
        cache_compaction: CacheCompactionView<'a>,
        steps: StepsView<'a>,
    },
}

pub struct InspectorDialogProps<'a> {
    pub title: &'a str,
    pub close_label: &'a str,
    pub refresh_label: &'a str,
    pub cancel_label: &'a str,
    pub loading: bool,
    pub touch: bool,
    pub viewport: (f32, f32),
    pub focus_return: &'a str,
    pub body: InspectorBody<'a>,
}

pub struct InspectorActions<S: 'static> {
    pub on_close: Box<dyn Fn(&mut S, &mut Tx)>,
    pub on_refresh: Box<dyn Fn(&mut S, &mut Tx)>,
    pub on_cancel: Box<dyn Fn(&mut S, &mut Tx)>,
    pub on_toggle_info: Box<dyn Fn(&mut S)>,
    pub on_hover_prompt: Box<dyn Fn(&mut S, Option<usize>)>,
    pub on_hover_delta: Box<dyn Fn(&mut S, Option<usize>)>,
    pub on_key: Box<dyn Fn(&mut S, &KeyEvent, &mut Tx) -> bool>,
}

fn retry_button<S: 'static>(label: &str, touch: bool, on_retry: Rc<dyn Fn(&mut S, &mut Tx)>) -> El {
    Button::secondary(label)
        .control_size(if touch {
            ControlSize::Large
        } else {
            ControlSize::Small
        })
        .key(RETRY_KEY)
        .on_press_tx(move |s, tx| on_retry(s, tx))
        .build()
}

pub fn dialog<S: 'static>(props: InspectorDialogProps<'_>, actions: InspectorActions<S>) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let width = clamped_modal_width(props.viewport.0, MODAL_MAX_WIDTH, MODAL_FALLBACK_VIEWPORT_W);
    let vh = if props.viewport.1 > 0.0 {
        props.viewport.1
    } else {
        MODAL_FALLBACK_VIEWPORT_H
    };
    let max_h = (vh * 0.85).max(MODAL_MIN_HEIGHT);
    let narrow = props.viewport.0 > 0.0 && props.viewport.0 < NARROW_STACK_BREAKPOINT;

    let on_close: Rc<dyn Fn(&mut S, &mut Tx)> = Rc::from(actions.on_close);
    let on_refresh: Rc<dyn Fn(&mut S, &mut Tx)> = Rc::from(actions.on_refresh);
    let on_cancel: Rc<dyn Fn(&mut S, &mut Tx)> = Rc::from(actions.on_cancel);

    let header_action = if props.loading {
        Button::secondary(props.cancel_label)
            .control_size(if props.touch {
                ControlSize::Large
            } else {
                ControlSize::Small
            })
            .key(CANCEL_KEY)
            .on_press_tx({
                let on_cancel = on_cancel.clone();
                move |s, tx| on_cancel(s, tx)
            })
            .build()
    } else {
        Button::secondary(props.refresh_label)
            .icon(&REFRESH_CW)
            .control_size(if props.touch {
                ControlSize::Large
            } else {
                ControlSize::Small
            })
            .key(REFRESH_KEY)
            .on_press_tx({
                let on_refresh = on_refresh.clone();
                move |s, tx| on_refresh(s, tx)
            })
            .build()
    };

    let close_control = close_button(CloseKind::Window, props.close_label, {
        let on_close = on_close.clone();
        move |s: &mut S, tx: &mut Tx| on_close(s, tx)
    })
    .key(CLOSE_KEY);

    let header = UtilityHeader::new(props.title)
        .surface(HeaderSurface::Chrome)
        .title_role(TextRole::Title)
        .pad_xy(Space::Md, Space::Sm)
        .action(header_action)
        .close_control(close_control)
        .build_for(dark);

    let mut body_children = Vec::new();
    match props.body {
        InspectorBody::Loading { message } => {
            let spinner = LoadingIndicator::spinner()
                .size(LoaderSize::Icon)
                .build_for(dark);
            let status_row = row()
                .key("context-inspector-loading")
                .full_width()
                .center_y()
                .separate(Space::Sm)
                .role("status")
                .child(spinner)
                .child(
                    text(message)
                        .text_role(TextRole::Small)
                        .color(t.color("text-secondary"))
                        .wrap(),
                );
            body_children.push(
                Card::inset()
                    .frame_border(CardBorder::Base)
                    .pad_style(CardPadding::Regular)
                    .child(status_row)
                    .build_for(dark),
            );
        }
        InspectorBody::Cancelled {
            message,
            retry_label,
        } => {
            body_children.push(
                Feedback::callout(FeedbackTone::Neutral, message)
                    .key("context-inspector-cancelled")
                    .role("status")
                    .build_for(dark),
            );
            body_children.push(row().full_width().justify_end().child(retry_button(
                retry_label,
                props.touch,
                on_refresh.clone(),
            )));
        }
        InspectorBody::Unavailable { message } => {
            body_children.push(
                Feedback::callout(FeedbackTone::Info, message)
                    .key("context-inspector-unavailable")
                    .role("status")
                    .build_for(dark),
            );
        }
        InspectorBody::Empty { message } => {
            body_children.push(
                Feedback::callout(FeedbackTone::Neutral, message)
                    .key("context-inspector-empty")
                    .role("status")
                    .build_for(dark),
            );
        }
        InspectorBody::Error {
            message,
            retry_label,
        } => {
            body_children.push(
                Feedback::callout(FeedbackTone::Error, message)
                    .key("context-inspector-error")
                    .role("alert")
                    .build_for(dark),
            );
            if let Some(retry) = retry_label {
                body_children.push(row().full_width().justify_end().child(retry_button(
                    retry,
                    props.touch,
                    on_refresh.clone(),
                )));
            }
        }
        InspectorBody::Ready {
            loading_banner,
            error_banner,
            window,
            breakdown,
            cache_compaction,
            steps,
        } => {
            if let Some(message) = loading_banner {
                let spinner = LoadingIndicator::spinner()
                    .size(LoaderSize::Small)
                    .build_for(dark);
                body_children.push(
                    row()
                        .key("context-inspector-refreshing")
                        .full_width()
                        .center_y()
                        .separate(Space::Xs)
                        .role("status")
                        .child(spinner)
                        .child(
                            text(message)
                                .text_role(TextRole::Small)
                                .color(t.color("text-muted"))
                                .wrap(),
                        ),
                );
            }
            if let Some((message, retry)) = error_banner {
                let mut err_col = col().full_width().separate(Space::Xs).child(
                    Feedback::callout(FeedbackTone::Error, message)
                        .key("context-inspector-error")
                        .role("alert")
                        .build_for(dark),
                );
                if let Some(retry_label) = retry {
                    err_col = err_col.child(row().full_width().justify_end().child(retry_button(
                        retry_label,
                        props.touch,
                        on_refresh.clone(),
                    )));
                }
                body_children.push(err_col);
            }
            body_children.push(render_window_section(window, narrow, dark));
            body_children.push(render_breakdown_section(
                breakdown,
                actions.on_toggle_info,
                dark,
            ));
            body_children.push(render_cache_compaction_section(
                cache_compaction,
                narrow,
                dark,
            ));
            body_children.push(render_steps_section(
                steps,
                actions.on_hover_prompt,
                actions.on_hover_delta,
                narrow,
                dark,
            ));
        }
    }

    let body = col()
        .key("context-inspector-body")
        .full_width()
        .min_h(0.0)
        .shrink()
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .pad(Space::Md)
        .separate(Space::Md)
        .children(body_children)
        .hover_scrollbar();

    let card = WindowFrame::new(props.title)
        .key(DIALOG_KEY)
        .width_px(width)
        .max_height_px(max_h)
        .header(header)
        .child(body)
        .elevation(WindowElevation::Overlay)
        .build_for(dark)
        .on_key(move |s: &mut S, event, tx| (actions.on_key)(s, event, tx));

    CenteredDialog::dialog(DIALOG_KEY, card)
        .click_outside(true)
        .focus_return(props.focus_return)
        .on_close_tx(move |s: &mut S, tx| on_close(s, tx))
        .build_for(dark)
}
