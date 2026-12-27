//! External file actions belong to the same tab and connection as the reader.
use crate::{State, backend::Backend, platform};
use codenomad_client::{Receiver, Sender, TryRecvError, bounded};
use std::rc::Rc;

pub(super) struct Pending {
    scope: std::rc::Weak<()>,
    source: String,
    result: Receiver<Option<platform::FileCopy>>,
    _cancel: Sender<()>,
}

pub(crate) fn open_copy(s: &mut State, backend: &Backend, directory: String, path: String) -> bool {
    if !super::can_preview_backend(s, backend) {
        return false;
    }
    let Some(ui) = s.files.as_mut() else {
        return false;
    };
    let (send, result) = bounded(1);
    let (cancel, stopped) = bounded(1);
    ui.actions.copies.push(Pending {
        scope: Rc::downgrade(&s.input_scope),
        source: path.clone(),
        result,
        _cancel: cancel,
    });
    let backend = backend.clone();
    let wake = s.wake.clone();
    platform::spawn(async move {
        let download = platform::fetch_copy(&backend, &directory, &path);
        if let Some(result) = platform::reads::cancellable(&stopped, download).await
            && send.try_send(result.ok()).is_ok()
        {
            wake();
        }
    });
    true
}

pub(super) fn poll(s: &mut State, _tx: &mut rune::Tx) -> bool {
    let Some(ui) = s.files.as_mut() else {
        return false;
    };
    let scope = Rc::downgrade(&s.input_scope);
    let mut ready = Vec::new();
    ui.actions.copies.retain(|pending| {
        if !pending.scope.ptr_eq(&scope) {
            return false;
        }
        let result = match pending.result.try_recv() {
            Err(TryRecvError::Empty) => return true,
            other => other.ok().flatten(),
        };
        ready.push((pending.source.clone(), result));
        false
    });
    let changed = !ready.is_empty();
    #[cfg(mobile)]
    let anchor = if ui.reader.target().is_some() {
        "file-rendered-scroll"
    } else {
        "history"
    };
    for (source, file) in ready {
        let Some(file) = file else {
            super::notify_open_failure(s, &source);
            continue;
        };
        #[cfg(target_arch = "wasm32")]
        if platform::download_blob(source.rsplit(['/', '\\']).next().unwrap_or_default(), &file)
            .is_err()
        {
            super::notify_open_failure(s, &source);
        }
        #[cfg(mobile)]
        _tx.share(
            rune::Share::new().file(file),
            anchor,
            move |s: &mut State, result, _| {
                if result.is_err() {
                    super::notify_open_failure(s, &source);
                }
            },
        );
        #[cfg(not(any(mobile, target_arch = "wasm32")))]
        (s.workspace_open.open_local_path_fn())(
            s,
            file.to_string_lossy().into_owned(),
            platform::workspace_open::LocalPathKeep::None,
            None,
        );
    }
    changed
}
