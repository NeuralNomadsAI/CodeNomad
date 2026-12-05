use super::{Display, document};
use crate::{
    Message, State, screen,
    settings::{self, TranscriptRow},
    strings::t,
};
use rune::{El, col, text};
use rune_theme_codenomad::{Space, TextRole, layout::Layout};

// Same context key as history-4. Its rail attaches to this card, not its body.
pub(super) fn view(s: &State, message: &Message) -> Option<El> {
    let mut row = col().key(message.id.clone()).full_width();
    let key = format!("context-{}", message.id);
    let system = message.role == "system";
    let heading = match message.role.as_str() {
        "system" => t("messageBlock.system.label"),
        "compaction" => t("messageTimeline.segment.compaction.label"),
        _ => return None,
    };
    let mode = settings::transcript_mode(s, TranscriptRow::System);
    if !super::super::anchors::context_visible(s, &message.role) {
        return Some(col().key(message.id.clone()));
    }
    let search = s
        .transcript_display
        .search_highlight
        .as_ref()
        .filter(|hit| hit.message == message.id);
    let expanded =
        !system || search.is_some() || s.transcript_display.expanded(&key, mode == "expanded");
    let card = if system {
        let toggle = key.clone();
        let description = message.parts.iter().find_map(|part| match part {
            crate::content::Part::System(ctx) if !ctx.description.trim().is_empty() => {
                Some(ctx.description.trim())
            }
            _ => None,
        });
        let body = (expanded && !message.body.is_empty()).then(|| {
            let content = format!("{key}-content");
            document::window(
                s,
                content,
                &[&message.body],
                document::PROSE_LIMIT,
                |shown, _| {
                    crate::chat::reading::inner_scroller(
                        rune_theme_codenomad::markdown::tool_pane(
                            rune_theme_codenomad::transcript::system_text(
                                rune_theme_codenomad::timeline::search::ink(
                                    text(shown),
                                    shown,
                                    search.map(|hit| {
                                        hit.query(Some((codenomad_client::search::Kind::Text, 0)))
                                    }),
                                )
                                .full_width()
                                .wrap_anywhere()
                                .content_direction()
                                .selectable(true),
                            ),
                            true,
                        ),
                        false,
                    )
                },
            )
        });
        rune_theme_codenomad::transcript::system_card(
            key.clone(),
            heading,
            description,
            expanded,
            screen::action(&s.input_scope, move |s| {
                Display::set_expanded(s, &toggle, !expanded);
            }),
            body,
        )
    } else {
        col()
            .key(key.clone())
            .full_width()
            .pad(Space::Sm)
            .inset_surface()
            .child(text(heading).text_role(TextRole::Label))
            .children((expanded && !message.body.is_empty()).then(|| {
                let content = format!("{key}-content");
                document::prose(s, &message.id, content, &message.body, false)
            }))
    };
    let marker = crate::timeline::demanded(s)
        .then(|| {
            super::super::anchors::blocks(message, 0, false)
                .into_iter()
                .next()
        })
        .flatten()
        .map(|block| block.marker);
    let card = super::super::reading::passage(
        s,
        card,
        &message.id,
        key,
        system.then_some(TranscriptRow::System),
        marker,
    );
    row = row.child(card);
    Some(row)
}
