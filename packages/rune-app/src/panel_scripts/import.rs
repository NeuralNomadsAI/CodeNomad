use std::{rc::Rc, sync::Arc};

use codenomad_client::{
    Receiver, bounded,
    panel_scripts::{Package, ZIP_BYTES, ZipError},
};
use rune::{Tx, file_dialog::FileHandle};

use super::{Host, ReviewSource, settled};
use crate::{State, platform, strings::t};

type Inspection = Result<(Package, Arc<[u8]>), &'static str>;
const READ_FAILED: &str = "panelExtensions.zip.readFailed";

#[derive(Default)]
pub(super) struct Import {
    picker: Option<Rc<()>>,
    inspecting: Option<Receiver<Inspection>>,
}

impl Import {
    pub(super) fn busy(&self) -> bool {
        self.picker.is_some() || self.inspecting.is_some()
    }
}

pub(super) fn error_key(error: ZipError) -> &'static str {
    match error {
        ZipError::Invalid => "panelExtensions.zip.invalid",
        ZipError::Manifest => "panelExtensions.zip.manifest",
        ZipError::TooLarge => "panelExtensions.zip.tooLarge",
        ZipError::Conflict => "panelExtensions.zip.conflict",
        ZipError::Unavailable => "panelExtensions.error",
    }
}

pub(crate) fn choose_zip(s: &mut State, tx: &mut Tx) {
    let host = &mut s.panel_scripts;
    if !host.can_review() || !host.section_open || !s.status_services.customize.popover_open {
        return;
    }
    host.forget_pending();
    host.error = None;
    let picker = Rc::new(());
    host.import.picker = Some(picker.clone());
    let scope = s.input_scope.clone();
    let title = t("panelExtensions.install");
    let options = rune::file_dialog::FileDialogOptions {
        title: title.into(),
        // Android's picker accepts MIME types; the other hosts accept extensions.
        filters: vec![(
            title.into(),
            vec![if cfg!(target_os = "android") {
                "application/zip".into()
            } else {
                "zip".into()
            }],
        )],
        ..Default::default()
    };
    tx.pick_file(options, move |s: &mut State, result, _| {
        let current = s.current_scope(&scope)
            && s.status_services.customize.popover_open
            && s.panel_scripts.section_open;
        let host = &mut s.panel_scripts;
        if !host
            .import
            .picker
            .as_ref()
            .is_some_and(|active| Rc::ptr_eq(active, &picker))
        {
            return;
        }
        host.import.picker = None;
        if !current {
            return;
        }
        match result {
            Ok(Some(file)) => inspect(host, file, &s.wake),
            Ok(None) => {}
            Err(_) => host.error = Some(READ_FAILED),
        }
    });
}

pub(super) fn inspect(host: &mut Host, file: FileHandle, wake: &codenomad_client::Wake) {
    let Some(backend) = host.backend.clone() else {
        return;
    };
    let ((send, receive), wake) = (bounded(1), wake.clone());
    host.import.inspecting = Some(receive);
    platform::spawn(async move {
        let result = async {
            let bytes = read(file).await?;
            // Dropping the current import before an upload also discards its local bytes.
            if send.is_closed() {
                return Err(READ_FAILED);
            }
            let package = backend
                .inspect_panel_script_zip(&bytes)
                .await
                .map_err(error_key)?;
            Ok((package, bytes))
        }
        .await;
        let _ = send.send(result).await;
        wake();
    });
}

pub(super) fn settle(host: &mut Host) -> bool {
    if host.listing.is_some() || !host.listed {
        return false;
    }
    let Some(result) = host.import.inspecting.as_ref().and_then(settled) else {
        return false;
    };
    host.import.inspecting = None;
    match result {
        Some(Ok((package, bytes))) if !host.list_failed => {
            host.review_package(package, ReviewSource::Zip(bytes))
        }
        Some(Err(error)) => host.error = Some(error),
        _ => host.error = Some("panelExtensions.error"),
    }
    true
}

async fn read(file: FileHandle) -> Result<Arc<[u8]>, &'static str> {
    use crate::{composer::device::Error, platform::device_picker};
    let map_error = |error| match error {
        Error::TooLarge | Error::Limit => error_key(ZipError::TooLarge),
        Error::Unreadable => READ_FAILED,
    };
    #[cfg(target_arch = "wasm32")]
    {
        use wasm_bindgen::JsCast;
        let file = file
            .js_file()
            .and_then(|value| value.dyn_into::<web_sys::File>().ok())
            .ok_or(READ_FAILED)?;
        device_picker::read(&device_picker::Source::File(file), ZIP_BYTES)
            .await
            .map_err(map_error)
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        if let Some(path) = file.path() {
            return device_picker::read(&device_picker::Source::Path(path.to_owned()), ZIP_BYTES)
                .await
                .map_err(map_error);
        }
        tokio::task::spawn_blocking(move || {
            use std::io::Read;
            let mut bytes = Vec::new();
            file.reader()
                .map_err(|_| READ_FAILED)?
                .take(ZIP_BYTES as u64 + 1)
                .read_to_end(&mut bytes)
                .map_err(|_| READ_FAILED)?;
            if bytes.len() > ZIP_BYTES {
                return Err(error_key(ZipError::TooLarge));
            }
            Ok(bytes.into())
        })
        .await
        .map_err(|_| READ_FAILED)?
    }
}
