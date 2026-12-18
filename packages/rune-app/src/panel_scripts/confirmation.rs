use codenomad_client::Wake;
use codenomad_panel_script::Completer;
use rune::{El, Tx, col, text};
use rune_theme_codenomad::{
    Space, catalogue,
    layout::{self, Layout},
    settings as shell,
};
use serde_json::Value;

use crate::{
    State,
    backend::Backend,
    platform,
    strings::{locale, t},
};

pub(super) struct Pending {
    pub backend: Backend,
    pub package: String,
    pub digest: String,
    pub session: String,
    pub target: Value,
    pub plan: Value,
    pub done: Completer,
}

impl Pending {
    pub fn applies_to(&self, backend: &Backend, session: Option<&str>) -> bool {
        super::scope(&self.backend) == super::scope(backend)
            && session == Some(self.session.as_str())
    }

    pub fn approve(self, wake: Wake) {
        platform::spawn(async move {
            let result = self
                .backend
                .confirm_panel_worktree(
                    &self.package,
                    &self.digest,
                    &self.session,
                    self.target,
                    self.plan,
                )
                .await;
            let status = result
                .as_ref()
                .ok()
                .and_then(|answer| answer["status"].as_str())
                .unwrap_or("unavailable");
            self.done.complete(status);
            wake();
        });
    }

    pub fn refuse(self, status: &str) {
        self.done.complete(status);
    }
}

pub(super) fn blocked_by_higher_modal(s: &State) -> bool {
    #[cfg(target_arch = "wasm32")]
    if crate::platform::pairing::required(s) {
        return true;
    }
    #[cfg(not(target_arch = "wasm32"))]
    if crate::chat::authentication::open(s) {
        return true;
    }
    s.screen
        .launcher()
        .is_some_and(|launcher| launcher.authentication_required)
}

fn active(s: &State, pending: &Pending) -> bool {
    !blocked_by_higher_modal(s)
        && s.panel_scripts.backend.as_ref().is_some_and(|backend| {
            pending.applies_to(backend, s.panel_scripts.session.borrow().as_deref())
        })
        && s.panel_scripts.packages.iter().any(|package| {
            package.id == pending.package && package.enabled && package.digest == pending.digest
        })
}

pub(super) fn offer(s: &mut State, pending: Pending, tx: &mut Tx) {
    if !active(s, &pending) {
        pending.refuse("changed");
    } else if s.panel_scripts.worktree_confirmation.is_some()
        || s.shell.worktree_dialogs.is_open(&s.input_scope)
    {
        pending.refuse("busy");
    } else {
        s.panel_scripts.worktree_confirmation = Some(pending);
        tx.focus_when_shown("panel-worktree-cancel", true);
    }
}

pub(super) fn revoke_stale(s: &mut State) -> bool {
    if s.panel_scripts
        .worktree_confirmation
        .as_ref()
        .is_some_and(|pending| !active(s, pending))
    {
        if let Some(pending) = s.panel_scripts.worktree_confirmation.take() {
            pending.refuse("changed");
        }
        return true;
    }
    false
}

#[cfg(test)]
pub(crate) fn fixture_open(s: &mut State, tx: &mut Tx) {
    use codenomad_panel_script::{Context, Data, Method, Panel, Permission, Services, Sources};
    use std::{cell::RefCell, rc::Rc};

    struct Capture(RefCell<Option<Completer>>);
    impl Services for Capture {
        fn call(&self, _method: Method, _input: Data, done: Completer) {
            *self.0.borrow_mut() = Some(done);
        }
        fn image(&self, _: &Data, _: bool) -> Option<rune::Image> {
            None
        }
        fn viewport_frame(&self, _: &str) -> Option<codenomad_panel_script::ViewportSurface> {
            None
        }
        fn format_time(&self, ms: i64, _: &str) -> String {
            ms.to_string()
        }
    }

    let capture = Rc::new(Capture(RefCell::new(None)));
    let sources = Sources::single(
        r#"const codenomad = require("@codenomad");
codenomad.worktrees.open({ kind: "issue", number: 1, repository: "org/repo" });
module.exports = { render() { return null; } };"#,
    );
    let _panel = Panel::new::<()>(
        "fixture",
        sources,
        &[Permission::RepositoryWorktreesWrite],
        Context::default(),
        capture.clone(),
    );
    let done = capture
        .0
        .borrow_mut()
        .take()
        .expect("fixture panel must request worktrees.open");
    s.panel_scripts.worktree_confirmation = Some(Pending {
        backend: Backend::unauthenticated("http://127.0.0.1:9/").unwrap(),
        package: "fixture".into(),
        digest: "digest".into(),
        session: "session-0".into(),
        target: serde_json::json!({"kind": "issue", "number": 1, "repository": "org/repo"}),
        plan: serde_json::json!({"branch": "issue-1"}),
        done,
    });
    tx.focus_when_shown("panel-worktree-cancel", true);
}

pub(crate) fn overlay(s: &State) -> Option<El> {
    if blocked_by_higher_modal(s) {
        return None;
    }
    let pending = s.panel_scripts.worktree_confirmation.as_ref()?;
    Some(dialog(
        pending,
        |s: &mut State, _| {
            if let Some(pending) = s.panel_scripts.worktree_confirmation.take() {
                if active(s, &pending) {
                    pending.approve(s.wake.clone())
                } else {
                    pending.refuse("changed")
                }
            }
        },
        |s: &mut State, _| {
            if let Some(pending) = s.panel_scripts.worktree_confirmation.take() {
                pending.refuse("cancelled");
            }
        },
    ))
}

pub(super) fn dialog<S: 'static>(
    pending: &Pending,
    approve: impl Fn(&mut S, &mut Tx) + 'static,
    cancel: impl Fn(&mut S, &mut Tx) + Clone + 'static,
) -> El {
    let number = pending.target["number"]
        .as_u64()
        .unwrap_or_default()
        .to_string();
    let item_key = if pending.target["kind"] == "issue" {
        "panelExtensions.worktrees.issue"
    } else {
        "panelExtensions.worktrees.pullRequest"
    };
    let item = catalogue::format(locale(), item_key, &[("number", &number)]);
    let repo = pending.target["repository"].as_str().unwrap_or_default();
    let branch = pending.plan["branch"].as_str().unwrap_or_default();
    let worktree = pending.plan["worktree"].as_str();
    let description = catalogue::format(
        locale(),
        if worktree.is_some() {
            "panelExtensions.worktrees.confirmMove"
        } else {
            "panelExtensions.worktrees.confirmCreate"
        },
        &[("item", &item), ("worktree", worktree.unwrap_or_default())],
    );
    let action = t(if worktree.is_some() {
        "panelExtensions.worktrees.move"
    } else {
        "panelExtensions.worktrees.create"
    });
    let details = format!("{repo} · {branch}");
    let body = col()
        .full_width()
        .separate(Space::Md)
        .child(text(details).literal_direction().wrap_anywhere())
        .child(text(description).wrap())
        .child(rune_theme_codenomad::button::confirm_footer(
            layout::button_tx(t("panelExtensions.cancel"), false, cancel.clone())
                .key("panel-worktree-cancel"),
            layout::primary_button_tx(action, false, approve).key("panel-worktree-confirm"),
        ));
    use rune_theme_codenomad::window_control::{CloseKind, close_button};
    shell::modal_dialog(
        "panel-worktree-dialog",
        action,
        close_button(
            CloseKind::Window,
            t("settings.providers.actions.close"),
            cancel.clone(),
        )
        .key("panel-worktree-close"),
        body,
        None,
        cancel,
    )
}
