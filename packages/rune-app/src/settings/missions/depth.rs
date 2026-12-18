//! Location-scoped Subagent depth state machine matching `mission-subagent-depth.tsx`.
use crate::backend::Backend;
use codenomad_client::{
    Receiver, Sender, same_server_path,
    settings::missions::{SubagentDepthError, SubagentDepthSnapshot},
};

mod poll;
mod writes;

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

struct QueuedChoice {
    value: String,
    base: String,
    directory: String,
    authority: u64,
}

#[derive(Clone)]
struct QueuedTarget {
    backend: Backend,
    workspace: String,
    session: Option<String>,
    directory: String,
    authority: u64,
    revision: u64,
    location_revision: Option<u64>,
    expected_location_token: u64,
    expected_prefs_authority: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Phase {
    Idle,
    Reading,
    Ready,
    Saving,
    Uncertain,
    Unsupported,
}

impl Default for Phase {
    fn default() -> Self {
        Self::Idle
    }
}

type ReadFlight = (
    Sender<()>,
    Receiver<Result<SubagentDepthSnapshot, SubagentDepthError>>,
);
type SaveFlight = Receiver<Result<(), SubagentDepthError>>;

fn confirmed_depth_value(snapshot: Option<&SubagentDepthSnapshot>) -> String {
    snapshot
        .and_then(|s| s.project.as_ref())
        .and_then(|p| p.depth)
        .map_or_else(String::new, |d| d.to_string())
}

fn snapshot_display_value(snapshot: Option<&SubagentDepthSnapshot>) -> String {
    let fresh = confirmed_depth_value(snapshot);
    if fresh.is_empty()
        && snapshot
            .and_then(|s| s.project.as_ref())
            .is_some_and(|p| p.empty_experimental)
    {
        "masked".to_owned()
    } else {
        fresh
    }
}

fn valid_depth_choice(snapshot: &SubagentDepthSnapshot, value: &str) -> bool {
    let (Some(capability), Some(_)) = (&snapshot.capability, &snapshot.project) else {
        return false;
    };
    if value.is_empty() {
        return true;
    }
    value
        .parse::<u64>()
        .ok()
        .is_some_and(|d| d >= capability.minimum && capability.maximum.is_none_or(|max| d <= max))
}

const MAX_UNCERTAIN_LOCATIONS: usize = 64;

#[derive(Default)]
pub(super) struct State {
    scope: Option<(String, u64)>,
    opener_directory: Option<String>,
    authority: u64,
    resolved_authority: Option<u64>,
    read_location_revision: Option<u64>,
    read_started_location_revision: Option<u64>,
    seen_revision: Option<u64>,
    read_started_revision: Option<u64>,
    manual_epoch: u64,
    pub(super) phase: Phase,
    pub(super) snapshot: Option<SubagentDepthSnapshot>,
    pub(super) draft: String,
    dirty: bool,
    pub(super) error: bool,
    pub(super) saved: bool,
    queued: Option<QueuedChoice>,
    save_target: Option<QueuedTarget>,
    read_target: Option<QueuedTarget>,
    ready_target: Option<QueuedTarget>,
    background_read: bool,
    read_flight: Option<ReadFlight>,
    save_flight: Option<SaveFlight>,
    pending_save: bool,
    uncertain_locations: Vec<(String, String)>,
    recovering_uncertain: Option<(String, String)>,
}

impl State {
    fn current_location(&self) -> Option<(String, String)> {
        if let Some(target) = &self.save_target {
            return Some((target.workspace.clone(), target.directory.clone()));
        }
        let workspace = self.scope.as_ref().map(|(w, _)| w.as_str())?;
        let directory = self
            .snapshot
            .as_ref()
            .map(|s| s.directory.as_str())
            .or(self.opener_directory.as_deref())?;
        Some((workspace.to_owned(), directory.to_owned()))
    }

    fn record_uncertain_location(&mut self, workspace: &str, directory: &str) {
        if self
            .uncertain_locations
            .iter()
            .any(|(w, d)| w == workspace && same_server_path(d, directory))
        {
            return;
        }
        if self.uncertain_locations.len() >= MAX_UNCERTAIN_LOCATIONS {
            self.uncertain_locations.remove(0);
        }
        self.uncertain_locations
            .push((workspace.to_owned(), directory.to_owned()));
    }

    fn enter_uncertain(&mut self) {
        if let Some((workspace, directory)) = self.current_location() {
            self.record_uncertain_location(&workspace, &directory);
        }
        self.recovering_uncertain = None;
        self.phase = Phase::Uncertain;
    }

    fn is_uncertain_location(&self, workspace: &str, directory: &str) -> bool {
        self.uncertain_locations
            .iter()
            .any(|(w, d)| w == workspace && same_server_path(d, directory))
    }

    fn clear_uncertain_location(&mut self, workspace: &str, directory: &str) {
        self.uncertain_locations
            .retain(|(w, d)| !(w == workspace && same_server_path(d, directory)));
    }

    pub(super) fn rebind(&mut self, same_address: bool) {
        if !same_address {
            *self = Self::default();
            return;
        }
        self.invalidate_location();
    }

    pub(super) fn reset_scope(&mut self) {
        if self.has_live_work() || self.phase == Phase::Uncertain {
            self.enter_uncertain();
        }
        *self = Self {
            uncertain_locations: std::mem::take(&mut self.uncertain_locations),
            ..Self::default()
        };
    }

    pub(super) fn invalidate_location(&mut self) -> bool {
        let had_pending_choice = self.pending_save || self.queued.is_some() || self.background_read;
        let enter_uncertain =
            self.phase == Phase::Saving || self.save_flight.is_some() || had_pending_choice;
        if enter_uncertain {
            self.enter_uncertain();
        }
        let mut changed = self.resolved_authority.take().is_some()
            | self.read_location_revision.take().is_some()
            | self.read_started_location_revision.take().is_some()
            | self.queued.take().is_some()
            | self.save_target.take().is_some()
            | self.read_target.take().is_some()
            | self.ready_target.take().is_some()
            | std::mem::take(&mut self.background_read)
            | std::mem::take(&mut self.pending_save)
            | std::mem::take(&mut self.dirty)
            | self.read_flight.take().is_some()
            | self.read_started_revision.take().is_some()
            | self.seen_revision.take().is_some()
            | self.recovering_uncertain.take().is_some();
        if enter_uncertain {
            self.save_flight = None;
            changed = true;
        } else if self.phase == Phase::Reading {
            self.phase = if self.snapshot.is_some() {
                Phase::Ready
            } else {
                Phase::Idle
            };
            changed = true;
        } else if self.phase == Phase::Unsupported {
            self.phase = Phase::Idle;
            changed = true;
        }
        changed
    }

    pub(super) fn suspend(&mut self) {
        if self.background_read {
            return;
        }
        if self.phase == Phase::Reading {
            self.phase = if self.snapshot.is_some() {
                Phase::Ready
            } else {
                Phase::Idle
            };
        }
        self.read_flight = None;
        self.read_target = None;
        self.read_started_revision = None;
        self.read_started_location_revision = None;
        self.seen_revision = None;
    }

    pub(super) fn needs_confirm_refresh(&self) -> bool {
        self.dirty || self.phase == Phase::Uncertain
    }

    pub(super) fn busy(&self) -> bool {
        matches!(self.phase, Phase::Reading | Phase::Saving)
    }

    pub(super) fn has_live_work(&self) -> bool {
        self.save_flight.is_some()
            || self.pending_save
            || self.queued.is_some()
            || self.background_read
    }

    #[cfg(test)]
    pub(super) fn save_in_flight(&self) -> bool {
        self.save_flight.is_some()
    }

    pub(super) fn adopt_reopened_authority(&mut self, authority: u64, target_revision: u64) {
        let revision = target_revision.wrapping_add(self.manual_epoch);
        self.authority = authority;
        if self.resolved_authority.is_some() {
            self.resolved_authority = Some(authority);
        }
        if let Some(queued) = &mut self.queued {
            queued.authority = authority;
        }
        if let Some(target) = &mut self.save_target {
            target.authority = authority;
            target.revision = revision;
        }
        if let Some(target) = &mut self.read_target {
            target.authority = authority;
            target.revision = revision;
        }
        if let Some(target) = &mut self.ready_target {
            target.authority = authority;
            target.revision = revision;
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn saving(&self) -> bool {
        self.save_flight.is_some()
            || (self.pending_save && self.save_target.is_some())
            || (self.background_read && self.read_flight.is_some())
            || (self.queued.is_some() && self.save_target.is_some())
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn has_unconfirmed(&self) -> bool {
        self.save_flight.is_some()
            || self.pending_save
            || self.queued.is_some()
            || self.phase == Phase::Uncertain
            || !self.uncertain_locations.is_empty()
    }

    pub(super) fn request_refresh(&mut self) {
        let recovering = if self.phase == Phase::Uncertain {
            self.current_location()
        } else {
            None
        };
        self.dirty = false;
        self.error = false;
        self.saved = false;
        self.queued = None;
        self.save_target = None;
        self.read_target = None;
        self.ready_target = None;
        self.background_read = false;
        self.pending_save = false;
        self.recovering_uncertain = recovering;
        if self.phase == Phase::Uncertain || self.phase == Phase::Unsupported {
            self.phase = Phase::Idle;
        }
        self.manual_epoch = self.manual_epoch.wrapping_add(1);
        self.seen_revision = None;
    }

    pub(super) fn masked(&self) -> bool {
        self.draft.is_empty()
            && !self.dirty
            && self
                .snapshot
                .as_ref()
                .and_then(|s| s.project.as_ref())
                .is_some_and(|p| p.empty_experimental)
    }

    fn saved_value(&self) -> &str {
        if self.masked() { "masked" } else { &self.draft }
    }

    pub(super) fn selected_value(&self) -> &str {
        self.queued
            .as_ref()
            .map_or_else(|| self.saved_value(), |queued| queued.value.as_str())
    }

    pub(super) fn locked(&self) -> bool {
        self.busy() || self.pending_save
    }

    pub(super) fn disabled(
        &self,
        active: bool,
        has_target: bool,
        pinned_directory: Option<&str>,
    ) -> bool {
        let Some(directory) = pinned_directory else {
            return true;
        };
        !active
            || !has_target
            || matches!(self.phase, Phase::Uncertain | Phase::Unsupported)
            || self.error
            || self.resolved_authority != Some(self.authority)
            || self
                .opener_directory
                .as_deref()
                .is_none_or(|od| !same_server_path(od, directory))
            || self
                .snapshot
                .as_ref()
                .is_none_or(|s| s.capability.is_none() || s.project.is_none())
    }

    pub(super) fn choose(
        &mut self,
        value: String,
        active: bool,
        has_target: bool,
        pinned_directory: Option<&str>,
    ) {
        if self.disabled(active, has_target, pinned_directory) || value == "masked" {
            return;
        }
        if !self.busy() && value == snapshot_display_value(self.snapshot.as_ref()) {
            self.draft = value;
            self.dirty = false;
            self.pending_save = false;
            self.save_target = None;
            self.queued = None;
            return;
        }
        self.saved = false;
        if self.busy() {
            let Some(directory) = self.snapshot.as_ref().map(|s| s.directory.clone()) else {
                return;
            };
            let base = self
                .queued
                .as_ref()
                .filter(|q| {
                    q.authority == self.authority && same_server_path(&q.directory, &directory)
                })
                .map_or_else(|| self.saved_value().to_owned(), |q| q.base.clone());
            self.queued = Some(QueuedChoice {
                value,
                base,
                directory,
                authority: self.authority,
            });
            if self.read_flight.is_some()
                && self.save_target.is_none()
                && let Some(target) = self.read_target.clone()
            {
                self.background_read = true;
                self.save_target = Some(target);
            }
            return;
        }
        self.draft = value;
        self.queued = None;
        self.dirty = true;
        self.save_target = self.ready_target.clone();
        self.pending_save = true;
    }
}
