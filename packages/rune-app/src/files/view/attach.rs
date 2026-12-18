use crate::{State, strings::t};
use rune_theme_codenomad::layout;

pub(crate) fn attach_path_to_composer(
    s: &mut State,
    directory: &str,
    path: &str,
    folder: bool,
    tx: &mut rune::Tx,
) {
    if s.screen.is_launcher() {
        return;
    }
    let trimmed = path.trim_start_matches("./").trim_end_matches('/');
    let normalized = if trimmed.is_empty() || trimmed == "." {
        "./".to_owned()
    } else {
        format!("./{trimmed}")
    };
    let plain_text = s.composer.shell_mode || !s.composer.picker.attachments_supported();
    let attached = if plain_text {
        false
    } else {
        let dir_seps = if directory.starts_with('/') {
            &['/'][..]
        } else {
            &['/', '\\'][..]
        };
        let base = directory.trim_end_matches(dir_seps);
        let absolute = if trimmed.is_empty() || trimmed == "." {
            format!("{base}/")
        } else {
            format!("{base}/{trimmed}")
        };
        let attachment = match codenomad_client::server_file_uri(&absolute) {
            Ok(uri) => {
                let label = trimmed.rsplit('/').next().unwrap_or(trimmed);
                crate::composer::draft::Attachment::Project {
                    name: if folder {
                        format!("{label}/")
                    } else {
                        label.to_owned()
                    },
                    path: normalized.clone(),
                    uri,
                    directory: folder,
                }
            }
            Err(_) => crate::composer::draft::Attachment::Path(normalized.clone()),
        };
        use crate::composer::draft::Attachment::Project;
        let attachments = &s.composer.draft.attachments;
        let already = attachments
            .iter()
            .any(|existing| match (existing, &attachment) {
                (Project { uri: a, .. }, Project { uri: b, .. }) => a == b,
                _ => existing == &attachment,
            });
        if already {
            true
        } else {
            let previous = (s.draft.clone(), s.composer.draft.clone());
            if s.composer.draft.attach_for(&s.draft, attachment) {
                if !crate::workspace::attachment_draft_admissible(s) {
                    s.draft = previous.0;
                    s.composer.draft = previous.1;
                    layout::announce_polite(tx, t("promptInput.attachFiles.errorTitle"));
                    false
                } else {
                    true
                }
            } else {
                layout::announce_polite(tx, t("promptInput.attachFiles.errorTitle"));
                false
            }
        }
    };
    let cursor = s.draft.range().0.min(s.draft.text.len());
    let needs_space = s
        .draft
        .text
        .get(..cursor)
        .and_then(|before| before.chars().last())
        .is_some_and(|ch| !ch.is_whitespace());
    let prefix = if needs_space { " " } else { "" };
    let token = if attached {
        if folder && trimmed != "." && !trimmed.is_empty() {
            format!("{prefix}@{trimmed}/ ")
        } else {
            format!("{prefix}@{normalized} ")
        }
    } else if folder && trimmed != "." && !trimmed.is_empty() {
        format!("{prefix}{normalized}/ ")
    } else {
        format!("{prefix}{normalized} ")
    };
    s.draft.insert(&token);
    crate::workspace::draft_changed(s, tx);
    tx.focus("composer", false);
}
