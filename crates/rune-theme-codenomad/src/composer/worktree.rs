#[derive(Clone, Debug)]
pub struct WorktreeBarContext {
    pub prefix: String,
    pub show_prefix: bool,
    pub compact_icon_only: bool,
}

pub const WORKTREE_TRIGGER: &str = "session-worktree-trigger";
pub const WORKTREE_MENU: &str = "session-worktree-menu";
pub const WORKTREE_CREATE: &str = "session-worktree-create";
