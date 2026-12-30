use std::{fs, io::Write};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::Value;
use tempfile::TempDir;

const MAX_FILE_BYTES: usize = 5 * 1024 * 1024;
const INVALID: &str = "Invalid browser upload data";
const TOO_LARGE: &str = "The selected upload files exceed 5 MiB in total.";
const STAGING_FAILED: &str = "Rune could not prepare temporary upload files.";

fn windows_filename(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end_matches(' ')
        .to_ascii_uppercase();
    let device_number = stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"));
    !name.is_empty()
        && codenomad_client::within_utf16_units(name, 255)
        && !name.ends_with(['.', ' '])
        && !name
            .chars()
            .any(|c| c.is_control() || r#"\/:<>|"?*"#.contains(c))
        && !matches!(
            stem.as_str(),
            "CON" | "NUL" | "PRN" | "AUX" | "CONIN$" | "CONOUT$"
        )
        && !matches!(
            device_number,
            Some("1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
        )
}

pub(super) fn stage(files: &Value) -> Result<(TempDir, Vec<String>), &'static str> {
    let files = files
        .as_array()
        .filter(|files| (1..=8).contains(&files.len()))
        .ok_or(INVALID)?;
    let directory = tempfile::Builder::new()
        .prefix("codenomad-upload-")
        .tempdir()
        .map_err(|_| STAGING_FAILED)?;
    let mut remaining = MAX_FILE_BYTES;
    let mut paths = Vec::with_capacity(files.len());
    for (index, file) in files.iter().enumerate() {
        let name = file["name"]
            .as_str()
            .filter(|name| windows_filename(name))
            .ok_or(
                "This file name cannot be used on Windows. Rename the file before uploading it.",
            )?;
        let data = file["data"].as_str().ok_or(INVALID)?;
        if data.len() > remaining.div_ceil(3) * 4 {
            return Err(TOO_LARGE);
        }
        let bytes = STANDARD.decode(data).map_err(|_| INVALID)?;
        remaining = remaining.checked_sub(bytes.len()).ok_or(TOO_LARGE)?;
        // Different server paths can carry the same basename.
        let slot = directory.path().join(index.to_string());
        fs::create_dir(&slot).map_err(|_| STAGING_FAILED)?;
        let path = slot.join(name);
        fs::File::create_new(&path)
            .and_then(|mut file| file.write_all(&bytes))
            .map_err(|_| STAGING_FAILED)?;
        paths.push(
            path.into_os_string()
                .into_string()
                .map_err(|_| STAGING_FAILED)?,
        );
    }
    Ok((directory, paths))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::path::Path;

    #[test]
    fn stages_original_names_and_bytes_without_collisions_and_removes_them_on_drop() {
        let (directory, paths) = stage(&json!([
            {"name": "CV Révisé.pdf", "data": "YWJj"},
            {"name": "CV Révisé.pdf", "data": "ZA=="}
        ]))
        .unwrap();
        assert_ne!(paths[0], paths[1]);
        for path in &paths {
            assert_eq!(Path::new(path).file_name().unwrap(), "CV Révisé.pdf");
        }
        assert_eq!(fs::read(&paths[0]).unwrap(), b"abc");
        assert_eq!(fs::read(&paths[1]).unwrap(), b"d");
        drop(directory);
        assert!(paths.iter().all(|path| !Path::new(path).exists()));
        for name in [
            "..",
            "../outside",
            r"a\b.pdf",
            "file.pdf:stream",
            "NUL.pdf",
            "LPT¹.txt",
            "cv.pdf.",
        ] {
            assert!(
                stage(&json!([{"name": name, "data": ""}])).is_err(),
                "{name}"
            );
        }
    }
}
