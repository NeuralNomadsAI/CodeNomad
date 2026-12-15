use crate::{
    State,
    agent_api::{Permission, PermissionDiff},
    strings::{locale, t},
};
use rune::{El, Tx, col};
use rune_theme_codenomad::{
    Space, catalogue, form_controls,
    icon_button::{self, IconButton, IconButtonProfile},
    layout::{self, Layout},
    shell, tool_card, transcript,
};
use std::{cell::Cell, collections::HashMap, rc::Rc};

#[derive(Clone, Copy, PartialEq, Eq)]
enum CopyStatus {
    Idle,
    Copying,
    Copied,
    Failed,
}

#[derive(Clone, Copy)]
struct CopyReview {
    status: CopyStatus,
    reviewed: bool,
}

pub(super) struct Review {
    fingerprint: String,
    starts: Vec<usize>,
    page: usize,
    read_to_end: bool,
    can_copy: bool,
    copy: Rc<Cell<CopyReview>>,
}

impl Review {
    fn new(fingerprint: String, text: &str) -> Self {
        let mut starts = vec![0];
        let mut units = 0;
        // Move a scalar crossing the UTF-16 limit intact to the next page.
        for (byte, ch) in text.char_indices() {
            if units + ch.len_utf16() > PermissionDiff::PAGE_UNITS {
                starts.push(byte);
                units = 0;
            }
            units += ch.len_utf16();
        }
        Self {
            fingerprint,
            starts,
            page: 0,
            read_to_end: false,
            // Text clipboards such as Windows CF_UNICODETEXT terminate at the first NUL.
            can_copy: !text.as_bytes().contains(&0),
            copy: Rc::new(Cell::new(CopyReview {
                status: CopyStatus::Idle,
                reviewed: false,
            })),
        }
    }

    pub(super) fn can_approve(&self) -> bool {
        self.starts.len() == 1 || self.read_to_end || self.copy.get().reviewed
    }

    fn step(&mut self, forward: bool) {
        if forward && self.page + 1 < self.starts.len() {
            self.page += 1;
            self.read_to_end |= self.page + 1 == self.starts.len();
        } else if !forward {
            self.page = self.page.saturating_sub(1);
        }
    }

    fn page_text<'a>(&self, source: &'a str) -> &'a str {
        let end = self
            .starts
            .get(self.page + 1)
            .copied()
            .unwrap_or(source.len());
        &source[self.starts[self.page]..end]
    }
}

pub(super) fn reconcile(reviews: &mut HashMap<String, Review>, permissions: &[Permission]) {
    let mut previous = std::mem::take(reviews);
    for permission in permissions {
        let prior = previous.remove(&permission.id);
        let review = match &permission.diff {
            Some(diff @ PermissionDiff::Source { text, .. }) => {
                let Ok(fingerprint) = PermissionDiff::fingerprint(Some(diff)) else {
                    continue;
                };
                Some(
                    prior
                        .filter(|review| review.fingerprint == fingerprint)
                        .unwrap_or_else(|| Review::new(fingerprint, text)),
                )
            }
            Some(PermissionDiff::Deferred) => prior,
            _ => None,
        };
        if let Some(review) = review {
            reviews.insert(permission.id.clone(), review);
        }
    }
}

fn copy_patch(review: &Review, text: &str, tx: &mut Tx) {
    let mut copy = review.copy.get();
    if !review.can_copy || copy.status == CopyStatus::Copying {
        return;
    }
    let owner = Rc::downgrade(&review.copy);
    copy.status = CopyStatus::Copying;
    review.copy.set(copy);
    crate::chat::tools::children::note_clipboard_write();
    tx.copy_then(text, move |_: &mut State, result, _| {
        if let Some(owner) = owner.upgrade() {
            copy.reviewed |= result.is_ok();
            copy.status = if result.is_ok() {
                CopyStatus::Copied
            } else {
                CopyStatus::Failed
            };
            owner.set(copy);
        }
    });
}

fn action(
    scope: &Rc<()>,
    id: &str,
    review: &Review,
    run: impl Fn(&mut Review, &str, &mut Tx) + 'static,
) -> impl Fn(&mut State, &mut Tx) + 'static {
    let id = id.to_owned();
    let key = Rc::downgrade(&review.copy);
    crate::screen::action_tx(scope, move |s, tx| {
        if let Some(agent) = &mut s.agent
            && agent.selected == id
            && !agent.dock_collapsed
            && let Some(PermissionDiff::Source { text, .. }) = agent
                .permissions
                .iter()
                .find(|permission| permission.id == id)
                .and_then(|permission| permission.diff.as_ref())
            && let Some(review) = agent.permission_reviews.get_mut(&id)
            && key.ptr_eq(&Rc::downgrade(&review.copy))
        {
            run(review, text, tx);
        }
    })
}

pub(super) fn view(agent: &super::Ui, scope: &Rc<()>, permission: &Permission) -> Option<El> {
    let diff = permission.diff.as_ref()?;
    if *diff == PermissionDiff::Deferred {
        if agent.permission_detail_failed.as_deref() == Some(permission.id.as_str()) {
            let id = permission.id.clone();
            return Some(
                layout::button(
                    t("permissionReceipts.retry"),
                    agent.permissions_locked(),
                    crate::screen::action(scope, move |s| {
                        if let Some(agent) = &mut s.agent
                            && agent.selected == id
                            && agent.permission_detail_failed.as_deref() == Some(id.as_str())
                        {
                            agent.permission_detail_failed = None;
                            agent.request_permission_detail();
                        }
                    }),
                )
                .key("permission-diff-retry"),
            );
        }
        return Some(rune_theme_codenomad::loading::status(t("rune.loading")));
    }
    let PermissionDiff::Source { text: source, path } = diff else {
        return Some(form_controls::field_error(
            "permission-diff-unavailable",
            t("toolCall.output.tooLarge"),
        ));
    };
    let review = agent.permission_reviews.get(&permission.id)?;
    let heading = t("toolCall.permission.requestedDiff.label");
    let label = match path.as_ref().filter(|path| !path.label.is_empty()) {
        Some(path) => catalogue::format(
            locale(),
            "toolCall.permission.requestedDiff.withPath",
            &[("path", &path.label)],
        ),
        None => heading.to_owned(),
    };
    let mut controls = Vec::new();
    if review.can_copy {
        controls.push(
            icon_button::copy_button(
                t("toolCall.diff.copyPatch"),
                review.copy.get().status == CopyStatus::Copying,
                action(scope, &permission.id, review, |review, text, tx| {
                    copy_patch(review, text, tx)
                }),
            )
            .key("permission-diff-copy"),
        );
    }
    let source_key = format!("permission-diff-source-{}", permission.id);
    if review.starts.len() > 1 {
        let rtl = catalogue::direction(locale()) == "rtl";
        let step = |forward: bool| {
            let scroll_key = source_key.clone();
            action(scope, &permission.id, review, move |review, _, tx| {
                review.step(forward);
                tx.scroll_to_instant(scroll_key.clone(), 0.0, 0.0);
            })
        };
        let (back, forward) = if rtl {
            (&shell::icons::FORWARD, &shell::icons::BACK)
        } else {
            (&shell::icons::BACK, &shell::icons::FORWARD)
        };
        controls.extend([
            IconButton::action(back, t("toolCall.permission.diff.previous"))
                .profile(IconButtonProfile::Toolbar)
                .disabled(review.page == 0)
                .on_press_tx(step(false))
                .key("permission-diff-previous")
                .build(),
            form_controls::field_description(&catalogue::format(
                locale(),
                "toolCall.permission.diff.page",
                &[
                    ("page", &(review.page + 1).to_string()),
                    ("total", &review.starts.len().to_string()),
                ],
            ))
            .role("status"),
            IconButton::action(forward, t("toolCall.permission.diff.next"))
                .profile(IconButtonProfile::Toolbar)
                .disabled(review.page + 1 == review.starts.len())
                .on_press_tx(step(true))
                .key("permission-diff-next")
                .build(),
        ]);
    }
    let mut body = col().full_width().separate(Space::Xs);
    if !review.can_approve() {
        body = body.child(form_controls::field_description(t(
            "toolCall.permission.diff.reviewRequired",
        )));
    }
    let status = match review.copy.get().status {
        CopyStatus::Copied => Some("markdown.codeBlock.copy.copied"),
        CopyStatus::Failed => Some("messageSection.quote.copyFailed"),
        _ => None,
    };
    if let Some(status) = status {
        body = body.child(form_controls::field_description(t(status)).role("status"));
    }
    let source = tool_card::search_code(review.page_text(source), "", false, true, None);
    let body = body.child(
        tool_card::tool_pane(source, true)
            .key(source_key)
            .hover_scrollbar(),
    );
    Some(transcript::diff_frame(
        heading,
        Some(&label),
        controls,
        body,
    ))
}
