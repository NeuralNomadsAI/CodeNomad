use codenomad_client::search::{Hit, Kind};
use rune_theme_codenomad::timeline::search::{Query, terms};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

pub(crate) enum Landing {
    Visible(String, usize),
    Filtered,
    Missing,
}

static NEXT_SEARCH_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Hash)]
pub(crate) struct SearchHit {
    pub id: u64,
    pub message: String,
    terms: Vec<String>,
    ranked: bool,
    part: Option<(Kind, usize)>,
    pub restore_pending: bool,
}

impl SearchHit {
    pub(crate) fn new(hit: &Hit, text: &str, ranked: bool) -> Self {
        let text = text.trim();
        Self {
            id: NEXT_SEARCH_ID.fetch_add(1, Relaxed),
            message: hit.message.clone(),
            terms: if ranked {
                terms(text)
            } else if text.is_empty() {
                Vec::new()
            } else {
                vec![text.into()]
            },
            ranked,
            part: usize::try_from(hit.part)
                .ok()
                .map(|index| (hit.kind, index)),
            restore_pending: false,
        }
    }

    pub(crate) fn part(&self) -> Option<(Kind, usize)> {
        self.part
    }

    pub(crate) fn terms(&self) -> &[String] {
        &self.terms
    }

    pub(crate) fn ranked(&self) -> bool {
        self.ranked
    }

    pub(crate) fn query(&self, part: Option<(Kind, usize)>) -> Query<'_> {
        Query {
            terms: &self.terms,
            ranked: self.ranked,
            active: part.is_some() && self.part == part,
            claimed: None,
        }
    }

    pub(crate) fn text_query(&self, part_index: Option<usize>) -> Query<'_> {
        let active = match self.part {
            None => true,
            Some((Kind::Text, target)) => part_index.is_none_or(|idx| idx == target),
            Some(_) => false,
        };
        Query {
            terms: &self.terms,
            ranked: self.ranked,
            active,
            claimed: None,
        }
    }
}
