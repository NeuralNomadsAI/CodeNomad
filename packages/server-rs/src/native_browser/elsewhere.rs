//! One preview per conversation across computers: each window reports the page it shows, and learns of the
//! preview another application holds.
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{Holds, Registry};
use crate::shared::now_ms;

/// Past this, a conversation left on a screen is not being looked at.
const WATCHED_MS: u64 = 10 * 60 * 1000;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Report {
    /// The application the window belongs to: its own windows never count as elsewhere.
    client: Uuid,
    computer: String,
    page: Option<Page>,
    /// When the user last acted in the application while it showed this conversation. Times travel as ages:
    /// two computers' clocks disagree.
    #[serde(default, rename = "watchedAgo", deserialize_with = "since")]
    watched: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page {
    url: String,
    title: String,
    #[serde(rename = "openedAgo", deserialize_with = "since")]
    opened: Option<u64>,
}

#[derive(Serialize)]
pub(super) struct Elsewhere {
    computer: String,
    url: String,
    title: String,
}

fn since<'de, D: serde::Deserializer<'de>>(source: D) -> Result<Option<u64>, D::Error> {
    Ok(Option::<u64>::deserialize(source)?.map(|ago| now_ms().saturating_sub(ago)))
}

impl Report {
    pub(super) fn watched(&self) -> Option<u64> {
        self.watched.filter(|at| now_ms().saturating_sub(*at) < WATCHED_MS)
    }

    /// The latest opened preview keeps the conversation.
    fn claim(&self) -> Option<(u64, Uuid)> {
        Some((self.page.as_ref()?.opened?, self.client))
    }
}

pub(super) fn page_changed(before: Option<&Report>, after: Option<&Report>) -> bool {
    let page = |report: Option<&Report>| {
        report.and_then(|r| r.page.as_ref()).map(|page| (page.url.clone(), page.title.clone()))
    };
    page(before) != page(after)
}

impl Registry {
    /// Has the session's other windows renew now, to learn what changed.
    pub(super) fn announce(&self, session: &str, from: Uuid) {
        for (_, hold) in self.views.iter().filter(|(id, hold)| **id != from && hold.session == session) {
            if let Some(window) = &hold.channel {
                window.ask_renewal();
            }
        }
    }
}

impl Holds {
    /// The preview another application holds for this window's conversation. A window that has one of its own
    /// only learns of a later one, and closes its own.
    pub(super) fn elsewhere(&self, id: Uuid) -> Option<Elsewhere> {
        let registry = self.registry.lock().unwrap();
        let hold = registry.views.get(&id)?;
        let own = hold.report.as_ref()?;
        let (_, report) = registry
            .views
            .values()
            .filter(|other| other.session == hold.session)
            .filter_map(|other| other.report.as_ref())
            .filter(|report| report.client != own.client)
            .filter_map(|report| Some((report.claim()?, report)))
            .filter(|(claim, _)| own.claim().is_none_or(|own| *claim > own))
            .max_by_key(|(claim, _)| *claim)?;
        let page = report.page.as_ref()?;
        Some(Elsewhere { computer: report.computer.clone(), url: page.url.clone(), title: page.title.clone() })
    }
}
