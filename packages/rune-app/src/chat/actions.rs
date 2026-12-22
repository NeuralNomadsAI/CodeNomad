//! Session-owned transcript disclosure actions.
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque},
};

mod disclosure;
mod lifecycle;
mod polling;
mod task_steps;
#[cfg(test)]
mod tests;

pub(super) use polling::message_header_focus_owner;

const RENDER_INTERVAL: f64 = 0.1;

struct TaskStepsState {
    visible: Vec<String>,
    selected: Vec<String>,
    at_bottom: bool,
}

impl Default for TaskStepsState {
    fn default() -> Self {
        Self {
            visible: Vec::new(),
            selected: Vec::new(),
            at_bottom: true,
        }
    }
}

pub(crate) struct TimelineHooks(&'static crate::timeline::ChatHooks);

impl TimelineHooks {
    pub(crate) fn get(&self) -> &'static crate::timeline::ChatHooks {
        self.0
    }
}

impl Default for TimelineHooks {
    fn default() -> Self {
        Self(&CHAT_HOOKS)
    }
}

static CHAT_HOOKS: crate::timeline::ChatHooks = crate::timeline::ChatHooks {
    request_page: super::reader::request_page,
    oldest: super::reader::oldest,
    install_anchor: super::reader::install_anchor,
    handle_forwarded_history_wheel: super::reading::handle_forwarded_history_wheel,
};

#[derive(Default)]
pub struct Display {
    workspace: Option<(String, String)>,
    session: String,
    active: Box<SessionDisplay>,
    saved: HashMap<String, Box<SessionDisplay>>,
    stream: StreamRender,
    live_ansi: RefCell<VecDeque<(String, rune_theme_codenomad::ansi::Stream)>>,
    pub(super) live_shells: super::tools::live_shell::LiveShells,
    pub(super) diffs: super::tool_diff::Cache,
    pub(crate) timeline: crate::timeline::Timeline,
    pub(crate) timeline_hooks: TimelineHooks,
    pub(crate) search_highlight: Option<super::search_hit::SearchHit>,
    pub(super) children: Box<super::tools::children::Children>,
    pub(super) task_deliveries: RefCell<super::tools::task::DeliveryCache>,
    pub(super) tool_clock: super::tools::duration::Clock,
    pub(crate) usage_family: super::usage::family::Totals,
    pub(crate) pictures: Box<super::media::Pictures>,
    pub(crate) receipts: super::receipts::Receipts,
    pub(crate) messages: super::message_actions::Actions,
    pub(crate) queue: super::queue::Queue,
    pub(super) selection_scope: std::rc::Weak<()>,
    pub(super) selection_boxes: RefCell<Vec<[f32; 4]>>,
    focused_key: Option<String>,
    task_focus_pinned: std::cell::Cell<bool>,
    pub(super) groups_cache: RefCell<
        Option<(
            super::tool_groups::CacheKey,
            std::rc::Rc<super::tool_groups::Groups>,
        )>,
    >,
    pub(super) local_images_cache: RefCell<super::document::LocalImagesCache>,
    pub(super) bare_paths: RefCell<super::links::bare_paths::Cache>,
    pub(super) window_measure_cache: RefCell<super::document::WindowMeasureCache>,
    in_place_row_updates: u64,
    in_place_group_neutral_deltas: u64,
    session_candidates_revision: u64,
    non_append_content_revision: u64,
    #[cfg(test)]
    pub(crate) task_row_builds: std::cell::Cell<usize>,
    #[cfg(test)]
    pub(crate) markdown_builds: std::cell::Cell<usize>,
    #[cfg(test)]
    pub(crate) reasoning_body_builds: std::cell::Cell<usize>,
}

#[derive(Clone, Copy)]
pub(crate) struct LauncherHooks {
    pub(crate) first_draw_rows: usize,
    pub(crate) remember_snapshot: fn(&mut crate::State),
    pub(crate) restore_reading_position: fn(&mut crate::State, &mut rune::Tx),
    pub(crate) row_has_visible_content: fn(&crate::State, &crate::Message) -> bool,
    pub(crate) tail_start_for_visible_rows:
        fn(&crate::State, &[crate::history::Row], usize) -> usize,
}

impl Display {
    pub(crate) fn launcher_hooks(&self) -> LauncherHooks {
        LauncherHooks {
            first_draw_rows: super::reader::FIRST_DRAW_ROWS,
            remember_snapshot: super::session_cache::remember,
            restore_reading_position: super::reading::restore_position,
            row_has_visible_content: super::transcript::row_has_visible_content,
            tail_start_for_visible_rows: super::transcript::tail_start_for_visible_rows,
        }
    }
}

#[derive(Default)]
struct StreamRender {
    version: u64,
    due: f64,
    pending: bool,
}

#[derive(Default)]
struct SessionDisplay {
    reading: super::reading::Reading,
    toggled: HashSet<String>,
    expansion_serial: u64,
    expansion: HashMap<String, (u64, bool)>,
    group_search_collapsed: (u64, HashSet<String>),
    revealed: HashMap<String, usize>,
    revealed_revision: u64,
    task_revealed: HashMap<String, usize>,
    task_mount_gen: HashMap<String, u64>,
    task_anchors: VecDeque<(String, TaskStepsState)>,
    search_revealed: VecDeque<String>,
    unwrapped: HashMap<String, BTreeSet<usize>>,
    diagram_sources: HashMap<String, BTreeSet<usize>>,
    diagram_search: (u64, HashMap<String, BTreeMap<usize, bool>>),
    execute_search: (u64, HashMap<String, bool>),
    compact_diffs: (u64, HashSet<String>),
}
