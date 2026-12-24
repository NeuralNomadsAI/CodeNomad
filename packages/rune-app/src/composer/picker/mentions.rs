use super::{
    Item,
    line_range::{self, LineRange},
    lookup::{Lookup, Read, Reply},
    matching, replace,
};
use crate::{
    backend::Backend,
    composer::draft::{Attachment, Draft},
    platform::reads::Reads,
};
use codenomad_client::{files::EntryKind, prompt_catalogue::ProjectMatch};
use rune::{Waker, edit::TextEdit};
use std::ops::Range;

#[derive(PartialEq, Eq)]
pub(super) enum Mode {
    Text,
    Path,
    Attachment,
}

pub(super) enum Chosen {
    Closed,
    Completed { prefix_len: usize },
}

#[derive(Default)]
pub(super) struct Mentions {
    pub(super) directory: Option<String>,
    pub(super) media: Vec<Item>,
    media_fingerprint: (usize, u64),
    pub(super) catalog: Vec<Item>,
    pub(super) files: Vec<Item>,
    pub(super) catalog_read: Option<Read>,
    catalog_loaded: bool,
    catalog_dirty: bool,
    pub(super) file_read: Option<Read>,
    last_file_query: Option<String>,
    in_flight_file_query: Option<String>,
    catalog_error: bool,
    file_error: bool,
}

impl Mentions {
    pub(super) fn reset(&mut self) {
        self.media.clear();
        self.media_fingerprint = (0, 0);
        self.files.clear();
        self.catalog_read = None;
        self.catalog_dirty = false;
        self.file_read = None;
        self.last_file_query = None;
        self.in_flight_file_query = None;
        self.catalog_error = false;
        self.file_error = false;
    }

    pub(super) fn sync_media(&mut self, draft: &Draft) -> bool {
        let fingerprint = crate::composer::draft_media::fingerprint(&draft.attachments);
        if fingerprint == self.media_fingerprint {
            return false;
        }
        self.media_fingerprint = fingerprint;
        self.media = crate::composer::draft_media::collect(&draft.attachments)
            .into_iter()
            .map(Item::Media)
            .collect();
        true
    }

    pub(super) fn invalidate_catalog(&mut self) {
        self.catalog_loaded = false;
        if self.catalog_read.is_some() {
            self.catalog_dirty = true;
        }
    }

    pub(super) fn reuse_checkout(&mut self, previous: Self) {
        self.directory = previous.directory;
        self.catalog = previous.catalog;
        self.catalog_loaded = previous.catalog_loaded;
    }

    pub(super) fn listed_agents(
        &self,
    ) -> Option<(&str, Vec<codenomad_client::prompt_catalogue::Named>)> {
        let directory = self.directory.as_deref().filter(|_| self.catalog_loaded)?;
        let agents = self.catalog.iter().filter_map(|item| match item {
            Item::Agent(agent) => Some(agent.clone()),
            _ => None,
        });
        Some((directory, agents.collect()))
    }

    pub(super) fn loading(&self) -> bool {
        self.catalog_read.is_some() || self.file_read.is_some()
    }

    pub(super) fn error(&self) -> bool {
        self.catalog_error || self.file_error
    }

    pub(super) fn search(
        &mut self,
        backend: Option<&Backend>,
        text: &str,
        opening: bool,
        reads: &Reads,
        wake: &Waker,
    ) {
        if opening || backend.is_none() {
            self.files.clear();
            self.last_file_query = None;
            self.in_flight_file_query = None;
        }
        let Some(backend) = backend else {
            self.file_read = None;
            self.file_error = false;
            return;
        };
        if opening && (!self.catalog_loaded || self.catalog_error) {
            self.catalogue_changed(Some(backend), reads, wake);
        }
        let query = line_range::parse(text).search_query();
        if !opening {
            if self.file_read.is_some() && self.in_flight_file_query.as_deref() == Some(query) {
                return;
            }
            if !self.file_error && self.last_file_query.as_deref() == Some(query) {
                self.file_read = None;
                self.in_flight_file_query = None;
                return;
            }
        }
        self.file_read = None;
        self.file_error = false;
        self.in_flight_file_query = Some(query.to_owned());
        self.file_read = Some(Read::start(
            backend,
            self.directory
                .clone()
                .or_else(|| backend.session_directory.clone()),
            Lookup::Files(query.into()),
            reads,
            wake,
        ));
    }

    pub(super) fn catalogue_changed(
        &mut self,
        backend: Option<&Backend>,
        reads: &Reads,
        wake: &Waker,
    ) {
        self.catalog_loaded = false;
        if self.catalog_read.is_some() {
            self.catalog_dirty = true;
        } else if let Some(backend) = backend {
            self.catalog_read = Some(Read::start(backend, None, Lookup::Mentions, reads, wake));
        }
    }

    pub(super) fn poll(&mut self, backend: Option<&Backend>, reads: &Reads, wake: &Waker) -> bool {
        let catalogue = Read::take(&mut self.catalog_read);
        let files = Read::take(&mut self.file_read);
        let changed = catalogue.is_some() || files.is_some();
        if let Some(reply) = catalogue {
            if std::mem::take(&mut self.catalog_dirty) {
                self.catalogue_changed(backend, reads, wake);
            } else {
                self.observe(&reply);
                self.catalog_error = reply.error;
                if !reply.error {
                    self.catalog = reply.items;
                    self.catalog_loaded = true;
                } else if self.catalog.is_empty() {
                    self.catalog = reply.items;
                }
            }
        }
        if let Some(reply) = files {
            let query = self.in_flight_file_query.take();
            self.observe(&reply);
            self.file_error = reply.error;
            self.files = reply.items;
            self.last_file_query = (!reply.error).then_some(query).flatten();
        }
        changed
    }

    fn observe(&mut self, reply: &Reply) {
        if !reply.directory.is_empty() {
            self.directory = Some(reply.directory.clone());
        }
    }

    pub(super) fn entries(&self, text: &str, out: &mut Vec<Item>) {
        let root = matches!(text.trim(), "." | "./");
        if !root && !self.media.is_empty() {
            matching(&self.media, text, out);
        }
        if root {
            out.push(Item::File(ProjectMatch {
                path: ".".into(),
                kind: EntryKind::Directory,
            }));
        }
        let parsed = line_range::parse(text);
        if self.file_read.is_none() {
            for item in &self.files {
                match item {
                    Item::File(file) => line_range::push_file_entries(file, parsed, out),
                    _ => out.push(item.clone()),
                }
            }
        }
        if !root {
            matching(&self.catalog, text, out);
        }
        // Until the new search settles, only show matching cached paths behind current mentions.
        if self.file_read.is_some() {
            let mut cached = Vec::new();
            matching(
                &self.files,
                parsed.search_query().trim().trim_start_matches("./"),
                &mut cached,
            );
            for item in cached {
                match item {
                    Item::File(file) => line_range::push_file_entries(&file, parsed, out),
                    _ => out.push(item),
                }
            }
        }
    }

    pub(super) fn choose(
        &self,
        edit: &mut TextEdit,
        draft: &mut Draft,
        range: Range<usize>,
        item: &Item,
        tab: bool,
        mode: Mode,
    ) -> Option<Chosen> {
        let insertion = match item {
            Item::File(file) => {
                let path = file.path.trim_end_matches('/');
                let folder = file.kind == EntryKind::Directory;
                if tab {
                    let ending = if folder { "/" } else { "" };
                    let prefix = format!("@{path}{ending}");
                    let prefix_len = prefix.len();
                    replace(edit, range, &prefix);
                    return Some(Chosen::Completed { prefix_len });
                }
                let normalized = if path == "." {
                    "./".into()
                } else {
                    format!("./{path}")
                };
                if mode == Mode::Text {
                    let ending = if folder && path != "." { "/" } else { "" };
                    replace(edit, range, &format!("{normalized}{ending} "));
                    return Some(Chosen::Closed);
                }
                if mode == Mode::Path {
                    draft.attach_for(edit, Attachment::Path(normalized));
                } else {
                    let directory = self.directory.as_deref()?;
                    let separators = if directory.starts_with('/') {
                        &['/'][..]
                    } else {
                        &['/', '\\'][..]
                    };
                    let directory = directory.trim_end_matches(separators);
                    let absolute = format!("{directory}/{}", if path == "." { "" } else { path });
                    let uri = codenomad_client::server_file_uri(&absolute).ok()?;
                    let label = path.rsplit('/').next().unwrap_or(path);
                    draft.attach_for(
                        edit,
                        Attachment::Project {
                            name: if folder {
                                format!("{label}/")
                            } else {
                                label.into()
                            },
                            path: normalized,
                            uri,
                            directory: folder,
                        },
                    );
                }
                if folder && path != "." {
                    format!("@{path}/ ")
                } else if path == "." {
                    "@./ ".into()
                } else {
                    format!("@./{path} ")
                }
            }
            Item::FileRange(file, lines) => {
                if file.kind == EntryKind::Directory {
                    return None;
                }
                let path = file.path.trim_end_matches('/');
                let suffix = LineRange::suffix(*lines);
                if tab {
                    let prefix = format!("@{path}");
                    let prefix_len = prefix.len();
                    replace(edit, range, &format!("{prefix}{suffix}"));
                    return Some(Chosen::Completed { prefix_len });
                }
                let normalized = format!("./{path}{suffix}");
                if mode == Mode::Text {
                    replace(edit, range, &format!("{normalized} "));
                    return Some(Chosen::Closed);
                }
                if mode != Mode::Path {
                    // Explicit line-range attachments take a host-scoped snapshot via `line_snapshot`.
                    return None;
                }
                if normalized
                    .strip_prefix("./")
                    .is_some_and(|tail| tail.len() > 4096)
                {
                    return None;
                }
                draft.attach_for(edit, Attachment::Path(normalized));
                format!("@./{path}{suffix} ")
            }
            Item::Agent(agent) => {
                if mode != Mode::Text {
                    draft.attach_for(edit, Attachment::Agent(agent.name.clone()));
                }
                format!("@{} ", agent.name)
            }
            Item::Skill(skill) => {
                if mode == Mode::Text {
                    return None;
                }
                draft.attach_for(
                    edit,
                    Attachment::Skill {
                        id: skill.id.clone(),
                        name: skill.name.clone(),
                    },
                );
                String::new()
            }
            Item::Media(media) => {
                if mode == Mode::Text {
                    return None;
                }
                if tab {
                    media.find_in_draft(&draft.attachments)?;
                    let completion = match media.token.as_deref() {
                        Some(token) if media.ordinal > 0 => token,
                        _ => media.primary_label(),
                    };
                    let prefix = format!("@{completion}");
                    let prefix_len = prefix.len();
                    replace(edit, range, &prefix);
                    return Some(Chosen::Completed { prefix_len });
                }
                return media.select(edit, draft, range).then_some(Chosen::Closed);
            }
            Item::Command(_) => return None,
        };
        replace(edit, range, &insertion);
        Some(Chosen::Closed)
    }
}
