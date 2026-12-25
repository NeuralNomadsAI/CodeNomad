//! The images of sent files: the bytes the app still holds, else those OpenCode stored, shown by
//! the transcript's picture cache and viewer.
use super::active_backend;
use crate::{
    State,
    backend::Backend,
    chat::{Pictures, standalone},
    composer::draft::Attachment,
    content::{Picture, PictureSource},
    platform,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use codenomad_client::{
    Receiver, Sender, bounded,
    content::is_image,
    direct::{DeliveryStatus, DirectMessage, MessageFile},
    files::images::transcript_raster,
};
use rune::El;
use rune_theme_codenomad::attachment;
use std::{collections::HashMap, rc::Rc};

/// Encoded bytes kept for thumbnails; decoded pictures are bounded by their cache.
const RETAINED: usize = 48 << 20;

#[derive(Default)]
pub(super) struct Images {
    pub(super) pictures: Pictures,
    /// By OpenCode message ID.
    messages: HashMap<String, Message>,
}

struct Message {
    thread: String,
    /// By file index; empty when nothing could be read.
    files: Vec<Picture>,
    read: Option<(Sender<()>, Receiver<Vec<Picture>>)>,
}

impl Images {
    /// Keeps the images of a sent reply, which OpenCode may still queue.
    pub(super) fn hold(&mut self, thread: &str, message: &str, sent: &[Attachment]) {
        if self.messages.contains_key(message) {
            return;
        }
        let files = sent.iter().map(|file| {
            let Attachment::Device {
                name, mime, bytes, ..
            } = file
            else {
                return None;
            };
            let mut picture = Picture {
                name: Some(name.clone()),
                mime: mime.clone(),
                source: PictureSource::Unavailable,
            };
            if picture.is_image() {
                // OpenCode may re-encode what is too large to show here: read its copy later.
                if !transcript_raster(bytes) {
                    return None;
                }
                picture.source = PictureSource::Inline(STANDARD.encode(bytes).into());
            }
            Some(picture)
        });
        if let Some(files) = files.collect() {
            self.keep(message.to_owned(), thread.to_owned(), files);
        }
    }

    /// Over the bound, other threads' images go first.
    fn keep(&mut self, message: String, thread: String, mut files: Vec<Picture>) {
        let size = |files: &[Picture]| -> usize {
            files.iter().map(|file| file.source.retained_bytes()).sum()
        };
        let total = |all: &HashMap<String, Message>, added: &[Picture]| {
            size(added) + all.values().map(|other| size(&other.files)).sum::<usize>()
        };
        self.messages.remove(&message);
        if total(&self.messages, &files) > RETAINED {
            self.messages.retain(|_, other| other.thread == thread);
            if total(&self.messages, &files) > RETAINED {
                files.clear();
            }
        }
        self.messages.insert(
            message,
            Message {
                thread,
                files,
                read: None,
            },
        );
    }

    /// File `index` of `message`, when it is the picture sent under `name`.
    pub(super) fn picture(&self, message: &str, index: usize, name: &str) -> Option<&Picture> {
        let picture = self.messages.get(message)?.files.get(index)?;
        // The server trims the names it keeps.
        (picture.source != PictureSource::Unavailable
            && picture.name.as_deref().map(str::trim) == Some(name))
        .then_some(picture)
    }

    /// Opening a thread closes the viewer and lets what could not be read be read again.
    pub(super) fn reopen(&mut self) {
        self.pictures.dismiss_overlays();
        self.messages
            .retain(|_, message| !message.files.is_empty() || message.read.is_some());
    }

    pub(super) fn retain_threads(&mut self, keep: impl Fn(&str) -> bool) {
        self.messages.retain(|_, message| keep(&message.thread));
    }

    /// Reads of the former connection are dropped, so what is on screen is read again.
    pub(super) fn drop_flights(&mut self) {
        self.messages.retain(|_, message| message.read.is_none());
    }

    pub(super) fn clear(&mut self) {
        self.pictures.clear();
        self.messages.clear();
    }
}

fn pictures(s: &mut State) -> &mut Pictures {
    &mut s.shell.direct.images.pictures
}

/// A sent file in its message's card: its image when the bytes are at hand, else its name and type.
pub(super) fn file(
    s: &State,
    msg: &DirectMessage,
    index: usize,
    file: &MessageFile,
    scope: &Rc<()>,
) -> El {
    let key = format!("direct-file-{}-{index}", msg.id);
    let row = attachment::tool_file(&file.name, &file.mime, None);
    let Some(delivery) = msg.delivery.as_ref().filter(|_| is_image(&file.mime)) else {
        return row.key(key);
    };
    let images = &s.shell.direct.images;
    let message = &delivery.opencode_message_id;
    if let Some(picture) = images.picture(message, index, &file.name) {
        return standalone::thumbnail(
            s,
            &images.pictures,
            pictures,
            &key,
            picture,
            &file.name,
            row,
        );
    }
    if delivery.status != DeliveryStatus::Delivered || images.messages.contains_key(message) {
        return row.key(key);
    }
    let (thread, message, scope) = (msg.thread_id.clone(), message.clone(), scope.clone());
    // A key of its own: an element already on screen is not told again that it is.
    row.key(format!("{key}-unread"))
        .on_visible(move |s: &mut State, visible, tx| {
            if visible && s.current_scope(&scope) {
                read(s, &thread, &message);
            }
            tx.live_only();
        })
}

/// The thread's session through the open project that serves its directory.
fn session(s: &State, thread: &str) -> Option<Backend> {
    let target = &s.shell.direct.details.get(thread)?.target;
    let host = active_backend(s)?;
    let mut backend = crate::workspace::directory_backend(s, &host, &target.directory)?;
    backend.session.clone_from(&target.session_id);
    backend.session_directory = Some(target.directory.clone());
    Some(backend)
}

/// Reads a delivered message, once. Without its project, the card keeps its file row.
fn read(s: &mut State, thread: &str, message: &str) {
    if s.shell.direct.images.messages.contains_key(message) {
        return;
    }
    let Some(backend) = session(s, thread) else {
        return;
    };
    let (cancel, cancelled) = bounded(1);
    let (out, result) = bounded(1);
    let (reads, wake, id) = (s.reads.clone(), s.wake.clone(), message.to_owned());
    platform::spawn(async move {
        let Some(_slot) = reads.background(&cancelled).await else {
            return;
        };
        let Some(files) =
            platform::reads::cancellable(&cancelled, backend.message_pictures(&id)).await
        else {
            return;
        };
        if out.send(files.unwrap_or_default()).await.is_ok() {
            wake();
        }
    });
    s.shell.direct.images.messages.insert(
        message.to_owned(),
        Message {
            thread: thread.to_owned(),
            files: Vec::new(),
            read: Some((cancel, result)),
        },
    );
}

pub(super) fn poll(s: &mut State) -> bool {
    let images = &mut s.shell.direct.images;
    let done: Vec<_> = images
        .messages
        .iter()
        .filter_map(|(id, message)| {
            let files = message.read.as_ref()?.1.try_recv().ok()?;
            Some((id.clone(), message.thread.clone(), files))
        })
        .collect();
    let changed = !done.is_empty();
    for (id, thread, files) in done {
        images.keep(id, thread, files);
    }
    images.pictures.poll(&s.reads, &s.wake) | changed
}

/// The viewer of the image opened from a card.
pub(super) fn viewer(s: &State, reduced_motion: bool) -> Option<El> {
    standalone::viewer(s, &s.shell.direct.images.pictures, pictures, reduced_motion)
}

pub(crate) fn poll_zoom(s: &mut State, now: f64, tx: &mut rune::Tx) -> bool {
    pictures(s).poll_zoom(now, tx)
}
