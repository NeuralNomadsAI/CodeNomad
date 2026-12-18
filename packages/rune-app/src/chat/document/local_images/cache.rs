use super::{
    Conversation,
    candidates::{Candidate, child_candidates, session_candidates},
    paths::{filename_label, local_image_path},
};
use crate::State;
use rune_theme_codenomad::markdown;
use std::{
    collections::{HashMap, VecDeque},
    hash::{DefaultHasher, Hash, Hasher},
    rc::Rc,
};

pub(super) type LocalOccurrence = (String, String, String);

const LIFTED_CACHE_LIMIT: usize = 256;
const CHILD_CACHE_LIMIT: usize = 32;
const BLOCK_DEPS_LIMIT: usize = 512;

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub(in super::super) struct FrameStamp {
    active: bool,
    candidates: (u8, u64, u64, usize, bool),
    pictures: (u64, bool, usize),
}

#[derive(Clone, Copy)]
pub(super) enum BlockImageDep {
    None(FrameStamp),
    Tracked,
}

fn live_frame_stamp(s: &State, conversation: Conversation<'_>) -> FrameStamp {
    if matches!(conversation, Conversation::None) || crate::launcher::pending_selection(s).is_some()
    {
        return FrameStamp {
            active: false,
            candidates: (0, 0, 0, 0, false),
            pictures: (0, false, 0),
        };
    }
    let candidates = match conversation {
        Conversation::Root => (
            1,
            s.transcript_display.groups_revision(s.revision),
            s.transcript_display.session_candidates_revision(),
            crate::chat::anchors::visible_rows(s).len(),
            !s.can_older && !s.history_detached,
        ),
        Conversation::Child { parent, id } => {
            let tool_state = s
                .transcript_display
                .children
                .verified_tool_state(parent, id);
            (2, tool_state.generation, 0, 0, !tool_state.older_pages)
        }
        Conversation::None => (0, 0, 0, 0, false),
    };
    FrameStamp {
        active: true,
        candidates,
        pictures: s.transcript_display.pictures.local_images_stamp(),
    }
}

pub(in super::super) fn frame_stamp(
    s: &State,
    group: &str,
    conversation: Conversation<'_>,
) -> FrameStamp {
    let live = live_frame_stamp(s, conversation);
    if !live.active {
        return live;
    }
    if let Some(BlockImageDep::None(frozen)) = s
        .transcript_display
        .local_images_cache
        .borrow()
        .block_deps
        .get(group)
        .copied()
    {
        return frozen;
    }
    live
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
struct LiftedKey {
    len: usize,
    hash_a: u64,
    hash_b: u64,
    truncated: bool,
}

impl LiftedKey {
    fn new(shown: &str, truncated: bool) -> Self {
        let mut a = DefaultHasher::new();
        shown.hash(&mut a);
        let mut b = DefaultHasher::new();
        0x9e37_79b9_7f4a_7c15_u64.hash(&mut b);
        shown.len().hash(&mut b);
        shown.as_bytes().hash(&mut b);
        Self {
            len: shown.len(),
            hash_a: a.finish(),
            hash_b: b.finish(),
            truncated,
        }
    }
}

#[derive(Default)]
pub(super) struct LiftedCache {
    entries: HashMap<LiftedKey, Rc<[LocalOccurrence]>>,
    order: VecDeque<LiftedKey>,
    #[cfg(test)]
    parses: usize,
}

impl LiftedCache {
    pub(super) fn get_or_parse(&mut self, shown: &str, truncated: bool) -> Rc<[LocalOccurrence]> {
        let key = LiftedKey::new(shown, truncated);
        if let Some(cached) = self.entries.get(&key) {
            return Rc::clone(cached);
        }
        #[cfg(test)]
        {
            self.parses += 1;
        }
        let local_occurrences: Rc<[LocalOccurrence]> =
            markdown::prose_lifted_images(shown, truncated)
                .into_iter()
                .filter_map(|item| {
                    let local = local_image_path(&item.src)?;
                    let label = if item.alt.trim().is_empty() {
                        filename_label(&local)
                    } else {
                        item.alt
                    };
                    Some((item.src, local, label))
                })
                .collect::<Vec<_>>()
                .into();
        if self.entries.len() >= LIFTED_CACHE_LIMIT
            && let Some(oldest) = self.order.pop_front()
        {
            self.entries.remove(&oldest);
        }
        self.entries.insert(key, Rc::clone(&local_occurrences));
        self.order.push_back(key);
        local_occurrences
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct SessionCandidatesKey {
    groups_revision: u64,
    candidates_revision: u64,
    rows_len: usize,
}

#[derive(Clone, Hash, PartialEq, Eq)]
struct ChildCandidatesKey {
    parent: Option<String>,
    id: String,
    generation: u64,
}

#[derive(Default)]
pub(in crate::chat) struct Cache {
    pub(super) lifted: LiftedCache,
    session: Option<(SessionCandidatesKey, Rc<[Candidate]>)>,
    children: VecDeque<(ChildCandidatesKey, Rc<[Candidate]>)>,
    block_deps: HashMap<String, BlockImageDep>,
    #[cfg(test)]
    session_scans: usize,
    #[cfg(test)]
    child_scans: usize,
}

impl Cache {
    pub(in crate::chat) fn clear(&mut self) {
        self.lifted.entries.clear();
        self.lifted.order.clear();
        self.session = None;
        self.children.clear();
        self.block_deps.clear();
    }

    pub(super) fn set_block_dep(&mut self, group: &str, dep: BlockImageDep) {
        if !self.block_deps.contains_key(group) && self.block_deps.len() >= BLOCK_DEPS_LIMIT {
            self.block_deps.clear();
        }
        self.block_deps.insert(group.to_owned(), dep);
    }

    pub(in crate::chat) fn invalidate_session(&mut self) {
        self.session = None;
    }

    pub(super) fn session(&mut self, s: &State) -> Rc<[Candidate]> {
        let rows = crate::chat::anchors::visible_rows(s);
        let key = SessionCandidatesKey {
            groups_revision: s.transcript_display.groups_revision(s.revision),
            candidates_revision: s.transcript_display.session_candidates_revision(),
            rows_len: rows.len(),
        };
        if let Some((cached_key, candidates)) = &self.session
            && *cached_key == key
        {
            return Rc::clone(candidates);
        }
        #[cfg(test)]
        {
            self.session_scans += 1;
        }
        let candidates: Rc<[Candidate]> = session_candidates(rows).into();
        self.session = Some((key, Rc::clone(&candidates)));
        candidates
    }

    pub(super) fn child(
        &mut self,
        parent: Option<&str>,
        id: &str,
        tool_state: crate::chat::tools::children::ChildToolState<'_>,
    ) -> Rc<[Candidate]> {
        if tool_state.generation == 0 {
            self.children.retain(|(cached_key, _)| {
                !(cached_key.parent.as_deref() == parent && cached_key.id == id)
            });
            return Rc::from([]);
        }
        if let Some((_, candidates)) = self.children.iter().find(|(cached_key, _)| {
            cached_key.parent.as_deref() == parent
                && cached_key.id == id
                && cached_key.generation == tool_state.generation
        }) {
            return Rc::clone(candidates);
        }
        #[cfg(test)]
        {
            self.child_scans += 1;
        }
        let candidates: Rc<[Candidate]> = child_candidates(
            tool_state.steps,
            tool_state.truncated_images,
            tool_state.dropped_images,
        )
        .into();
        self.children.retain(|(cached_key, _)| {
            !(cached_key.parent.as_deref() == parent && cached_key.id == id)
        });
        if self.children.len() >= CHILD_CACHE_LIMIT {
            self.children.pop_front();
        }
        self.children.push_back((
            ChildCandidatesKey {
                parent: parent.map(str::to_owned),
                id: id.to_owned(),
                generation: tool_state.generation,
            },
            Rc::clone(&candidates),
        ));
        candidates
    }

    #[cfg(test)]
    pub(in super::super) fn stats(&self) -> (usize, usize, usize) {
        (self.lifted.parses, self.session_scans, self.child_scans)
    }

    #[cfg(test)]
    pub(in super::super) fn cached_child_count(&self) -> usize {
        self.children.len()
    }
}
