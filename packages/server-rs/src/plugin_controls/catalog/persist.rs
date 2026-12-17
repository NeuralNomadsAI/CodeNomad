//! Atomic on-disk persistence and loading for the last known integration catalog.

use std::path::Path;

use serde_json::{Value, json};

use super::{
    INTEGRATION_CATALOG_MAX_BYTES, KnownCatalog,
    parse::{parse_catalog_value, parse_utf8_json_strip_bom, valid_revision},
};

pub(super) fn load_persisted(path: &Path) -> Option<KnownCatalog> {
    let raw_bytes = std::fs::read(path).ok()?;
    if raw_bytes.len() > INTEGRATION_CATALOG_MAX_BYTES * 2 {
        return None;
    }
    let val: Value = parse_utf8_json_strip_bom(&raw_bytes)?;
    let revision = val.get("revision")?.as_str()?;
    let fetched_at = val.get("fetchedAt")?.as_str()?;
    if !valid_revision(revision) || fetched_at.parse::<jiff::Timestamp>().is_err() {
        return None;
    }
    let catalog_val = val.get("catalog")?;
    let catalog = parse_catalog_value(catalog_val)?;
    Some(KnownCatalog {
        catalog,
        raw_document: catalog_val.clone(),
        fetched_at: fetched_at.to_owned(),
        revision: revision.to_owned(),
    })
}

pub(super) fn persist_catalog(path: &Path, known: &KnownCatalog) {
    let Some(parent) = path.parent() else { return };
    if std::fs::create_dir_all(parent).is_err() {
        return;
    }
    let payload = format!(
        "{}\n",
        json!({
            "version": 1,
            "revision": known.revision,
            "fetchedAt": known.fetched_at,
            "catalog": known.raw_document,
        })
    );
    let tmp = path.with_extension(format!("{}.{}.tmp", std::process::id(), uuid::Uuid::new_v4()));
    let write_res = {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        opts.open(&tmp).and_then(|mut f| std::io::Write::write_all(&mut f, payload.as_bytes()))
    };
    if write_res.is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
    let _ = std::fs::remove_file(&tmp);
}
