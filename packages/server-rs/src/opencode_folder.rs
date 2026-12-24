//! The global configuration folder of the connected OpenCode, where this server writes files of its own, and the
//! sibling `.codenomad/<root-hash>/` folder, outside what OpenCode watches, for what goes with them. The folder is the
//! one OpenCode reports through `GET /api/config`, never this process's environment.
use std::path::{Component, Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::Shared;

pub async fn of(app: &Shared, endpoint: &crate::opencode::Endpoint) -> Result<PathBuf, String> {
    let directory = crate::opencode::global_config_directory(app, endpoint)
        .await
        .map_err(|err| format!("OpenCode configuration folder unavailable ({})", err.detail()))?;
    if !Path::new(&directory).is_absolute() || directory.contains('\0') {
        return Err("OpenCode did not report an absolute configuration folder".into());
    }
    let folder = PathBuf::from(normalize(&directory));
    if !allowed(&folder) {
        return Err("The OpenCode configuration folder is outside what this server may write".into());
    }
    Ok(folder)
}

/// Test benches confine the folder.
pub fn allowed(folder: &Path) -> bool {
    if crate::bench::checked_fixture_path(folder).is_err() {
        return false;
    }
    let Some(root) = crate::config::opencode_profile_root() else { return true };
    let fold = |path: &Path| {
        let text = path.to_string_lossy().into_owned();
        PathBuf::from(if cfg!(windows) { text.to_lowercase() } else { text })
    };
    let resolved = dunce::canonicalize(folder).unwrap_or_else(|_| folder.to_owned());
    dunce::canonicalize(root).is_ok_and(|root| fold(&resolved).starts_with(fold(&root)))
}

/// Where this server keeps what goes with the files of `folder`, shared by the CodeNomad servers that write there.
pub fn namespace(folder: &Path) -> Result<PathBuf, String> {
    let parent = folder.parent().ok_or("OpenCode configuration folder has no parent")?;
    let text = folder.to_string_lossy();
    let identity = if cfg!(windows) { text.to_lowercase() } else { text.into_owned() };
    let basename = folder.file_name().and_then(|name| name.to_str());
    let sibling = if basename.is_some_and(|name| name.eq_ignore_ascii_case(".codenomad")) {
        ".codenomad-plugins"
    } else {
        ".codenomad"
    };
    let data = parent.join(sibling).join(format!("{:x}", Sha256::digest(identity.as_bytes())));
    crate::bench::checked_fixture_path(&data).map_err(|err| err.to_string())?;
    Ok(data)
}

/// Lexical, keeping a trailing separator: the spelling names the namespace.
fn normalize(raw: &str) -> String {
    let sep = if cfg!(windows) { '\\' } else { '/' };
    let text = if cfg!(windows) { raw.replace('/', "\\") } else { raw.to_owned() };
    let mut out: Vec<String> = Vec::new();
    let mut prefix = String::new();
    for component in Path::new(&text).components() {
        match component {
            Component::Prefix(p) => prefix = p.as_os_str().to_string_lossy().into_owned(),
            Component::RootDir => prefix.push(sep),
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(n) => out.push(n.to_string_lossy().into_owned()),
        }
    }
    let mut joined = prefix + &out.join(&sep.to_string());
    if (text.ends_with(sep)) && !joined.ends_with(sep) {
        joined.push(sep);
    }
    joined
}
