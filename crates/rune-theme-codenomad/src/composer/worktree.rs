use super::{Action, Selector, bar_height, selector_trigger};
use rune::{El, Tx};
use std::rc::Rc;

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

/// Flat inline worktree trigger matching the composer footer strip (`CO3`/`CO4`).
pub(crate) fn worktree_bar_trigger<S: 'static>(
    ctx: &WorktreeBarContext,
    labels: &[String],
    current: Option<&str>,
    unavailable: &str,
    open: bool,
    disabled: bool,
    toggle: impl Fn(&mut S) + 'static,
    close: impl Fn(&mut S) + 'static,
    choose: impl Fn(&mut S, &str, &mut Tx) + Clone + 'static,
    overlays: &mut Vec<El>,
) -> El {
    let h = bar_height();
    let display_value = if ctx.is_root && current.is_some() {
        ctx.workspace_label.as_str()
    } else {
        current.unwrap_or(unavailable)
    };
    let aria_label = if ctx.prefix.is_empty() {
        display_value.to_owned()
    } else {
        format!("{} {display_value}", ctx.prefix)
    };
    let focus_target = (!open && !labels.is_empty()).then(|| {
        let idx = current
            .and_then(|cur| labels.iter().position(|raw| raw.as_str() == cur))
            .unwrap_or(0);
        format!("option{idx}")
    });
    let toggle_action: Action<S> = Rc::new(move |s, tx| {
        toggle(s);
        if let Some(target) = &focus_target {
            tx.focus(target.clone(), tx.focus_visible() || tx.by_keys());
        }
    });
    let click = toggle_action.clone();
    let trigger = if ctx.compact_icon_only {
        crate::select::inline_icon_trigger(
            WORKTREE_TRIGGER,
            aria_label,
            &crate::icons::GIT_BRANCH,
            h,
            open,
            disabled,
            move |s, tx| click(s, tx),
            crate::primitives::enter_or_space_action(toggle_action),
        )
    } else {
        selector_trigger(
            Selector {
                key: WORKTREE_TRIGGER,
                role: "combobox",
                aria_label: aria_label.clone(),
                help: &aria_label,
                prefix: &ctx.prefix,
                value: display_value,
                show_prefix: ctx.show_prefix,
                open,
                disabled,
                weight: 1.1,
                compact: false,
            },
            move |s, tx| click(s, tx),
        )
    };
    if open && !disabled {
        let items: Vec<crate::select::SelectOption> = labels
            .iter()
            .map(|raw| {
                let shown = if ctx.is_root && current == Some(raw.as_str()) {
                    ctx.workspace_label.clone()
                } else {
                    raw.clone()
                };
                crate::select::SelectOption::new(raw.clone(), shown)
            })
            .collect();
        crate::select::Select::options("session-worktree", items)
            .trigger_key(WORKTREE_TRIGGER)
            .popover_key(WORKTREE_MENU)
            .label(if ctx.prefix.is_empty() {
                display_value
            } else {
                &ctx.prefix
            })
            .current(current)
            .placement(rune_kit::Placement::TopStart)
            .open(true)
            .on_close(close)
            .on_choose(choose)
            .build_overlay(overlays);
    }
    trigger
}
