mod detail_sync;
pub(super) mod permission_review;
#[cfg(test)]
mod tests;

use crate::{
    State,
    agent_api::{
        AutomationPayload, AutomationReview, Permission, PermissionDiff, PermissionReview,
        PermissionReviewDetail,
    },
    strings::{locale, t},
};
use codenomad_client::Sender;
use rune::{El, Tx, col};
use rune_theme_codenomad::{
    Space, catalogue, form_controls,
    icon_button::{self, IconButton, IconButtonProfile},
    layout::{self, Layout},
    shell, tool_card, transcript,
};
use std::{
    cell::Cell,
    collections::HashMap,
    rc::{Rc, Weak},
    sync::Arc,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::agent) enum DetailKind {
    Diff,
    GuardedReview,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::agent) enum DetailPurge {
    Guarded,
    All,
}

#[derive(Clone)]
pub(in crate::agent) struct ReviewLoadTarget {
    pub(in crate::agent) id: String,
    pub(in crate::agent) generation: u64,
    pub(in crate::agent) target_session: String,
    pub(in crate::agent) is_own: bool,
    pub(in crate::agent) summary: PermissionReview,
}

pub(in crate::agent) struct DetailJob {
    pub(in crate::agent) target: ReviewLoadTarget,
    pub(in crate::agent) request_id: u64,
    pub(in crate::agent) kind: DetailKind,
    pub(in crate::agent) scope_session: String,
    pub(super) _cancel: Sender<()>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum LoadedDiff {
    None,
    FromDeferred,
    FromAbsent,
}

impl Default for LoadedDiff {
    fn default() -> Self {
        Self::None
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum CopyStatus {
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

#[derive(Clone, PartialEq, Eq)]
enum PagedIdentity {
    Diff {
        target_session: String,
        fingerprint: String,
    },
    Automation {
        target_session: String,
        action: String,
        resources: Vec<String>,
        save: Vec<String>,
        review: AutomationReview,
    },
}

pub(super) struct PagedText {
    identity: PagedIdentity,
    starts: Vec<usize>,
    page: usize,
    read_to_end: bool,
    can_copy: bool,
    copy: Rc<Cell<CopyReview>>,
}

impl PagedText {
    fn new(identity: PagedIdentity, text: &str) -> Self {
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
            identity,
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

    fn copy_text(&self, text: &str, tx: &mut Tx) {
        let mut copy = self.copy.get();
        if !self.can_copy || copy.status == CopyStatus::Copying {
            return;
        }
        let owner = Rc::downgrade(&self.copy);
        copy.status = CopyStatus::Copying;
        self.copy.set(copy);
        crate::clipboard_epoch::note_clipboard_write();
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

    fn copy_token(&self) -> Weak<Cell<CopyReview>> {
        Rc::downgrade(&self.copy)
    }

    fn matches_token(&self, token: &Weak<Cell<CopyReview>>) -> bool {
        token.ptr_eq(&Rc::downgrade(&self.copy))
    }
}

#[derive(Default)]
pub(super) struct Review {
    pub(super) diff: Option<PagedText>,
    pub(super) payload: Option<PagedText>,
    pub(super) loaded_diff: LoadedDiff,
    pub(super) loaded_from_deferred_detail: bool,
}

impl Review {
    pub(super) fn can_approve(&self) -> bool {
        self.diff.as_ref().is_some_and(PagedText::can_approve)
    }

    fn is_empty(&self) -> bool {
        self.diff.is_none()
            && self.payload.is_none()
            && self.loaded_diff == LoadedDiff::None
            && !self.loaded_from_deferred_detail
    }
}

pub(super) fn guarded_detail_visible(agent: &super::Ui, permission: &Permission) -> bool {
    agent.online
        && agent.permissions_lane.known
        && !agent.scope_missing
        && !agent.dock_collapsed
        && permission.review_v2
        && matches!(
            permission.detail,
            Some(
                PermissionReviewDetail::Automation(_) | PermissionReviewDetail::ArtifactPublish(_)
            )
        )
}

/// Whether a protected request's details are on screen and read to the end.
/// Ordinary requests have none to read.
pub(super) fn detail_reviewed(agent: &super::Ui, permission: &Permission) -> bool {
    match &permission.detail {
        None => true,
        Some(PermissionReviewDetail::ArtifactPublish(_)) => {
            guarded_detail_visible(agent, permission)
        }
        Some(PermissionReviewDetail::Automation(_)) => {
            guarded_detail_visible(agent, permission)
                && agent
                    .permission_reviews
                    .get(&permission.id)
                    .and_then(|review| review.payload.as_ref())
                    .is_some_and(PagedText::can_approve)
        }
        Some(PermissionReviewDetail::Deferred | PermissionReviewDetail::Unavailable) => false,
    }
}

pub(super) fn reconcile(
    reviews: &mut HashMap<String, Review>,
    permissions: &[Permission],
    current_session: &str,
) {
    let mut previous = std::mem::take(reviews);
    for permission in permissions {
        let prior = previous.remove(&permission.id);
        let (prior_diff, prior_payload, prior_loaded_diff, prior_loaded_detail) = match prior {
            Some(review) => (
                review.diff,
                review.payload,
                review.loaded_diff,
                review.loaded_from_deferred_detail,
            ),
            None => (None, None, LoadedDiff::None, false),
        };
        let target_session = permission.target_session(current_session).to_owned();
        let guarded_unloaded = permission.detail.is_some()
            && (!permission.review_v2
                || !matches!(
                    permission.detail,
                    Some(
                        PermissionReviewDetail::Automation(_)
                            | PermissionReviewDetail::ArtifactPublish(_)
                    )
                ));
        let diff = if guarded_unloaded {
            None
        } else {
            match &permission.diff {
                Some(diff @ PermissionDiff::Source { text, .. }) => {
                    PermissionDiff::fingerprint(Some(diff))
                        .ok()
                        .map(|fingerprint| {
                            let identity = PagedIdentity::Diff {
                                target_session: target_session.clone(),
                                fingerprint,
                            };
                            prior_diff
                                .filter(|review| review.identity == identity)
                                .unwrap_or_else(|| PagedText::new(identity, text))
                        })
                }
                Some(PermissionDiff::Deferred) => prior_diff.filter(|review| {
                    matches!(
                        &review.identity,
                        PagedIdentity::Diff { target_session: prior, .. } if prior == &target_session
                    )
                }),
                _ => None,
            }
        };
        let payload = match &permission.detail {
            Some(PermissionReviewDetail::Automation(automation)) if permission.review_v2 => {
                let source = match &automation.payload {
                    AutomationPayload::Command(command) => command.as_ref(),
                    AutomationPayload::Code { code, .. } => code.as_ref(),
                };
                let identity = PagedIdentity::Automation {
                    target_session,
                    action: permission.action.clone(),
                    resources: permission.resources.clone(),
                    save: permission.save.clone(),
                    review: (**automation).clone(),
                };
                Some(
                    prior_payload
                        .filter(|review| review.identity == identity)
                        .unwrap_or_else(|| PagedText::new(identity, source)),
                )
            }
            _ => None,
        };
        let loaded_diff = if guarded_unloaded
            || matches!(permission.diff, None | Some(PermissionDiff::Deferred))
        {
            LoadedDiff::None
        } else {
            prior_loaded_diff
        };
        let loaded_from_deferred_detail = prior_loaded_detail
            && !matches!(
                permission.detail,
                None | Some(PermissionReviewDetail::Deferred)
            );
        let review = Review {
            diff,
            payload,
            loaded_diff,
            loaded_from_deferred_detail,
        };
        if !review.is_empty() {
            reviews.insert(permission.id.clone(), review);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PagedSlot {
    Diff,
    Payload,
}

pub(super) struct PagedFrameSpec<'a> {
    pub(super) slot: PagedSlot,
    pub(super) heading: &'a str,
    pub(super) title: &'a str,
    pub(super) copy_label: &'a str,
    pub(super) previous_label: &'a str,
    pub(super) next_label: &'a str,
    pub(super) copy_key: &'static str,
    pub(super) previous_key: &'static str,
    pub(super) next_key: &'static str,
    pub(super) source_key_prefix: &'static str,
}

fn slot_source(agent: &super::Ui, permission: &Permission, slot: PagedSlot) -> Option<Arc<str>> {
    match slot {
        PagedSlot::Diff => {
            if permission.detail.is_some() && !guarded_detail_visible(agent, permission) {
                return None;
            }
            match permission.diff.as_ref()? {
                PermissionDiff::Source { text, .. } => Some(Arc::clone(text)),
                _ => None,
            }
        }
        PagedSlot::Payload => {
            if !guarded_detail_visible(agent, permission) {
                return None;
            }
            match permission.detail.as_ref()? {
                PermissionReviewDetail::Automation(automation) => match &automation.payload {
                    AutomationPayload::Command(command) => Some(Arc::clone(command)),
                    AutomationPayload::Code { code, .. } => Some(Arc::clone(code)),
                },
                _ => None,
            }
        }
    }
}

fn slot_paged_mut(review: &mut Review, slot: PagedSlot) -> Option<&mut PagedText> {
    match slot {
        PagedSlot::Diff => review.diff.as_mut(),
        PagedSlot::Payload => review.payload.as_mut(),
    }
}

fn action(
    scope: &Rc<()>,
    id: &str,
    expected_session: &str,
    slot: PagedSlot,
    paged: &PagedText,
    run: impl Fn(&mut PagedText, &str, &mut Tx) + 'static,
) -> impl Fn(&mut State, &mut Tx) + 'static {
    let id = id.to_owned();
    let expected_session = expected_session.to_owned();
    let key = paged.copy_token();
    crate::screen::action_tx(scope, move |s, tx| {
        if let Some(agent) = &mut s.agent
            && agent.selected == id
            && !agent.dock_collapsed
            && let Some(source) = agent
                .permissions
                .iter()
                .find(|permission| {
                    permission.id == id
                        && permission.target_session(agent.session_id()) == expected_session
                })
                .filter(|permission| agent.rendered_permission_matches(permission))
                .and_then(|permission| slot_source(agent, permission, slot))
            && let Some(review) = agent.permission_reviews.get_mut(&id)
            && let Some(paged) = slot_paged_mut(review, slot)
            && paged.matches_token(&key)
        {
            run(paged, &source, tx);
        }
    })
}

pub(super) fn render_paged_frame(
    scope: &Rc<()>,
    permission_id: &str,
    target_session: &str,
    paged: &PagedText,
    source: &str,
    max_height: f32,
    spec: PagedFrameSpec<'_>,
) -> El {
    let mut controls = Vec::new();
    if paged.can_copy {
        controls.push(
            icon_button::copy_button(
                spec.copy_label,
                paged.copy.get().status == CopyStatus::Copying,
                action(
                    scope,
                    permission_id,
                    target_session,
                    spec.slot,
                    paged,
                    |paged, text, tx| paged.copy_text(text, tx),
                ),
            )
            .key(spec.copy_key),
        );
    }
    let source_key = format!("{}{}", spec.source_key_prefix, permission_id);
    if paged.starts.len() > 1 {
        let rtl = catalogue::direction(locale()) == "rtl";
        let step = |forward: bool| {
            let scroll_key = source_key.clone();
            action(
                scope,
                permission_id,
                target_session,
                spec.slot,
                paged,
                move |paged, _, tx| {
                    paged.step(forward);
                    tx.scroll_to_instant(scroll_key.clone(), 0.0, 0.0);
                },
            )
        };
        let (back, forward) = if rtl {
            (&shell::icons::FORWARD, &shell::icons::BACK)
        } else {
            (&shell::icons::BACK, &shell::icons::FORWARD)
        };
        controls.extend([
            IconButton::action(back, spec.previous_label)
                .profile(IconButtonProfile::Toolbar)
                .disabled(paged.page == 0)
                .on_press_tx(step(false))
                .key(spec.previous_key)
                .build(),
            form_controls::field_description(&catalogue::format(
                locale(),
                "toolCall.permission.diff.page",
                &[
                    ("page", &(paged.page + 1).to_string()),
                    ("total", &paged.starts.len().to_string()),
                ],
            ))
            .role("status"),
            IconButton::action(forward, spec.next_label)
                .profile(IconButtonProfile::Toolbar)
                .disabled(paged.page + 1 == paged.starts.len())
                .on_press_tx(step(true))
                .key(spec.next_key)
                .build(),
        ]);
    }
    let mut body = col().full_width().separate(Space::Xs);
    if !paged.can_approve() {
        body = body.child(form_controls::field_description(t(
            "toolCall.permission.diff.reviewRequired",
        )));
    }
    let status = match paged.copy.get().status {
        CopyStatus::Copied => Some("markdown.codeBlock.copy.copied"),
        CopyStatus::Failed => Some("messageSection.quote.copyFailed"),
        _ => None,
    };
    if let Some(status) = status {
        body = body.child(form_controls::field_description(t(status)).role("status"));
    }
    let page_source = tool_card::search_code(paged.page_text(source), "", false, true, None);
    let body = body.child(
        tool_card::readable_tool_pane(page_source, true, spec.title, max_height)
            .key(source_key)
            .hover_scrollbar(),
    );
    transcript::diff_frame(spec.heading, Some(spec.title), controls, body)
}

pub(super) fn view(
    agent: &super::Ui,
    scope: &Rc<()>,
    permission: &Permission,
    pane_max_h: f32,
) -> Option<El> {
    let diff = permission.diff.as_ref()?;
    if permission.detail.is_some() && !guarded_detail_visible(agent, permission) {
        return None;
    }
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
    let paged = agent
        .permission_reviews
        .get(&permission.id)
        .and_then(|review| review.diff.as_ref())?;
    let heading = t("toolCall.permission.requestedDiff.label");
    let label = match path.as_ref().filter(|path| !path.label.is_empty()) {
        Some(path) => catalogue::format(
            locale(),
            "toolCall.permission.requestedDiff.withPath",
            &[("path", &path.label)],
        ),
        None => heading.to_owned(),
    };
    Some(render_paged_frame(
        scope,
        &permission.id,
        permission.target_session(agent.session_id()),
        paged,
        source,
        pane_max_h,
        PagedFrameSpec {
            slot: PagedSlot::Diff,
            heading,
            title: &label,
            copy_label: t("toolCall.diff.copyPatch"),
            previous_label: t("toolCall.permission.diff.previous"),
            next_label: t("toolCall.permission.diff.next"),
            copy_key: "permission-diff-copy",
            previous_key: "permission-diff-previous",
            next_key: "permission-diff-next",
            source_key_prefix: "permission-diff-source-",
        },
    ))
}
