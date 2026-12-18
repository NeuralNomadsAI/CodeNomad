use super::*;

#[test]
fn git_read_mutation_and_open_errors_are_localized_without_raw_english_fallbacks() {
    use crate::{
        platform::workspace_open::OpenError,
        strings::{t, with_locale},
    };
    use codenomad_client::git::{GitError, Refusal};

    for lang in ["fr", "en"] {
        with_locale(lang, || {
            let mut owner = ui();
            let tree = owner.tree().unwrap().clone();
            let epoch = owner.tree_epoch;

            owner.read_failed(Lane::Changes, GitError::CheckoutUnavailable.into());
            assert_eq!(
                owner
                    .requests
                    .slot(Lane::Changes)
                    .error
                    .as_ref()
                    .map(GitMessage::localized)
                    .as_deref(),
                Some(t("gitPanel.error.checkoutUnavailable"))
            );

            owner.read_failed(Lane::Changes, GitError::UnconfirmedMutation.into());
            assert_eq!(
                owner
                    .requests
                    .slot(Lane::Changes)
                    .error
                    .as_ref()
                    .map(GitMessage::localized)
                    .as_deref(),
                Some(t("gitPanel.error.unconfirmedMutation"))
            );

            owner.read_failed(Lane::Preview, GitError::OversizedContent.into());
            assert_eq!(
                owner
                    .requests
                    .slot(Lane::Preview)
                    .error
                    .as_ref()
                    .map(GitMessage::localized)
                    .as_deref(),
                Some(t("toolCall.output.tooLarge"))
            );

            owner.read_failed(Lane::Preview, GitError::UnsupportedImageType.into());
            assert_eq!(
                owner
                    .requests
                    .slot(Lane::Preview)
                    .error
                    .as_ref()
                    .map(GitMessage::localized)
                    .as_deref(),
                Some(t("filesPanel.binary"))
            );

            owner.read_failed(Lane::Changes, GitError::InvalidRequest.into());
            assert_eq!(
                owner
                    .requests
                    .slot(Lane::Changes)
                    .error
                    .as_ref()
                    .map(GitMessage::localized)
                    .as_deref(),
                Some(t("settings.info.actions.failed"))
            );

            owner.read_failed(Lane::Changes, GitError::UnexpectedResponse.into());
            assert_eq!(
                owner
                    .requests
                    .slot(Lane::Changes)
                    .error
                    .as_ref()
                    .map(GitMessage::localized)
                    .as_deref(),
                Some(t("settings.info.actions.failed"))
            );

            owner.read_failed(Lane::Changes, "raw English transport failure".into());
            assert_eq!(
                owner
                    .requests
                    .slot(Lane::Changes)
                    .error
                    .as_ref()
                    .map(GitMessage::localized)
                    .as_deref(),
                Some(t("rune.failed"))
            );

            owner.read_failed(
                Lane::Changes,
                Refusal::new(503, Some("git_required".into()), Some("Git missing".into())).into(),
            );
            assert_eq!(
                owner
                    .requests
                    .slot(Lane::Changes)
                    .error
                    .as_ref()
                    .map(GitMessage::localized)
                    .as_deref(),
                Some(t("filesPanel.gitInit.gitRequired"))
            );

            owner.read_failed(
                Lane::Changes,
                Refusal::new(403, None, Some("Custom backend refusal".into())).into(),
            );
            assert_eq!(
                owner
                    .requests
                    .slot(Lane::Changes)
                    .error
                    .as_ref()
                    .map(GitMessage::localized)
                    .as_deref(),
                Some("Custom backend refusal")
            );

            owner.read_failed(Lane::Changes, Refusal::new(502, None, None).into());
            assert_eq!(
                owner
                    .requests
                    .slot(Lane::Changes)
                    .error
                    .as_ref()
                    .map(GitMessage::localized)
                    .as_deref(),
                Some(t("rune.failed"))
            );

            owner.settle_mutation(
                epoch,
                &tree,
                Mutation::Commit {
                    message: "feat: test".into(),
                    draft: "feat: test".into(),
                },
                Err(GitError::UnconfirmedMutation.into()),
            );
            assert_eq!(
                owner
                    .mutation_message
                    .as_ref()
                    .map(|(ok, msg)| (*ok, msg.localized())),
                Some((false, t("gitPanel.error.unconfirmedMutation").into()))
            );

            owner.settle_mutation(
                epoch,
                &tree,
                Mutation::Commit {
                    message: "feat: test".into(),
                    draft: "feat: test".into(),
                },
                Err("raw English commit failure".into()),
            );
            assert_eq!(
                owner
                    .mutation_message
                    .as_ref()
                    .map(|(ok, msg)| (*ok, msg.localized())),
                Some((false, t("instanceShell.gitChanges.commit.error").into()))
            );

            owner.settle_mutation(
                epoch,
                &tree,
                Mutation::Commit {
                    message: "feat: test".into(),
                    draft: "feat: test".into(),
                },
                Err(Refusal::new(422, None, Some("pre-commit hook rejected".into())).into()),
            );
            assert_eq!(
                owner
                    .mutation_message
                    .as_ref()
                    .map(|(ok, msg)| (*ok, msg.localized())),
                Some((false, "pre-commit hook rejected".into()))
            );

            owner.settle_mutation(
                epoch,
                &tree,
                Mutation::Paths(Section::Unstaged, vec!["a.rs".into()], 1),
                Err(GitError::UnconfirmedMutation.into()),
            );
            assert_eq!(
                owner
                    .mutation_message
                    .as_ref()
                    .map(|(ok, msg)| (*ok, msg.localized())),
                Some((false, t("gitPanel.error.unconfirmedMutation").into()))
            );

            owner.settle_mutation(
                epoch,
                &tree,
                Mutation::Init("D:/repo".into()),
                Err(
                    Refusal::new(503, Some("git_required".into()), Some("Git missing".into()))
                        .into(),
                ),
            );
            assert_eq!(
                owner
                    .mutation_message
                    .as_ref()
                    .map(|(ok, msg)| (*ok, msg.localized())),
                Some((false, t("filesPanel.gitInit.gitRequired").into()))
            );

            owner.settle_mutation(
                epoch,
                &tree,
                Mutation::Init("D:/repo".into()),
                Err(GitError::UnconfirmedMutation.into()),
            );
            assert_eq!(
                owner
                    .mutation_message
                    .as_ref()
                    .map(|(ok, msg)| (*ok, msg.localized())),
                Some((
                    false,
                    t("filesPanel.gitInit.error")
                        .replace("{message}", t("gitPanel.error.unconfirmedMutation"))
                ))
            );

            owner.settle_mutation(
                epoch,
                &tree,
                Mutation::Init("D:/repo".into()),
                Err("raw English init transport error".into()),
            );
            assert_eq!(
                owner
                    .mutation_message
                    .as_ref()
                    .map(|(ok, msg)| (*ok, msg.localized())),
                Some((
                    false,
                    t("filesPanel.gitInit.error").replace("{message}", t("rune.failed"))
                ))
            );

            assert_eq!(
                OpenError::CheckoutUnavailable.localized(lang),
                t("gitPanel.error.checkoutUnavailable")
            );
            assert_eq!(
                OpenError::WorktreeChanged.localized(lang),
                t("gitPanel.error.worktreeChanged")
            );
            assert_eq!(
                OpenError::Unavailable.localized(lang),
                t("gitPanel.error.nativeActionsUnavailable")
            );
            assert_eq!(
                OpenError::ConnectionFailed.localized(lang),
                t("rune.failed")
            );
            assert_eq!(
                OpenError::Failed.localized(lang),
                t("settings.info.actions.failed")
            );

            if lang == "fr" {
                assert_ne!(
                    t("gitPanel.error.checkoutUnavailable"),
                    "Selected checkout is unavailable"
                );
                assert_ne!(
                    t("gitPanel.error.unconfirmedMutation"),
                    "Git change was not confirmed"
                );
                assert_ne!(t("gitPanel.error.worktreeChanged"), "Worktree changed");
                assert_ne!(
                    t("gitPanel.error.nativeActionsUnavailable"),
                    "Native workspace actions are unavailable"
                );
                assert_ne!(
                    t("settings.info.actions.failed"),
                    "Could not complete the action. Try again."
                );
            }
        });
    }
}

#[test]
fn stored_git_errors_and_mutation_messages_follow_live_locale_switches() {
    use crate::strings::{t, with_locale};
    use codenomad_client::git::GitError;

    let mut owner = ui();
    let tree = owner.tree().unwrap().clone();
    let epoch = owner.tree_epoch;

    with_locale("en", || {
        owner.read_failed(Lane::Changes, GitError::CheckoutUnavailable.into());
        owner.settle_mutation(
            epoch,
            &tree,
            Mutation::Init("D:/repo".into()),
            Err(GitError::UnexpectedResponse.into()),
        );
        assert_eq!(
            owner
                .requests
                .slot(Lane::Changes)
                .error
                .as_ref()
                .map(GitMessage::localized)
                .as_deref(),
            Some(t("gitPanel.error.checkoutUnavailable"))
        );
        assert_eq!(
            owner
                .mutation_message
                .as_ref()
                .map(|(ok, msg)| (*ok, msg.localized())),
            Some((
                false,
                t("filesPanel.gitInit.error")
                    .replace("{message}", t("settings.info.actions.failed"))
            ))
        );
    });

    with_locale("fr", || {
        let fr_read = owner
            .requests
            .slot(Lane::Changes)
            .error
            .as_ref()
            .map(GitMessage::localized);
        assert_eq!(
            fr_read.as_deref(),
            Some(t("gitPanel.error.checkoutUnavailable"))
        );
        assert_ne!(fr_read.as_deref(), Some("Selected checkout is unavailable"));
        let fr_mutation = owner
            .mutation_message
            .as_ref()
            .map(|(ok, msg)| (*ok, msg.localized()));
        assert_eq!(
            fr_mutation,
            Some((
                false,
                t("filesPanel.gitInit.error")
                    .replace("{message}", t("settings.info.actions.failed"))
            ))
        );
        assert_eq!(
            owner
                .mutation_notice
                .as_ref()
                .map(|(ok, msg)| (*ok, msg.localized())),
            fr_mutation
        );
    });
}
