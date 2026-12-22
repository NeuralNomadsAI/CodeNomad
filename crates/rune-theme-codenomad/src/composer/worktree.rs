use rune::El;

#[derive(Clone, Debug)]
pub struct WorktreeBarContext {
    pub prefix: String,
    pub workspace_label: String,
    pub is_root: bool,
    pub show_prefix: bool,
    pub compact_icon_only: bool,
}

thread_local! {
    static WORKTREE_BAR: std::cell::RefCell<Option<(WorktreeBarContext, bool)>> =
        const { std::cell::RefCell::new(None) };
}

pub fn with_worktree_bar(context: WorktreeBarContext, render: impl FnOnce() -> El) -> Option<El> {
    struct Restore(Option<(WorktreeBarContext, bool)>);
    impl Drop for Restore {
        fn drop(&mut self) {
            WORKTREE_BAR.with(|slot| *slot.borrow_mut() = self.0.take());
        }
    }
    let previous = WORKTREE_BAR.with(|slot| slot.borrow_mut().replace((context, false)));
    let _restore = Restore(previous);
    let el = render();
    let rendered = WORKTREE_BAR.with(|slot| slot.borrow().as_ref().is_some_and(|(_, used)| *used));
    rendered.then_some(el)
}

pub const WORKTREE_TRIGGER: &str = "session-worktree-trigger";
pub const WORKTREE_MENU: &str = "session-worktree-menu";
pub const WORKTREE_CREATE: &str = "session-worktree-create";

pub fn in_worktree_bar() -> bool {
    WORKTREE_BAR.with(|slot| slot.borrow().is_some())
}

pub(crate) fn worktree_bar_context() -> Option<WorktreeBarContext> {
    WORKTREE_BAR.with(|slot| {
        let mut guard = slot.borrow_mut();
        let (ctx, used) = guard.as_mut()?;
        *used = true;
        Some(ctx.clone())
    })
}
