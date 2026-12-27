use super::document_action_tx;
use crate::{
    State,
    files::{Ui, document::Format, presentation::Kind},
    screen,
    strings::t,
};
use rune::El;
use rune_theme_codenomad::{Space, document_reader as theme, layout::Layout};

fn document_owner(s: &State) -> impl Fn(&State) -> bool + Clone + 'static {
    let input_scope = s.input_scope.clone();
    let document = s
        .files
        .as_ref()
        .map(|ui| (ui.document.scope(), ui.document.revision(), ui.detached));
    move |s| {
        s.current_scope(&input_scope)
            && s.files.as_ref().is_some_and(|ui| {
                !ui.stopped
                    && !ui.presentation.source
                    && document == Some((ui.document.scope(), ui.document.revision(), ui.detached))
                    && ui.reader.target().is_some()
            })
    }
}

pub(super) fn document_link(s: &State) -> impl Fn(&mut State, &str, &mut rune::Tx) + 'static {
    let current = document_owner(s);
    move |s, url, tx| {
        if current(s)
            && let Some(external) = crate::links::external_click(s, tx)
        {
            super::super::links::open(s, url, external, tx);
        }
    }
}

pub(super) fn rendered_viewport(
    s: &State,
    ui: &Ui,
    format: Format,
    text: &str,
    scope: u64,
    view_width: Option<f32>,
) -> El {
    theme::rendered_viewport(if format == Format::Mermaid {
        const BODY: &str = "file-mermaid-preview";
        theme::mermaid_frame(
            theme::mermaid(text, BODY)
                .map(|diagram| diagram.label(t("markdown.mermaid.diagram")))
                .unwrap_or_else(|reason| {
                    let message = matches!(reason, theme::MermaidFallback::Failed)
                        .then(|| t("markdown.mermaid.failed"));
                    theme::mermaid_fallback(message, text)
                }),
        )
        .key(BODY)
    } else {
        let unwrapped = ui.presentation.unwrapped_blocks.clone();
        let input_scope = s.input_scope.clone();
        let revision = ui.document.revision();
        let pictures = ui.pictures.shown.clone();
        rune::col()
            .full_width()
            .pad(Space::Lg)
            .child(theme::markdown(
                text,
                view_width,
                t("markdown.mermaid.diagram"),
                t("rune.details"),
                ui.presentation.details.clone(),
                document_link(s),
                crate::links::context(
                    crate::strings::locale(),
                    document_owner(s),
                    super::super::links::kind,
                    super::super::links::open,
                ),
                move |index, _| !unwrapped.contains(&index),
                move |section, code| code_controls(&input_scope, scope, revision, section, code),
                move |source| pictures.get(source).cloned(),
            ))
    })
    .key("file-rendered-scroll")
    .on_layout_tx({
        let arm = document_action_tx(s, |ui, tx| {
            if !ui.presentation.source {
                ui.document.restore_source_scroll();
                if ui
                    .presentation
                    .rendered_scroll
                    .restore("file-rendered-scroll", tx)
                {
                    return;
                }
            }
            tx.live_only();
        });
        move |s, _, tx| arm(s, tx)
    })
    .on_scroll_offset({
        let bookmark = ui.presentation.rendered_scroll.clone();
        move |scroll| bookmark.observe(scroll.offset[1])
    })
    .on_key(|_: &mut State, key, tx| {
        if matches!(&key.key, rune::Key::Text(text) if text == " ")
            && !key.mods.alt
            && !key.mods.ctrl
            && !key.mods.cmd
            && !key.mods.logo
        {
            tx.scroll_page("file-rendered-scroll", if key.mods.shift { -1 } else { 1 });
            return true;
        }
        false
    })
    .hover_scrollbar()
}

fn code_controls(
    input_scope: &std::rc::Rc<()>,
    scope: u64,
    revision: u64,
    section: usize,
    code: &theme::CodeFrame<'_>,
) -> El {
    let index = code.index;
    let node_key = if section == 0 {
        index.to_string()
    } else {
        format!("{section}-{index}")
    };
    let wrap = theme::code_wrap(
        t(if code.wrapped {
            "markdown.codeBlock.wrap.disable"
        } else {
            "markdown.codeBlock.wrap.enable"
        }),
        code.wrapped,
        screen::action_tx(input_scope, move |s, _| {
            if let Some(ui) = current_markdown(s, scope, revision) {
                let overrides = &mut ui.presentation.unwrapped_blocks;
                if !overrides.remove(&(section, index)) {
                    overrides.insert((section, index));
                }
            }
        }),
    )
    .key(format!("file-code-wrap-{node_key}"));
    let text = code.source.to_owned();
    let copy = theme::code_copy(
        t("markdown.codeBlock.copy.label"),
        screen::action_tx(input_scope, move |s, tx| {
            if current_markdown(s, scope, revision).is_some() {
                crate::clipboard_epoch::note_clipboard_write();
                tx.copy(text.clone());
            }
        }),
    )
    .key(format!("file-code-copy-{node_key}"));
    theme::code_header(code.language.unwrap_or_default(), wrap, copy)
}

fn current_markdown(s: &mut State, scope: u64, revision: u64) -> Option<&mut Ui> {
    s.files.as_mut().filter(|ui| {
        !ui.stopped
            && !ui.presentation.source
            && ui.presentation.kind == Some(Kind::Text(Format::Markdown))
            && ui.document.scope() == scope
            && ui.document.revision() == revision
    })
}
