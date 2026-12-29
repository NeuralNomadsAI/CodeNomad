//! Files of a thread's reply field: pasted, dropped or picked, under the composer's limits. They
//! stay with their thread like its text draft, and with a sent reply until it is delivered.

use super::View;
use crate::{
    State,
    composer::{
        device, device_picker,
        draft::{Attachment, Draft, MAX_FILE, MAX_FILES, MAX_TOTAL},
        view::device_chip,
    },
    platform::{
        self,
        device_picker::{Error, Offer},
    },
    screen,
    strings::{locale, t},
};
use codenomad_client::{Receiver, TryRecvError, bounded, direct, prompt};
use rune::{El, Tx};
use rune_theme_codenomad::{
    attachment, composer as theme_composer,
    shell::direct as theme,
    window_control::{CloseKind, close_button},
};
use std::{collections::HashMap, rc::Rc, sync::Arc};

type Read = Receiver<Vec<(String, String, Result<Arc<[u8]>, Error>)>>;

#[derive(Default)]
pub(super) struct Files {
    /// By thread: what its field holds.
    fields: HashMap<String, Draft>,
    /// By client message ID: the thread and files of a sent reply, for its retry.
    sent: HashMap<String, (String, Vec<Attachment>)>,
    /// The files being read, with the thread they are for.
    reading: Vec<(String, Read)>,
    /// Why a file of a thread was refused.
    notice: Option<(String, String)>,
    #[cfg(target_arch = "wasm32")]
    choice: Option<(String, platform::device_picker::Choice)>,
}

impl Files {
    pub(super) fn restore_fields(&mut self, kept: HashMap<String, Draft>) {
        self.fields.extend(kept);
    }

    pub(super) fn take_fields(&mut self) -> HashMap<String, Draft> {
        let mut fields = std::mem::take(&mut self.fields);
        fields.retain(|_, draft| !draft.attachments.is_empty());
        fields
    }

    pub(super) fn field(&self, thread: &str) -> &[Attachment] {
        self.fields
            .get(thread)
            .map(|draft| draft.attachments.as_slice())
            .unwrap_or_default()
    }

    pub(super) fn sent(&self, client_message_id: &str) -> &[Attachment] {
        self.sent
            .get(client_message_id)
            .map(|(_, files)| files.as_slice())
            .unwrap_or_default()
    }

    pub(super) fn is_reading(&self, thread: &str) -> bool {
        self.reading.iter().any(|(id, _)| id == thread)
    }

    pub(super) fn notice(&self, thread: &str) -> Option<&str> {
        self.notice
            .as_ref()
            .filter(|(id, _)| id == thread)
            .map(|(_, notice)| notice.as_str())
    }

    pub(super) fn record_sent(&mut self, thread: &str, id: &str, files: &[Attachment]) {
        self.notice = None;
        if !files.is_empty() {
            self.sent
                .insert(id.to_owned(), (thread.to_owned(), files.to_vec()));
        }
    }

    /// Takes a recorded reply's files out of its field. Those added since stay, even a same file.
    pub(super) fn clear_sent(&mut self, thread: &str, client_message_id: &str) {
        let Some(field) = self.fields.get_mut(thread) else {
            return;
        };
        let Some((_, sent)) = self.sent.get(client_message_id) else {
            return;
        };
        field
            .attachments
            .retain(|part| !sent.iter().any(|sent| same_bytes(part, sent)));
    }

    /// Keeps the sent files of `thread` that something can still retry.
    pub(super) fn retain_sent(&mut self, thread: &str, retryable: impl Fn(&str) -> bool) {
        self.sent
            .retain(|id, (owner, _)| owner != thread || retryable(id));
    }

    pub(super) fn forget_sent(&mut self, client_message_id: &str) {
        self.sent.remove(client_message_id);
    }

    pub(super) fn retain_threads(&mut self, keep: impl Fn(&str) -> bool) {
        self.fields.retain(|thread, _| keep(thread));
        self.sent.retain(|_, (thread, _)| keep(thread));
        self.reading.retain(|(thread, _)| keep(thread));
        self.notice.take_if(|(thread, _)| !keep(thread));
        #[cfg(target_arch = "wasm32")]
        self.choice.take_if(|(thread, _)| !keep(thread));
    }

    fn remove(&mut self, thread: &str, index: usize, expected: &Attachment) {
        if let Some(field) = self.fields.get_mut(thread)
            && field.attachments.get(index) == Some(expected)
        {
            field.attachments.remove(index);
        }
    }

    /// Puts the files read so far in their fields.
    fn take_read(&mut self) -> bool {
        let Self {
            fields,
            reading,
            notice,
            ..
        } = self;
        let mut changed = false;
        reading.retain(|(thread, read)| {
            let result = read.try_recv();
            if matches!(result, Err(TryRecvError::Empty)) {
                return true;
            }
            changed = true;
            for (name, mime, bytes) in result.into_iter().flatten() {
                let refused = match bytes {
                    Ok(bytes) => {
                        let file = Attachment::Device {
                            name: name.clone(),
                            mime,
                            bytes,
                            token: None,
                        };
                        let field = fields.entry(thread.clone()).or_default();
                        (!field.attach(file)).then_some(Error::Limit)
                    }
                    Err(error) => Some(error),
                };
                if let Some(error) = refused {
                    *notice = Some((thread.clone(), device::notice(&name, error)));
                }
            }
            false
        });
        changed
    }
}

fn same_bytes(a: &Attachment, b: &Attachment) -> bool {
    matches!(
        (a, b),
        (Attachment::Device { bytes: a, .. }, Attachment::Device { bytes: b, .. })
            if Arc::ptr_eq(a, b)
    )
}

/// The request's form of a field's file.
pub(super) fn prompt_file(part: &Attachment) -> Option<prompt::File> {
    let Attachment::Device {
        name, mime, bytes, ..
    } = part
    else {
        return None;
    };
    Some(prompt::File {
        uri: prompt::inline_uri(mime, bytes),
        name: Some(name.clone()),
        ..prompt::File::default()
    })
}

/// Whether the server takes files in a reply.
pub(super) fn supported(s: &State) -> bool {
    super::bound_active_backend(s)
        .is_some_and(|backend| backend.client.supports(direct::ATTACHMENTS_CAPABILITY))
}

fn open_thread_id(s: &State) -> Option<String> {
    match &s.shell.direct.view {
        View::Thread(id) => Some(id.clone()),
        View::Inbox => None,
    }
}

/// Reads `offers` for the field of `thread`.
pub(super) fn add(s: &mut State, thread: &str, offers: impl IntoIterator<Item = Offer>) {
    let offers: Vec<_> = offers.into_iter().take(MAX_FILES + 1).collect();
    if offers.is_empty() {
        return;
    }
    let files = &mut s.shell.direct.files;
    files.notice = None;
    let mut total = files
        .fields
        .get(thread)
        .map_or(0, |draft| draft.inline_usage().1);
    let (out, input) = bounded(1);
    files.reading.push((thread.to_owned(), input));
    let wake = s.wake.clone();
    platform::spawn(async move {
        let mut read = Vec::new();
        for offer in offers {
            let limit = MAX_TOTAL.saturating_sub(total);
            let bytes = platform::device_picker::read(&offer.source, limit, MAX_FILE).await;
            total += bytes.as_ref().map_or(0, |bytes| bytes.len());
            read.push((offer.name, offer.mime, bytes));
        }
        if out.send(read).await.is_ok() {
            wake();
        }
    });
}

/// Attaches a paste's files or image to the open thread; `false` leaves its text to the field.
pub(super) fn paste(s: &mut State, content: &rune::clipboard::ClipboardContent) -> bool {
    let Some(thread) = open_thread_id(s) else {
        return false;
    };
    match device_picker::pasted(content) {
        None => return false,
        Some(Ok(offers)) => add(s, &thread, offers),
        Some(Err(error)) => {
            let notice = device::notice(device_picker::PASTED_IMAGE, error);
            s.shell.direct.files.notice = Some((thread, notice));
        }
    }
    true
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn drop_paths(s: &mut State, paths: &[std::path::PathBuf]) {
    if let Some(thread) = open_thread_id(s) {
        add(s, &thread, device_picker::path_offers(paths));
    }
}

#[cfg(target_arch = "wasm32")]
pub(super) fn drop_handles(s: &mut State, files: &[rune::file_dialog::FileHandle]) {
    if let Some(thread) = open_thread_id(s) {
        let files = files.iter().map(|file| file.js_file());
        add(s, &thread, platform::device_picker::handle_offers(files));
    }
}

/// Opens the device's file picker for the open thread.
fn choose(s: &mut State, tx: &mut Tx) {
    if super::bound_active_backend(s).is_none() {
        return;
    }
    let Some(thread) = open_thread_id(s) else {
        return;
    };
    #[cfg(not(target_arch = "wasm32"))]
    {
        // The dialog can outlive the server it was opened for.
        let generation = s.shell.direct.generation;
        tx.pick_files(
            rune::file_dialog::FileDialogOptions {
                title: t("promptInput.attachFiles.ariaLabel").into(),
                ..Default::default()
            },
            move |s: &mut State, result, _| {
                if s.shell.direct.generation != generation {
                    return;
                }
                match result {
                    Ok(Some(files)) => add(
                        s,
                        &thread,
                        files
                            .into_iter()
                            .map(platform::device_picker::document_offer),
                    ),
                    Ok(None) => {}
                    Err(_) => {
                        let notice = t("promptInput.attachFiles.errorTitle").into();
                        s.shell.direct.files.notice = Some((thread.clone(), notice));
                    }
                }
            },
        );
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = tx;
        let scope = s.input_scope.clone();
        match platform::device_picker::Choice::open(s.wake.clone(), scope, MAX_FILES) {
            Some(choice) => s.shell.direct.files.choice = Some((thread, choice)),
            None => {
                let notice = t("promptInput.attachFiles.errorTitle").into();
                s.shell.direct.files.notice = Some((thread, notice));
            }
        }
    }
}

pub(super) fn poll(s: &mut State) -> bool {
    #[cfg(target_arch = "wasm32")]
    if let Some((thread, choice)) = &s.shell.direct.files.choice {
        let result = choice.result.try_recv();
        if !matches!(result, Err(TryRecvError::Empty)) {
            let thread = thread.clone();
            s.shell.direct.files.choice = None;
            add(s, &thread, result.unwrap_or_default());
            return true;
        }
    }
    s.shell.direct.files.take_read()
}

pub(super) fn button(s: &State, thread: &str, scope: &Rc<()>) -> El {
    let reading = s.shell.direct.files.is_reading(thread);
    let label = t(if reading {
        "promptInput.attachFiles.reading"
    } else {
        "promptInput.attachFiles.title"
    });
    theme::attach_button(label, reading, screen::action_tx(scope, choose))
}

/// The composer's chips of the field's files.
pub(super) fn chips(s: &State, thread: &str, scope: &Rc<()>) -> Option<El> {
    let field = s.shell.direct.files.field(thread);
    if field.is_empty() {
        return None;
    }
    let chips = field.iter().enumerate().filter_map(|(index, part)| {
        let Attachment::Device {
            name, mime, bytes, ..
        } = part
        else {
            return None;
        };
        let (label, glyph) = device_chip(locale(), name, mime, bytes.len());
        let (thread, captured) = (thread.to_owned(), part.clone());
        let remove = close_button(
            CloseKind::Dismiss,
            t("sessionView.attachments.removeAriaLabel"),
            screen::action_tx(scope, move |s: &mut State, tx| {
                s.shell.direct.files.remove(&thread, index, &captured);
                if !s.shell.touch() && tx.focus_visible() {
                    tx.focus(theme::REPLY_INPUT_KEY, true);
                }
            }),
        )
        .key(format!("direct-remove-{index}"));
        Some(
            attachment::chip(&label, Some(glyph), Some(remove))
                .key(format!("direct-attachment-{index}")),
        )
    });
    let bar = theme_composer::attachments_bar()
        .key("direct-attachments")
        .children(chips);
    Some(theme_composer::attachments_section(bar).key("direct-attachments-section"))
}
