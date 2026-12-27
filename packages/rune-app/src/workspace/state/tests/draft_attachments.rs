use super::*;
use crate::{
    composer::draft::{Attachment, MAX_FILE},
    platform::{block_on, storage::Store},
    transport::{Command, PromptOutcome},
    workspace::persistence::Persistence,
};
use std::{fs, path::PathBuf, sync::Arc};

struct Profile(PathBuf);

impl Profile {
    fn new() -> Self {
        let parent = std::env::temp_dir().join(codenomad_client::http::client_id().unwrap());
        fs::create_dir(&parent).unwrap();
        Self(parent)
    }

    fn open(&self) -> Store {
        block_on(Store::open(self.0.join("rune"))).unwrap()
    }

    fn blobs(&self) -> PathBuf {
        self.0.join("rune/composer-draft-blobs")
    }

    fn save(&self, s: &State) {
        let mut persistence = Persistence::new();
        persistence.store = Some(self.open());
        assert!(persistence.flush(&s.workspace.as_ref().unwrap().snapshot()));
    }

    fn restore(&self) -> State {
        let store = self.open();
        let saved = block_on(store.load_draft_snapshot::<Snapshot>())
            .unwrap()
            .unwrap();
        let mut ui = Ui::new();
        ui.hydrate(saved);
        ui.ready = true;
        let mut s = init();
        s.workspace = Some(ui);
        s.screen = crate::Screen::Launcher(Box::new(crate::launcher::Launcher::fixture()));
        s.draft = TextEdit::new(bound(&mut s, &backend("ses_a")));
        s.show_chat();
        s
    }
}

impl Drop for Profile {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn device(name: &str, mime: &str, bytes: &[u8]) -> Attachment {
    Attachment::Device {
        name: name.into(),
        mime: mime.into(),
        bytes: Arc::from(bytes),
        token: None,
    }
}

fn two_attachments() -> (State, [Attachment; 2]) {
    let mut s = draft_state();
    s.show_chat();
    bound(&mut s, &backend("ses_a"));
    s.draft = TextEdit::new("with two attachments");
    let attachments = [
        device("clipboard.png", "image/png", b"\x89PNG clipboard bytes"),
        device("picked.txt", "text/plain", b"local file bytes"),
    ];
    for attachment in &attachments {
        assert!(s.composer.draft.attach(attachment.clone()));
    }
    capture(&mut s);
    (s, attachments)
}

#[test]
fn native_device_draft_restarts_ready_to_send_and_cleans_up_after_confirmation() {
    let profile = Profile::new();
    let (s, attachments) = two_attachments();
    profile.save(&s);
    drop(s);
    assert_eq!(fs::read_dir(profile.blobs()).unwrap().count(), 2);

    let mut s = profile.restore();
    assert_eq!(s.draft.text, "with two attachments");
    assert_eq!(s.composer.draft.attachments, attachments);
    assert!(!s.composer.attachments_missing);
    s.phase = Phase::Ready;
    s.composer.picker.set_attachments_supported(true);
    let (sender, requests) = bounded(1);
    s.commands = Some(sender);
    let mut rt = runtime(s);
    rt.update(|s, tx| crate::composer::send(s, tx, false));
    let Command::Prompt(prompt) = requests.try_recv().unwrap() else {
        panic!("expected the restored prompt")
    };
    assert_eq!(prompt.files.len(), 2);
    profile.save(&rt.state);
    assert_eq!(fs::read_dir(profile.blobs()).unwrap().count(), 2);

    let id = prompt.id.unwrap();
    crate::composer::acknowledge(&mut rt.state, &id, PromptOutcome::Confirmed(id.clone()));
    capture(&mut rt.state);
    profile.save(&rt.state);
    assert_eq!(fs::read_dir(profile.blobs()).unwrap().count(), 0);
    assert!(profile.restore().composer.draft.attachments.is_empty());
}

#[test]
fn native_device_draft_drops_only_removed_and_expired_payloads() {
    let profile = Profile::new();
    let (mut s, attachments) = two_attachments();
    profile.save(&s);
    s.composer.draft.remove(&mut s.draft, 0);
    capture(&mut s);
    profile.save(&s);
    assert_eq!(fs::read_dir(profile.blobs()).unwrap().count(), 1);
    assert_eq!(
        profile.restore().composer.draft.attachments,
        [attachments[1].clone()]
    );

    let store = profile.open();
    assert!(block_on(store.clear_startup_state()).unwrap().all_ok());
    assert_eq!(fs::read_dir(profile.blobs()).unwrap().count(), 0);
    assert!(
        block_on(store.load_draft_snapshot::<Snapshot>())
            .unwrap()
            .is_none()
    );
}

#[test]
fn native_device_changes_are_saved_even_when_the_draft_text_is_oversized() {
    let profile = Profile::new();
    let (mut s, attachments) = two_attachments();
    profile.save(&s);
    s.draft = TextEdit::new("x".repeat(crate::workspace::MAX_DRAFT + 1));
    s.composer.draft.remove(&mut s.draft, 0);
    let new = device("next.txt", "text/plain", b"new file bytes");
    assert!(s.composer.draft.attach(new.clone()));
    capture(&mut s);
    profile.save(&s);

    let s = profile.restore();
    assert_eq!(s.draft.text, "with two attachments");
    assert_eq!(s.composer.draft.attachments, [attachments[1].clone(), new]);
    assert!(!s.composer.attachments_missing);
    assert_eq!(fs::read_dir(profile.blobs()).unwrap().count(), 2);
}

#[test]
fn unread_attachments_of_an_inactive_conversation_stay_in_the_saved_manifest() {
    use crate::platform::storage::DraftSnapshot;
    let (s, _) = two_attachments();
    let saved = s.workspace.as_ref().unwrap().snapshot();
    let digests = saved.draft_blob_digests();
    assert_eq!(digests.len(), 2);

    // Decoding leaves every blob unread, as when the Web store cannot return it.
    let bytes = crate::workspace::encode(&saved).unwrap();
    let mut ui = Ui::new();
    ui.hydrate(crate::workspace::decode(&bytes).unwrap());
    ui.ready = true;
    let mut s = init();
    s.workspace = Some(ui);
    s.screen = crate::Screen::Launcher(Box::new(crate::launcher::Launcher::fixture()));
    s.draft = TextEdit::new(bound(&mut s, &backend("ses_b")));
    s.show_chat();
    s.draft = TextEdit::new("another conversation");
    capture(&mut s);

    // The store retains exactly these digests after writing the manifest.
    let next = s.workspace.as_ref().unwrap().snapshot();
    assert_eq!(next.draft_blob_digests(), digests);
    assert!(next.draft_blob_payloads().is_empty());
}

#[test]
fn native_missing_or_oversized_blob_preserves_the_other_attachment_and_marks_the_draft() {
    for oversized in [false, true] {
        let profile = Profile::new();
        let (s, attachments) = two_attachments();
        profile.save(&s);
        let digest = codenomad_client::speech::sha256_bytes_hex(b"\x89PNG clipboard bytes");
        let blob = profile.blobs().join(digest);
        if oversized {
            fs::File::create(&blob)
                .unwrap()
                .set_len(MAX_FILE as u64 + 1)
                .unwrap();
        } else {
            fs::remove_file(&blob).unwrap();
        }
        let orphan = profile.blobs().join(".state-crash.tmp");
        fs::write(&orphan, b"interrupted write").unwrap();

        let s = profile.restore();
        assert_eq!(s.draft.text, "with two attachments");
        assert_eq!(s.composer.draft.attachments, [attachments[1].clone()]);
        assert!(s.composer.attachments_missing);
        assert!(!blob.exists());
        assert!(!orphan.exists());
    }
}
