use crate::{
    State,
    backend::Backend,
    content::{PictureSource, Reference},
    platform,
    strings::t,
};
use codenomad_client::{Receiver, Sender, bounded};
use rune::Tx;
use std::sync::Arc;

#[cfg(test)]
mod tests;

#[derive(Default)]
pub struct Reader {
    backend: Option<Backend>,
    pending: Option<Box<Request>>,
    generation: u64,
    active_save: Option<(u64, Box<DownloadSource>)>,
    pub saving: bool,
    pub write: Option<Receiver<bool>>,
    pub error: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum DownloadSource {
    Reference(Reference),
    Picture {
        file_id: String,
        source: PictureSource,
        mime: String,
    },
    ToolFile {
        tool_key: String,
        epochs: Vec<(u64, u64)>,
        index: usize,
        mime: String,
        source: PictureSource,
    },
}

impl DownloadSource {
    fn needs_backend(&self) -> bool {
        match self {
            Self::Reference(_) => true,
            Self::Picture { source, .. } => {
                matches!(
                    source,
                    PictureSource::Attachment(_) | PictureSource::Deferred(_)
                )
            }
            Self::ToolFile { .. } => false,
        }
    }
}

struct Request {
    _cancel: Sender<()>,
    result: Receiver<crate::history::Result<Arc<Vec<u8>>>>,
    name: String,
    source: DownloadSource,
}

impl Reader {
    pub fn bind(&mut self, backend: Backend) {
        let generation = self.generation.wrapping_add(1);
        *self = Self {
            backend: Some(backend),
            generation,
            ..Self::default()
        };
    }
    pub fn cancel(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.pending = None;
        self.active_save = None;
        self.saving = false;
        self.write = None;
        self.error = false;
    }
    pub fn offline(&mut self) {
        if self
            .pending
            .as_ref()
            .is_some_and(|request| request.source.needs_backend())
        {
            self.pending = None;
        }
    }
    fn begin_save(&mut self, source: DownloadSource) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        let token = self.generation;
        self.saving = true;
        self.active_save = Some((token, Box::new(source)));
        token
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn confirm_save_dialog(s: &mut State, token: u64) -> bool {
        let Some((active, source)) = s.attachments.active_save.as_ref() else {
            return false;
        };
        if *active != token {
            return false;
        }
        if !contains(s, source) {
            s.attachments.active_save = None;
            s.attachments.saving = false;
            return false;
        }
        true
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn dismiss_save_dialog(s: &mut State, token: u64, error: bool) {
        if s.attachments
            .active_save
            .as_ref()
            .is_some_and(|(active, _)| *active == token)
        {
            s.attachments.active_save = None;
            s.attachments.saving = false;
            s.attachments.error = error;
        }
    }
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn finish_immediate_save(&mut self, error: bool) {
        self.active_save = None;
        self.saving = false;
        self.error = error;
    }
    fn available_for(&self, source: &DownloadSource) -> bool {
        platform::attachment_export_available()
            && (!source.needs_backend() || self.backend.is_some())
            && self.pending.is_none()
            && !self.saving
    }
    fn request_source(s: &mut State, source: DownloadSource, name: &str) {
        if !contains(s, &source) {
            return;
        }
        let reader = &mut s.attachments;
        if !reader.available_for(&source) {
            return;
        }
        let backend = if source.needs_backend() {
            let Some(backend) = reader.backend.clone() else {
                return;
            };
            Some(backend)
        } else {
            None
        };
        let (cancel, cancelled) = bounded(1);
        let (out, result) = bounded(1);
        let wake = s.wake.clone();
        let reads = s.reads.clone();
        let task_source = source.clone();
        reader.error = false;
        reader.pending = Some(Box::new(Request {
            _cancel: cancel,
            result,
            name: name.into(),
            source,
        }));
        platform::spawn(async move {
            let Some(_slot) = reads.preview(&cancelled).await else {
                return;
            };
            let Some(answer) = (match &task_source {
                DownloadSource::Reference(reference) => {
                    let Some(backend) = backend.as_ref() else {
                        return;
                    };
                    platform::reads::cancellable(&cancelled, backend.attachment_bytes(reference))
                        .await
                }
                DownloadSource::Picture { source, mime, .. } => {
                    platform::reads::cancellable(&cancelled, source.bytes(backend.as_ref(), mime))
                        .await
                }
                DownloadSource::ToolFile { source, .. } => {
                    platform::reads::cancellable(&cancelled, source.download()).await
                }
            }) else {
                return;
            };
            if out.send(answer).await.is_ok() {
                wake();
            }
        });
    }
}

fn download_source(file: &crate::content::File) -> Option<DownloadSource> {
    if let Some(reference) = &file.reference {
        return Some(DownloadSource::Reference(reference.clone()));
    }
    let source = file.picture.as_ref()?;
    if matches!(source, PictureSource::Unavailable) {
        return None;
    }
    Some(DownloadSource::Picture {
        file_id: file.id.clone(),
        source: source.clone(),
        mime: file.mime.clone(),
    })
}

pub(super) fn contains_file_picture(
    rows: &[crate::history::Row],
    file_id: &str,
    mime: &str,
    source: &PictureSource,
) -> bool {
    rows.iter().any(|row| {
        row.parts.iter().any(|part| {
            matches!(part, crate::content::Part::File(file)
                if file.id == file_id
                    && file.mime == mime
                    && file.picture.as_ref() == Some(source))
        })
    })
}

fn contains(s: &State, target: &DownloadSource) -> bool {
    let rows = super::anchors::visible_rows(s);
    match target {
        DownloadSource::Reference(reference) => rows.iter().any(|row| {
            row.id == reference.message
                && row.parts.iter().any(|part| {
                    matches!(part, crate::content::Part::File(file)
                        if file.reference.as_ref() == Some(reference))
                })
        }),
        DownloadSource::Picture {
            file_id,
            source,
            mime,
        } => contains_file_picture(rows, file_id, mime, source),
        DownloadSource::ToolFile {
            tool_key,
            epochs,
            index,
            mime,
            source,
        } => super::media::tool_file_owner(s, tool_key, *index, mime, source)
            .is_some_and(|owner| owner.epochs == *epochs),
    }
}

pub fn poll(s: &mut State, tx: &mut Tx) -> bool {
    if let Some(ok) = s
        .attachments
        .write
        .as_ref()
        .and_then(|receiver| receiver.try_recv().ok())
    {
        s.attachments.active_save = None;
        s.attachments.saving = false;
        s.attachments.write = None;
        s.attachments.error = !ok;
        return true;
    }
    if s.attachments.write.is_none()
        && let Some((_, source)) = s.attachments.active_save.as_ref()
        && !contains(s, source)
    {
        s.attachments.cancel();
        return true;
    }
    let Some(request) = s.attachments.pending.as_ref() else {
        return false;
    };
    if !contains(s, &request.source) {
        s.attachments.cancel();
        return true;
    }
    let Ok(result) = request.result.try_recv() else {
        return false;
    };
    let Some(request) = s.attachments.pending.take() else {
        return false;
    };
    match result {
        Ok(bytes) => {
            let token = s.attachments.begin_save(request.source);
            export_attachment(s, tx, token, &request.name, bytes);
        }
        Err(_) => s.attachments.error = true,
    }
    true
}

fn export_attachment(s: &mut State, tx: &mut Tx, token: u64, name: &str, bytes: Arc<Vec<u8>>) {
    let name = name
        .rsplit(['/', '\\'])
        .next()
        .filter(|name| !matches!(*name, "" | "." | ".."))
        .unwrap_or_else(|| t("messageItem.attachment.defaultName"));
    #[cfg(not(target_arch = "wasm32"))]
    {
        let scope = s.input_scope.clone();
        tx.pick_save_file(
            rune::file_dialog::FileDialogOptions {
                file_name: Some(name.into()),
                ..Default::default()
            },
            move |s: &mut State, result, _| {
                if !s.current_scope(&scope) {
                    return;
                }
                match result {
                    Ok(Some(file)) => {
                        if !Reader::confirm_save_dialog(s, token) {
                            return;
                        }
                        s.attachments.write =
                            Some(platform::write_picked_file(file, bytes, s.wake.clone()));
                    }
                    Ok(None) => Reader::dismiss_save_dialog(s, token, false),
                    Err(_) => Reader::dismiss_save_dialog(s, token, true),
                }
            },
        );
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (tx, token);
        s.attachments
            .finish_immediate_save(platform::download_file(name, bytes.as_slice()).is_err());
    }
}

pub fn download_label(name: &str) -> String {
    rune_theme_codenomad::catalogue::format(
        crate::strings::locale(),
        "messageItem.attachment.downloadAriaLabel",
        &[("name", name)],
    )
}

pub fn error(s: &State) -> Option<rune::El> {
    s.attachments.error.then(|| {
        rune_theme_codenomad::feedback::inline_error(t("rune.open_error")).key("attachment-error")
    })
}

pub fn skill_chip(skill: &crate::content::Skill) -> rune::El {
    rune_theme_codenomad::attachment::chip(&skill.name, None, None)
        .key(skill.id.clone())
        .description_static(t("promptInput.skills.title"))
}

pub fn file_chip(s: &State, file: &crate::content::File) -> rune::El {
    file_chip_inner(s, file, true, None)
}

pub fn file_chip_static(s: &State, file: &crate::content::File) -> rune::El {
    file_chip_inner(s, file, false, None)
}

pub(super) fn queued_file_chip(
    s: &State,
    prompt_id: &str,
    file: &crate::content::File,
) -> rune::El {
    file_chip_inner(s, file, false, Some(prompt_id))
}

pub(super) fn tool_file(
    s: &State,
    tool_key: &str,
    index: usize,
    file: &crate::content::Picture,
) -> rune::El {
    let name = file
        .name
        .as_deref()
        .unwrap_or_else(|| t("messageItem.attachment.defaultName"));
    let button = (platform::attachment_export_available()
        && matches!(
            file.source,
            PictureSource::Inline(_) | PictureSource::Http(_)
        ))
    .then(|| {
        let epochs = if tool_key.contains("-task-steps-child:") {
            super::media::tool_file_owner(s, tool_key, index, &file.mime, &file.source)
                .map(|owner| owner.epochs)
        } else {
            Some(Vec::new())
        };
        let unavailable = epochs.is_none();
        let source = DownloadSource::ToolFile {
            tool_key: tool_key.to_owned(),
            epochs: epochs.unwrap_or_default(),
            index,
            mime: file.mime.clone(),
            source: file.source.clone(),
        };
        let label = download_label(name);
        let name = name.to_owned();
        rune_theme_codenomad::attachment::download_icon_button(
            format!("download-{tool_key}-file-{index}"),
            &label,
            unavailable || !s.attachments.available_for(&source),
            crate::screen::action(&s.input_scope, move |s| {
                Reader::request_source(s, source.clone(), &name)
            }),
        )
    });
    rune_theme_codenomad::attachment::tool_file(name, &file.mime, button)
        .key(format!("{tool_key}-file-{index}"))
}

fn file_chip_inner(
    s: &State,
    file: &crate::content::File,
    downloadable: bool,
    queued_prompt: Option<&str>,
) -> rune::El {
    use rune_theme_codenomad::{attachment, workspace_tree::icons};
    let icon = if file.mime.starts_with("image/") {
        &icons::IMAGE
    } else {
        &icons::FILE
    };
    let name = file
        .name
        .as_deref()
        .unwrap_or_else(|| t("messageItem.attachment.defaultName"));
    let button = download_source(file)
        .filter(|_| downloadable && platform::attachment_export_available())
        .map(|source| {
            let label = download_label(name);
            let name = name.to_owned();
            let disabled = !s.attachments.available_for(&source);
            attachment::download_icon_button(
                format!("download-{}", file.id),
                &label,
                disabled,
                crate::screen::action(&s.input_scope, move |s| {
                    Reader::request_source(s, source.clone(), &name)
                }),
            )
        });
    if let Some(picture) = &file.picture
        && (downloadable
            || (file.reference.is_none()
                && !matches!(
                    picture,
                    crate::content::PictureSource::Attachment(_)
                        | crate::content::PictureSource::Deferred(_)
                )))
    {
        rune::row()
            .key(file.id.clone())
            .child(super::media::attachment_chip(
                s,
                format!("{}-image", file.id),
                &file.id,
                queued_prompt,
                picture,
                name,
                &file.mime,
                button,
            ))
    } else {
        attachment::file_chip(name, Some(icon), button).key(file.id.clone())
    }
}
