use super::{ViewKind, active_session_id, bridge::Element, conflict_for_active, is_occluded};
use crate::{State as App, screen, strings::t};
use rune::{El, Key, Mods, Tx, edit::TextEdit};
use rune_theme_codenomad::{
    Space, form_controls,
    layout::{self, Layout},
    web_preview as theme,
};
use std::rc::Rc;

const INPUT: &str = "preview-comment-input";
pub(super) const BUTTON: &str = "web-preview-comment";

#[derive(Default)]
pub(super) struct State {
    scope: Option<Rc<()>>,
    pending: Option<(String, Element)>,
    draft: TextEdit,
    #[cfg(target_arch = "wasm32")]
    document: Option<String>,
}

pub(super) fn enabled(s: &App) -> bool {
    s.preview
        .comment
        .scope
        .as_ref()
        .is_some_and(|scope| s.current_scope(scope))
}

pub(super) fn is_open(s: &App) -> bool {
    #[cfg(target_arch = "wasm32")]
    if s.preview.comment.document != s.preview.platform.document() {
        return false;
    }
    enabled(s)
        && s.preview.active_sidecar.is_none()
        && s.preview
            .comment
            .pending
            .as_ref()
            .is_some_and(|(session, target)| {
                active_session_id(s).as_ref() == Some(session)
                    && super::is_showing_for_active_session(s)
                    && s.preview.is_target(ViewKind::WebPreview, session)
                    && conflict_for_active(s).is_none()
                    && current_page(s, session, &target.path)
            })
}

fn current_page(s: &App, session: &str, path: &str) -> bool {
    s.preview.sessions.get(session).is_some_and(|entry| {
        entry.error.is_none()
            && !entry.loading
            && super::bridge::path_url(&entry.target_url, path)
                .is_some_and(|url| url.as_str() == entry.target_url)
    })
}

pub(super) fn is_composing(s: &App) -> bool {
    s.preview.comment.draft.is_composing()
}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub(super) fn navigated(s: &mut App, session: &str) {
    if s.preview
        .comment
        .pending
        .as_ref()
        .is_some_and(|(current, _)| current == session)
    {
        s.preview.comment.pending = None;
    }
}

pub(super) fn toggle(s: &mut App, tx: &mut Tx) {
    let enable = !enabled(s);
    if enable {
        s.preview.viewport_picker_scope = None;
    }
    s.preview.comment = State {
        scope: enable.then(|| s.input_scope.clone()),
        ..Default::default()
    };
    super::sync(s);
    if enabled(s) {
        tx.wake_after(std::time::Duration::from_millis(1));
    }
    tx.instant();
}

pub(super) fn select(s: &mut App, session: &str, target: Element, tx: &mut Tx) -> bool {
    if !enabled(s)
        || is_open(s)
        || is_occluded(s)
        || super::viewport_picker_open(s)
        || s.composer.shell_mode
        || s.preview.viewport_bounds.is_none()
        || !current_page(s, session, &target.path)
    {
        return false;
    }
    s.preview.comment.pending = Some((session.to_owned(), target));
    #[cfg(target_arch = "wasm32")]
    {
        s.preview.comment.document = s.preview.platform.document();
    }
    s.preview.comment.draft = TextEdit::new("");
    tx.focus_when_shown("preview-comment-input/input", true);
    true
}

#[cfg(target_arch = "wasm32")]
pub(super) fn poll_frame(s: &mut App, tx: &mut Tx) -> bool {
    use super::{
        PreviewHost,
        bridge::{Message, accepts_session},
    };
    let active = active_session_id(s);
    let Some((ViewKind::WebPreview, id)) = s.preview.platform.active_key().cloned() else {
        return false;
    };
    if s.preview.active_sidecar.is_some()
        || !accepts_session(
            &id,
            active.as_deref(),
            super::is_showing_for_active_session(s),
            conflict_for_active(s).is_some(),
        )
    {
        return false;
    }
    let events = s.preview.platform.poll_bridge();
    let mut changed = false;
    let mut selection = None;
    for event in events {
        match event {
            Message::Location(path, key, action) => {
                if let Some(entry) = s.preview.sessions.get_mut(&id)
                    && let Some(updated) = entry.record_frame_location(&path, key, action)
                {
                    s.preview.platform.record_location(&entry.resolved_url);
                    if updated {
                        s.preview.note_history_changed(&id);
                    }
                    changed |= updated;
                }
            }
            Message::Select(target) => selection = Some(target),
        }
    }
    if s.preview.comment.pending.is_some() && !is_open(s) {
        s.preview.comment.pending = None;
        changed = true;
    }
    if let Some(target) = selection {
        changed |= select(s, &id, target, tx);
    }
    changed
}

fn cancel(s: &mut App, tx: &mut Tx) {
    s.preview.comment.pending = None;
    super::sync(s);
    tx.focus_when_shown(BUTTON, tx.focus_visible());
}

fn inline_code(value: &str) -> String {
    let value = value.replace(|c: char| c.is_control(), " ");
    let fence = "`".repeat(1 + value.split(|c| c != '`').map(str::len).max().unwrap_or(0));
    format!("{fence} {value} {fence}")
}

fn confirm(s: &mut App, tx: &mut Tx) {
    let text = s.preview.comment.draft.text.trim();
    if text.is_empty() || !is_open(s) || s.composer.shell_mode || s.composer_editing_locked() {
        return;
    }
    let Some((session, target)) = &s.preview.comment.pending else {
        return;
    };
    if active_session_id(s).as_ref() != Some(session)
        || !super::is_showing_for_active_session(s)
        || !s.preview.is_target(ViewKind::WebPreview, session)
        || conflict_for_active(s).is_some()
    {
        return;
    }
    let mut describe = target.tag.clone();
    if let Some(role) = &target.role {
        describe.push_str(&format!(" role=\"{role}\""));
    }
    if let Some(label) = &target.label {
        describe.push_str(&format!(" \"{label}\""));
    }
    let mut markdown = format!(
        "\n\n> {}\n> {}\n> {}",
        t("sessionPreview.comment.title"),
        inline_code(&target.path),
        inline_code(&describe)
    );
    if let Some(selector) = &target.selector {
        markdown.push_str(&format!("\n> {}", inline_code(selector)));
    }
    markdown.push_str(&format!("\n\n{text}\n\n"));
    s.preview.comment = State::default();
    super::show_chat(s, tx);
    s.draft.set_caret(s.draft.text.len());
    s.draft.insert(&markdown);
    let draft_changed = s.preview.hooks.draft_changed;
    draft_changed(s, tx);
    tx.focus_when_shown("composer", tx.focus_visible());
    tx.instant();
}

pub(crate) fn overlay(s: &App, layer: &mut Vec<El>) {
    if !is_open(s) || is_occluded(s) || !super::is_showing_for_active_session(s) {
        return;
    }
    let Some((_, target)) = &s.preview.comment.pending else {
        return;
    };
    let mut primary = target.tag.clone();
    if let Some(label) = &target.label {
        primary.push_str(&format!(" \"{label}\""));
    } else if let Some(role) = &target.role {
        primary.push_str(&format!(" role=\"{role}\""));
    }
    let target_summary = theme::comment_target_summary(&primary, target.selector.as_deref());
    let scope = s.input_scope.clone();
    let edit_scope = scope.clone();
    let input = form_controls::build_text_input(
        layout::hinted_field(&s.preview.comment.draft, t("sessionPreview.comment.prompt"))
            .label(t("sessionPreview.comment.label"))
            .on_edit(move |s: &mut App| {
                if s.current_scope(&edit_scope) && is_open(s) {
                    &mut s.preview.comment.draft
                } else {
                    &mut s.rejected_edit
                }
            })
            .on_key({
                let confirm = screen::action_tx(&scope, confirm);
                move |s: &mut App, event, tx| {
                    if event.key == Key::Enter
                        && event.mods == Mods::default()
                        && !tx.key_repeat()
                        && !s.preview.comment.draft.is_composing()
                    {
                        confirm(s, tx);
                        return true;
                    }
                    false
                }
            }),
    )
    .key(INPUT);
    let body = rune::col()
        .full_width()
        .pad(Space::Md)
        .separate(Space::Sm)
        .child(target_summary)
        .child(input)
        .child(rune_theme_codenomad::button::confirm_footer(
            layout::button_tx(
                t("sessionPreview.comment.cancel"),
                false,
                screen::action_tx(&scope, cancel),
            )
            .key("preview-comment-cancel"),
            layout::primary_button_tx(
                t("sessionPreview.comment.add"),
                s.preview.comment.draft.text.trim().is_empty()
                    || s.composer.shell_mode
                    || s.composer_editing_locked(),
                screen::action_tx(&scope, confirm),
            )
            .key("preview-comment-add"),
        ));
    layer.push(theme::comment_dialog(
        "preview-comment",
        t("sessionPreview.comment.title"),
        t("sessionPreview.comment.cancel"),
        BUTTON,
        body,
        screen::action_tx(&scope, cancel),
    ));
}

#[cfg(all(
    test,
    any(target_os = "windows", target_os = "macos", target_os = "linux")
))]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    #[test]
    fn a_confirmed_element_comment_appends_to_the_owned_draft() {
        let mut s = crate::init();
        s.screen = crate::Screen::Chat { launcher: None };
        let url = "http://localhost:3000/page";
        let session = "direct-session";
        s.preview.sessions.insert(
            session.into(),
            super::super::SessionPreview::new(url.into(), false),
        );
        s.preview.shown.insert(("direct".into(), session.into()));
        s.preview.platform.ensure(
            None,
            (ViewKind::WebPreview, session.into()),
            url,
            false,
            None,
            Default::default(),
            s.wake.clone(),
        );
        s.preview.viewport_bounds = Some([0.0, 0.0, 400.0, 300.0]);
        s.preview.comment.scope = Some(s.input_scope.clone());
        s.draft = TextEdit::new("Keep this draft");
        let mut rt = Runtime::new(s, |_, _| rune::el(), (400.0, 300.0), Env::new(true, 1.0));
        rt.update(|s, tx| {
            let target = |path: &str| Element {
                path: path.into(),
                tag: "button".into(),
                label: Some("Save".into()),
                role: None,
                selector: Some("button#save".into()),
            };
            assert!(!select(s, session, target("/old-page"), tx));
            assert!(select(s, session, target("/page"), tx));
            assert_eq!(s.draft.text, "Keep this draft");
            s.preview
                .comment
                .draft
                .replace_text("Use the primary color");
            crate::strings::with_locale("en", || confirm(s, tx));
            assert!(s.draft.text.starts_with("Keep this draft"));
            assert!(s.draft.text.contains("button#save"));
            assert!(s.draft.text.contains("Use the primary color"));
            assert!(!super::super::is_showing_for_active_session(s));
        });
    }

    #[test]
    fn comment_dialog_shows_targeted_element_and_restores_focus_on_escape() {
        let mut s = crate::init();
        s.screen = crate::Screen::Chat { launcher: None };
        let url = "http://localhost:3000/page";
        let session = "direct-session";
        s.preview.sessions.insert(
            session.into(),
            super::super::SessionPreview::new(url.into(), false),
        );
        s.preview.shown.insert(("direct".into(), session.into()));
        s.preview.platform.ensure(
            None,
            (ViewKind::WebPreview, session.into()),
            url,
            false,
            None,
            Default::default(),
            s.wake.clone(),
        );
        s.preview.viewport_bounds = Some([0.0, 0.0, 400.0, 300.0]);
        s.preview.comment.scope = Some(s.input_scope.clone());
        let mut rt = Runtime::new(
            s,
            |s, cx| {
                layout::render(cx, |_| {
                    crate::strings::with_locale("en", || {
                        let mut layers = Vec::new();
                        overlay(s, &mut layers);
                        let trigger = theme::comment_button(
                            t("sessionPreview.comment.mode"),
                            enabled(s),
                            false,
                            toggle,
                        );
                        layout::with_overlays(rune::col().child(trigger), layers)
                    })
                })
            },
            (600.0, 420.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        rt.update(|s, tx| {
            let target = Element {
                path: "/page".into(),
                tag: "button".into(),
                label: Some("Save".into()),
                role: None,
                selector: Some("button#save".into()),
            };
            assert!(select(s, session, target, tx));
        });
        rt.frame(0.01);
        rt.frame(0.02);
        let elements = rt.elements();
        assert!(
            elements.iter().any(|el| {
                el.key.as_deref() == Some("preview-comment-target-primary")
                    && el.text.as_deref() == Some("button \"Save\"")
            }),
            "comment dialog must show targeted element tag and label"
        );
        assert!(
            elements.iter().any(|el| {
                el.key.as_deref() == Some("preview-comment-target-selector")
                    && el.text.as_deref() == Some("button#save")
            }),
            "comment dialog must show targeted element selector"
        );
        rt.key(rune::KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(0.03);
        rt.frame(0.04);
        assert!(!is_open(&rt.state), "Escape must close the comment dialog");
        assert_eq!(
            rt.presented_focus_key(),
            Some(BUTTON),
            "Escape dismissal must restore focus to web-preview-comment"
        );
    }
}
