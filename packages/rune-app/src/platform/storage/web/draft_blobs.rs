//! Attachment bytes of the Web store; `web_draft_blobs.js` keeps them per tab.
use super::Store;
use crate::platform::storage::{DraftSnapshot, Payloads, Result, admitted_payloads};
use std::collections::BTreeSet;
use wasm_bindgen::{JsCast, JsValue, prelude::wasm_bindgen};

#[wasm_bindgen(module = "/src/platform/storage/web_draft_blobs.js")]
extern "C" {
    #[wasm_bindgen(catch, js_name = readDraftBlobs)]
    async fn read_blobs(digests: js_sys::Array) -> std::result::Result<JsValue, JsValue>;
    #[wasm_bindgen(catch, js_name = missingDraftBlobs)]
    async fn missing_blobs(digests: js_sys::Array) -> std::result::Result<JsValue, JsValue>;
    #[wasm_bindgen(catch, js_name = writeDraftBlobs)]
    async fn write_blobs(entries: js_sys::Array) -> std::result::Result<JsValue, JsValue>;
    #[wasm_bindgen(catch, js_name = retainDraftBlobs)]
    fn retain_blobs(digests: js_sys::Array) -> std::result::Result<(), JsValue>;
    #[wasm_bindgen(catch, js_name = clearDraftBlobs)]
    fn clear_blobs() -> std::result::Result<(), JsValue>;
    #[wasm_bindgen(catch, js_name = sweepDraftBlobs)]
    fn sweep_blobs() -> std::result::Result<(), JsValue>;
}

fn names(digests: impl IntoIterator<Item = String>) -> js_sys::Array {
    digests.into_iter().map(JsValue::from).collect()
}

/// `None` when the database is unavailable.
async fn read(digests: BTreeSet<String>) -> Option<Payloads> {
    let found = read_blobs(names(digests)).await.ok()?;
    let found = js_sys::Array::from(&found)
        .iter()
        .filter_map(|pair| {
            let pair = js_sys::Array::from(&pair);
            let bytes = pair.get(1).dyn_into::<js_sys::Uint8Array>().ok()?;
            Some((pair.get(0).as_string()?, bytes.to_vec().into()))
        })
        .collect();
    Some(found)
}

/// Stores the blobs this tab does not hold yet, copying only their bytes.
async fn write(blobs: &Payloads, current: impl Fn() -> bool) -> std::result::Result<(), JsValue> {
    if blobs.is_empty() || !current() {
        return Ok(());
    }
    let missing = missing_blobs(names(blobs.keys().cloned())).await?;
    if !current() {
        return Ok(());
    }
    let entries: js_sys::Array = js_sys::Array::from(&missing)
        .iter()
        .filter_map(|digest| {
            let bytes = blobs.get(&digest.as_string()?)?;
            let bytes = js_sys::Uint8Array::from(bytes.as_ref());
            Some(js_sys::Array::of2(&digest, &bytes))
        })
        .collect();
    if entries.length() > 0 {
        write_blobs(entries).await?;
    }
    Ok(())
}

impl Store {
    /// The last save kept its text but the browser refused its attachment bytes.
    pub fn draft_blob_write_failed(&self) -> bool {
        self.staged.blob_failed.get()
    }

    pub(super) fn forget_draft_blobs(&self) {
        self.staged.blob_failed.set(false);
        let _ = clear_blobs();
    }

    pub async fn load_draft_snapshot<S: DraftSnapshot>(&self) -> Result<Option<S>> {
        let Some(bytes) = self.load().await? else {
            let _ = clear_blobs();
            let _ = sweep_blobs();
            return Ok(None);
        };
        let mut snapshot = S::decode_saved(&bytes)?;
        let digests = snapshot.draft_blob_digests();
        let mut available = true;
        if digests.is_empty() {
            let _ = clear_blobs();
        } else {
            let found = read(digests).await;
            available = found.is_some();
            let found = found.unwrap_or_default();
            let payloads = snapshot.admitted_draft_blobs(|digest, limit| {
                found
                    .get(digest)
                    .filter(|bytes| {
                        bytes.len() <= limit
                            && codenomad_client::speech::sha256_bytes_hex(bytes) == digest
                    })
                    .cloned()
            });
            snapshot.attach_draft_blob_bytes(&payloads);
        }
        if available {
            let _ = sweep_blobs();
        }
        Ok(Some(snapshot))
    }

    pub fn start_save_draft_snapshot<S: DraftSnapshot>(
        &self,
        bytes: Vec<u8>,
        payloads: Payloads,
    ) -> impl std::future::Future<Output = Result<bool>> + 'static {
        let generation = self.staged.admit();
        let seq = self.staged.staged_seq.get();
        let store = self.clone();
        async move {
            let generation = generation.ok_or("snapshot store unavailable")?;
            let current = || {
                store.staged.allows(generation)
                    && store.staged.staged_seq.get() == seq
                    && store.staged.payload.borrow().0 == bytes
            };
            if !current() {
                return Ok(false);
            }
            let snapshot = S::decode_saved(&bytes)?;
            let blobs = admitted_payloads(&snapshot, &payloads);
            // A refused blob write (quota, private browsing, wedged database) must
            // not suspend text saves.
            if write(&blobs, &current).await.is_err() {
                if !store.staged.allows(generation) {
                    return Ok(false);
                }
                store.staged.blob_failed.set(true);
                // Typing during a slow failure must not starve the text: save the
                // newest staged snapshot, which is never older than `bytes`.
                let latest = store.staged.payload.borrow().0.clone();
                if latest.is_empty() {
                    return Ok(false);
                }
                store.save_now(&latest)?;
                return Ok(current());
            }
            if !current() {
                return Ok(false);
            }
            store.staged.blob_failed.set(false);
            store.save_now(&bytes)?;
            let _ = retain_blobs(names(snapshot.draft_blob_digests()));
            Ok(true)
        }
    }

    pub fn save_draft_snapshot_exit<S: DraftSnapshot>(
        &self,
        bytes: Vec<u8>,
        payloads: Payloads,
    ) -> Result<()> {
        let snapshot = S::decode_saved(&bytes)?;
        self.save_exit(bytes)?;
        let _ = retain_blobs(names(snapshot.draft_blob_digests()));
        // The manifest is synchronous; the bytes follow while the document lives.
        let blobs = admitted_payloads(&snapshot, &payloads);
        let generation = self.staged.admit();
        let staged = self.staged.clone();
        crate::platform::spawn(async move {
            let current = || generation.is_some_and(|generation| staged.allows(generation));
            let failed = write(&blobs, &current).await.is_err();
            // A clear or a disabled restore meanwhile has reset the flag.
            if current() {
                staged.blob_failed.set(failed);
            }
        });
        Ok(())
    }
}
