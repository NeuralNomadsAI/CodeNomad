//! Direct channel cards, thread rows, filter bar, reply composer, and empty/status states.
use super::{BADGE_HEIGHT, REPLY_SEND_KEY};
use crate::{
    Length, Space, TextRole,
    button::{Button, ButtonSurface},
    chip::{Chip, ChipTone},
    composer,
    icon_button::{IconButton, IconButtonProfile},
    interruption::SessionLayout,
    layout::{self, Layout},
    live_voice::{CallStatus, status_line},
    shell::icons as shell_icons,
    timeline::icons as timeline_icons,
    tokens,
};
use rune::{El, TextStyle, Tx, col, icon, row, text};
use std::rc::Rc;

/// A prompt taller than this scrolls.
const PROMPT_MAX_HEIGHT: f32 = 160.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Filter {
    #[default]
    All,
    NeedsReply,
}

impl Filter {
    pub const ALL: [Self; 2] = [Self::All, Self::NeedsReply];

    pub const fn key_suffix(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::NeedsReply => "needs-reply",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeliveryTone {
    Failed,
}

pub fn filter_bar<S: 'static>(
    group_label: &str,
    active: Filter,
    labels: [(Filter, &str); 2],
    call: Option<El>,
    select: impl Fn(&mut S, Filter, &mut Tx) + Clone + 'static,
) -> El {
    let bar = crate::segmented::filter_bar(
        "direct-filter-bar",
        "direct-filter-",
        group_label,
        active,
        labels,
        Filter::key_suffix,
        false,
        select,
    );
    match call {
        Some(call) => bar.child(rune::el().grow(1.0)).child(call),
        None => bar,
    }
}

pub struct ThreadRow<'a> {
    pub id: &'a str,
    pub title: &'a str,
    pub label: Option<&'a str>,
    pub preview: &'a str,
    pub time: &'a str,
    pub unread_count: u32,
    pub needs_reply: bool,
    pub needs_reply_label: &'a str,
    pub unread_aria: Option<String>,
}

pub fn thread_row<S: 'static>(
    item: ThreadRow<'_>,
    on_open: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let xxs = t.space(Space::Xxs).px();
    let xs = t.space(Space::Xs).px();
    let sm = t.space(Space::Sm).px();
    let md = t.space(Space::Md).px();
    let focus_w = t.metric("windowIconFocus", "outlineWidth").px();
    let focus_o = t.metric("windowIconFocus", "outlineOffset").px();

    let mut top = row().full_width().center_y().gap(xs).min_w(0.0);
    top = top.child(
        text(item.title)
            .font(t.with_weight(t.text(TextRole::Body), "font-weight-medium"))
            .color(t.color("text-primary"))
            .truncate()
            .grow(1.0)
            .min_w(0.0),
    );
    if let Some(lbl) = item.label {
        top = top.child(
            Chip::new(lbl)
                .tone(ChipTone::Neutral)
                .padding(xs, 0.0)
                .font(TextStyle::new(10.0, t.number("font-weight-medium").px()).lh(10.0))
                .build()
                .h(BADGE_HEIGHT)
                .justify_center(),
        );
    }
    if item.needs_reply {
        top = top.child(
            Chip::new(item.needs_reply_label)
                .tone(ChipTone::AccentSolid)
                .padding(xs, 0.0)
                .font(TextStyle::new(10.0, t.number("font-weight-medium").px()).lh(10.0))
                .build()
                .h(BADGE_HEIGHT)
                .justify_center(),
        );
    }
    if item.unread_count > 0 {
        let count_text = if item.unread_count > 9 {
            "9+".into()
        } else {
            item.unread_count.to_string()
        };
        let mut badge = Chip::new(count_text)
            .tone(ChipTone::AccentSoft)
            .padding(xs, 0.0)
            .font(TextStyle::new(10.0, t.number("font-weight-medium").px()).lh(10.0));
        if let Some(aria) = item.unread_aria {
            badge = badge.a11y_label(aria).hide_inner_text();
        }
        top = top.child(
            badge
                .build()
                .min_w(BADGE_HEIGHT)
                .h(BADGE_HEIGHT)
                .justify_center(),
        );
    }

    let bottom = row()
        .full_width()
        .center_y()
        .gap(sm)
        .min_w(0.0)
        .child(
            text(item.preview)
                .font(t.text_tight(TextRole::Small))
                .color(t.color("text-secondary"))
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        )
        .child(
            text(item.time)
                .font(t.text_tight(TextRole::Small))
                .color(t.color("text-muted")),
        );

    let open_act = Rc::new(on_open);
    let open_press = open_act.clone();
    col()
        .key(format!("direct-thread-row-{}", item.id))
        .full_width()
        .px(md)
        .py(sm)
        .gap(xxs)
        .fill(t.color("surface-canvas"))
        .hover(t.color("surface-interactive-hover"))
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-divider"))
        .focus_ring(focus_w, focus_o, t.color("focus-ring-color"))
        .role("button")
        .cursor(rune::Cursor::Pointer)
        .focusable(true)
        // Named from its content: a label would hide the badges, preview and time.
        .on_press(move |s: &mut S, tx: &mut rune::Tx| open_press(s, tx))
        .on_key(crate::primitives::enter_or_space_action(open_act))
        .child(top)
        .child(bottom)
}

pub struct ChoiceAction<S> {
    pub id: String,
    pub label: String,
    pub disabled: bool,
    pub invoke: Box<dyn Fn(&mut S, &mut Tx)>,
}

pub struct MessageCard<'a, S> {
    pub id: &'a str,
    pub from_user: bool,
    pub author: &'a str,
    pub kind_badge: Option<&'a str>,
    pub source_badge: Option<String>,
    /// The text, or the form still waiting for an answer.
    pub body: El,
    pub copy: Option<El>,
    pub time: &'a str,
    pub delivery: Option<(DeliveryTone, &'a str)>,
    pub retry_label: Option<&'a str>,
    pub retry_disabled: bool,
    pub on_retry: Option<Box<dyn Fn(&mut S, &mut Tx)>>,
    pub choices: Vec<ChoiceAction<S>>,
}

pub fn message_card<S: 'static>(card: MessageCard<'_, S>) -> El {
    let t = tokens(layout::dark());
    let xxs = t.space(Space::Xxs).px();
    let xs = t.space(Space::Xs).px();
    let sm = t.space(Space::Sm).px();
    let md = t.space(Space::Md).px();
    let (glyph, bg, accent) = if card.from_user {
        (
            &timeline_icons::USER,
            crate::palettes::mix_oklab_color(
                t.color("message-user-bg"),
                0.5,
                t.color("surface-canvas"),
            ),
            t.color("message-user-border"),
        )
    } else {
        (
            &timeline_icons::BOT,
            t.color("surface-canvas"),
            t.color("message-assistant-border"),
        )
    };
    let author_icon = icon(glyph, t.length(Length::Icon).px())
        .key(format!("direct-msg-author-{}", card.id))
        .color(accent)
        .role("img")
        .label(card.author);

    let mut meta = row()
        .full_width()
        .center_y()
        .gap(xs)
        .wrap()
        .child(author_icon);
    if let Some(kind) = card.kind_badge {
        meta = meta.child(
            Chip::new(kind)
                .tone(ChipTone::AccentSoft)
                .padding(xs, 0.0)
                .font(TextStyle::new(10.0, t.number("font-weight-medium").px()).lh(10.0))
                .build()
                .h(BADGE_HEIGHT)
                .justify_center(),
        );
    }
    if let Some(src) = card.source_badge {
        meta = meta.child(
            Chip::new(src)
                .tone(ChipTone::Neutral)
                .padding(xs, 0.0)
                .font(TextStyle::new(10.0, t.number("font-weight-medium").px()).lh(10.0))
                .build()
                .h(BADGE_HEIGHT)
                .justify_center(),
        );
    }
    if let Some((tone, label)) = card.delivery {
        let chip_tone = match tone {
            DeliveryTone::Failed => ChipTone::Danger,
        };
        meta = meta.child(
            Chip::new(label)
                .key(format!("direct-delivery-{}", card.id))
                .tone(chip_tone)
                .padding(xs, 0.0)
                .font(TextStyle::new(10.0, t.number("font-weight-medium").px()).lh(10.0))
                .build()
                .h(BADGE_HEIGHT)
                .justify_center(),
        );
    }
    meta = meta.child(
        text(card.time)
            .font(t.text_tight(TextRole::Small))
            .color(t.color("text-muted")),
    );
    if let Some(copy) = card.copy {
        meta = meta.child(rune::el().grow(1.0)).child(copy);
    }

    let mut inner = col()
        .key(format!("direct-msg-{}", card.id))
        .full_width()
        .px(md)
        .py(sm)
        .gap(xs)
        .fill(bg)
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-divider"))
        .child(meta)
        .child(card.body);

    if !card.choices.is_empty() {
        let mut choices_row = row().full_width().gap(xs).wrap().pt(xxs);
        for choice in card.choices {
            let key = format!("direct-choice-{}-{}", card.id, choice.id);
            let invoke = choice.invoke;
            let btn = Button::secondary(&choice.label)
                .key(key)
                .control_size(rune_kit::ControlSize::Small)
                .surface(ButtonSurface::Outline)
                .disabled(choice.disabled)
                .on_press_tx(move |s: &mut S, tx| invoke(s, tx))
                .build();
            choices_row = choices_row.child(btn);
        }
        inner = inner.child(choices_row);
    }

    if let (Some(label), Some(on_retry)) = (card.retry_label, card.on_retry) {
        let retry_btn = Button::secondary(label)
            .key(format!("direct-retry-{}", card.id))
            .control_size(rune_kit::ControlSize::Small)
            .surface(ButtonSurface::Outline)
            .disabled(card.retry_disabled)
            .on_press_tx(move |s: &mut S, tx| on_retry(s, tx))
            .build();
        inner = inner.child(row().pt(xxs).child(retry_btn));
    }

    inner
}

/// Fields, error and buttons of a question answered inside its card.
pub fn question_form(fields: El, error: Option<El>, actions: El) -> El {
    let gap = tokens(layout::dark()).space(Space::Sm).px();
    let mut form = col().full_width().gap(gap).child(fields);
    if let Some(error) = error {
        form = form.child(error);
    }
    form.child(actions)
}

/// Turns the thread's microphone on and off.
pub fn talk_button<S: 'static>(
    label: &str,
    on: bool,
    invoke: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    IconButton::toggle(&composer::icons::MIC, label, on)
        .profile(IconButtonProfile::Compact)
        .key("direct-talk")
        .help(label)
        .on_press_tx(invoke)
        .build()
}

/// Picks files for the reply.
pub fn attach_button<S: 'static>(
    label: &str,
    disabled: bool,
    invoke: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    IconButton::action(&composer::icons::PAPERCLIP, label)
        .profile(IconButtonProfile::Compact)
        .key("direct-attach")
        .help(label)
        .disabled(disabled)
        .on_press_tx(invoke)
        .build()
}

/// The prompt fills the footer edge to edge, its buttons beside its last line.
#[allow(clippy::too_many_arguments)]
pub fn reply_footer<S: 'static>(
    editor: El,
    label: &str,
    focused: bool,
    send_label: &str,
    send_disabled: bool,
    error: Option<&str>,
    on_send: impl Fn(&mut S, &mut Tx) + 'static,
    files: Option<El>,
    attach: Option<El>,
    talk: Option<El>,
    status: Option<CallStatus<'_>>,
) -> El {
    let t = tokens(layout::dark());
    let xs = t.space(Space::Xs).px();
    let md = t.space(Space::Md).px();
    let height = t.length(if layout::touch_controls() {
        Length::TouchTarget
    } else {
        Length::Control
    });

    let send_btn = IconButton::action(&shell_icons::FORWARD, send_label)
        .profile(IconButtonProfile::Compact)
        .key(REPLY_SEND_KEY)
        .help(send_label)
        .mirror_in_rtl(true)
        .disabled(send_disabled)
        .activate_on_space(true)
        .on_press_tx(on_send)
        .build();

    let mut actions = row().h(height.px()).center_y().gap(xs).pr(xs);
    actions = actions.children(attach).children(talk);
    let bounds = SessionLayout {
        composer_min: height.px(),
        composer_max: PROMPT_MAX_HEIGHT,
        ..SessionLayout::default()
    };
    let field = layout::composer_field_with_status(
        editor,
        bounds,
        focused,
        |_, _| {},
        None,
        None,
        false,
        None,
    );
    let prompt = row()
        .full_width()
        .items_end()
        .child(col().grow(1.0).shrink().min_w(0.0).child(field))
        .child(actions.child(send_btn));

    let mut box_el = composer::container_base(label).key("direct-reply-footer");
    if let Some(status) = status {
        let line = status_line("direct-talk-status", &status);
        box_el = box_el.child(col().full_width().px(md).pt(xs).child(line));
    }
    if let Some(err) = error {
        box_el = box_el.child(
            text(err)
                .key("direct-reply-error")
                .role("alert")
                .font(t.text_tight(TextRole::Small))
                .color(t.color("status-error"))
                .wrap_anywhere()
                .px(md)
                .pt(xs),
        );
    }
    box_el.children(files).child(prompt)
}

pub fn status_state<S: 'static>(
    key: &str,
    message: &str,
    retry: Option<(&str, Box<dyn Fn(&mut S, &mut Tx)>)>,
) -> El {
    let t = tokens(layout::dark());
    let sm = t.space(Space::Sm).px();
    let lg = t.space(Space::Lg).px();

    let mut container = col()
        .key(key)
        .full_width()
        .px(lg)
        .py(lg)
        .gap(sm)
        .center()
        .child(
            text(message)
                .font(t.text(TextRole::Body))
                .color(t.color("text-muted"))
                .wrap_anywhere(),
        );
    if let Some((label, invoke)) = retry {
        container = container.child(
            Button::secondary(label)
                .key("direct-reload-retry")
                .control_size(rune_kit::ControlSize::Small)
                .surface(ButtonSurface::Outline)
                .on_press_tx(move |s: &mut S, tx| invoke(s, tx))
                .build(),
        );
    }
    container
}
