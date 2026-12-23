//! The login entry of this desktop server: one per configuration folder, which is what owns a server.
use std::{path::Path, sync::OnceLock};

use sha2::{Digest, Sha256};

use super::{SERVER_SPEC, Spec};
use crate::{
    fs_util::{node_path::Style, paths::canonical_or_ancestor},
    settings::document::Location,
};

/// The spec of this server's entry, or `None` when its configuration path is not UTF-8.
pub(super) fn current(app: &crate::App) -> Option<Spec> {
    static SPEC: OnceLock<Option<Spec>> = OnceLock::new();
    *SPEC.get_or_init(|| server_spec(&app.settings.location, &Location::resolve(""), |name| std::env::var(name).ok()))
}

fn server_spec(location: &Location, default: &Location, var: impl Fn(&str) -> Option<String>) -> Option<Spec> {
    let set = |name: &str| var(name).filter(|value| !value.is_empty());
    // What a login-started server needs to run like this one. None of it is a secret.
    let mut env: Vec<(&'static str, &'static str)> = Vec::new();
    // The desktop sets `CLI_CONFIG` for the default file too: only another file has to be passed.
    let file = |location: &Location| {
        let name = location.config.file_name().unwrap_or_default().to_string_lossy();
        (identity(&location.base), Style::host().fold(&name))
    };
    if file(location) != file(default) {
        env.push(("CLI_CONFIG", leak(location.config.to_str()?.to_owned())));
    }
    // The desktop's profile identity: it selects where this server keeps its Desktop Voice choices.
    for name in ["CODENOMAD_UPDATE_CHANNEL", "CODENOMAD_PROFILE_CONFIG_IDENTITY"] {
        if let Some(value) = set(name) {
            env.push((name, leak(value)));
        }
    }
    let spec = Spec { env: env.leak(), ..SERVER_SPEC };
    Some(for_folder(spec, &location.base, &default.base))
}

/// `spec` under the names of `folder`'s entry: the default folder keeps them as they are.
pub(super) fn for_folder(spec: Spec, folder: &Path, default: &Path) -> Spec {
    let identity = identity(folder);
    if identity == self::identity(default) {
        return spec;
    }
    let suffix = &format!("{:x}", Sha256::digest(identity.as_bytes()))[..16];
    Spec {
        task_name: leak(format!("{}-{suffix}", SERVER_SPEC.task_name)),
        launcher_name: leak(format!("server-login-launcher-{suffix}.exe")),
        macos_label: leak(format!("{}.{suffix}", SERVER_SPEC.macos_label)),
        systemd_unit: leak(format!("codenomad-server-login-{suffix}.service")),
        ..spec
    }
}

/// The canonical folder, case-folded on Windows. A deleted folder keeps its identity.
fn identity(folder: &Path) -> String {
    // Without its trailing separator; a root keeps its own.
    let folder = folder.components().as_path();
    let real = canonical_or_ancestor(folder).unwrap_or_else(|| folder.to_path_buf());
    let style = Style::host();
    style.fold(&style.normalize(&real.to_string_lossy()))
}

/// Called a bounded number of times per process.
fn leak(text: String) -> &'static str {
    text.leak()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(spec: Spec) -> [&'static str; 4] {
        [spec.task_name, spec.launcher_name, spec.macos_label, spec.systemd_unit]
    }

    #[test]
    fn the_default_folder_keeps_its_names_and_another_folder_gets_its_own() {
        let root = crate::shared::test_dir("login-entry-folders");
        let location = |file: &str| Location::resolve(root.join(file).to_str().unwrap());
        let default = location("défaut/config.yaml");
        let spec = |location: &Location, environment: &[(&str, &str)]| {
            server_spec(location, &default, |name| {
                environment.iter().find(|(key, _)| *key == name).map(|(_, value)| (*value).to_owned())
            })
            .unwrap()
        };

        let plain = spec(&default, &[("CLI_CONFIG", default.config.to_str().unwrap())]);
        assert_eq!(names(plain), names(SERVER_SPEC));
        assert!(plain.env.is_empty() && plain.is_default_folder());
        // Whatever profile runs it, and whichever file of the folder it reads.
        let context = [("CODENOMAD_UPDATE_CHANNEL", "work"), ("CODENOMAD_PROFILE_CONFIG_IDENTITY", "/é x/config.yaml")];
        let work = spec(&default, &context);
        assert_eq!(names(work), names(SERVER_SPEC));
        assert_eq!(work.env, context);
        let other_file = location("défaut/other.yaml");
        assert_eq!(names(spec(&other_file, &[])), names(SERVER_SPEC));
        assert_eq!(spec(&other_file, &[]).env, [("CLI_CONFIG", other_file.config.to_str().unwrap())]);

        let custom = location("Émilie café/config.yaml");
        std::fs::create_dir_all(&custom.base).unwrap();
        let own = spec(&custom, &[]);
        assert!(!own.is_default_folder());
        assert!(names(own).iter().zip(names(SERVER_SPEC)).all(|(a, b)| *a != b));
        assert_eq!(own.env, [("CLI_CONFIG", custom.config.to_str().unwrap())]);
        if cfg!(windows) {
            let upper = Location::resolve(&custom.config.to_str().unwrap().to_uppercase());
            assert_eq!(names(spec(&upper, &[])), names(own));
        }
        assert_eq!(identity(Path::new("relative/folder/")), identity(Path::new("relative/folder")));
        // Once its folder is deleted, the same entry is still the one to remove.
        std::fs::remove_dir_all(&custom.base).unwrap();
        assert_eq!(names(for_folder(SERVER_SPEC, &custom.base, &default.base)), names(own));
        let _ = std::fs::remove_dir_all(&root);
    }
}
