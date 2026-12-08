//! Keep Git's amend, signing and hooks, but qualify the old ref inside its transaction.
use super::{bad, coded, conflict, head_exists, user_command};
use crate::Error;
use axum::http::StatusCode as Status;
use std::{
    fs, io,
    path::{Path, PathBuf},
};

const RESTORE_CONFIG: &str = r#"
if [ "${CN_ORIGINAL_GIT_CONFIG_PARAMETERS+x}" = x ]; then
    export GIT_CONFIG_PARAMETERS="$CN_ORIGINAL_GIT_CONFIG_PARAMETERS"
else
    unset GIT_CONFIG_PARAMETERS
fi
"#;

const CHECK_REF: &str = r#"
input="$CN_AMEND_HOOKS/ref-input"
cat > "$input" || exit 1
if [ ! -f "$CN_AMEND_HOOKS/ref-committed" ]; then
    while read -r old new ref; do
        # Git can publish AUTO_MERGE cleanup in a separate transaction.
        if [ "$ref" = AUTO_MERGE ]; then
            continue
        fi
        if [ "$ref" != "$CN_AMEND_REF" ] || [ "$old" != "$CN_AMEND_HEAD" ]; then
            if [ "$1" = prepared ]; then
                : > "$CN_AMEND_HOOKS/head-conflict"
                exit 1
            fi
        elif [ "$1" = committed ]; then
            : > "$CN_AMEND_HOOKS/ref-committed"
        fi
    done < "$input"
fi
exec < "$input"
"#;

const RUN_ORIGINAL: &str = r#"
hook="$CN_ORIGINAL_HOOKS/${0##*/}"
if [ -x "$hook" ]; then
    exec "$hook" "$@"
fi
"#;

struct Hooks(PathBuf);

impl Drop for Hooks {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn hook(path: &Path, check: &str) -> io::Result<()> {
    fs::write(path, format!("#!/bin/sh\n{RESTORE_CONFIG}{check}{RUN_ORIGINAL}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

pub(super) async fn amend(dir: &Path, data: &Path, head: &str, message: &str) -> Result<(), Error> {
    if !head_exists(dir).await? {
        return Err(bad("Cannot amend without an existing commit"));
    }
    // `git hook run` was introduced after reference-transaction hooks. An
    // installation without this command cannot qualify an atomic amend.
    let hooks_supported = user_command::run(dir, &["hook", "-h"]).await?;
    if !hooks_supported.text().contains("git hook run")
        && !String::from_utf8_lossy(&hooks_supported.err).contains("git hook run")
    {
        return Err(conflict("Installed Git does not support a checked amend"));
    }
    let reference = user_command::run(dir, &["symbolic-ref", "--quiet", "HEAD"]).await?;
    let reference = if reference.code == 1 {
        "HEAD".into()
    } else {
        reference.ok()?.text().trim_end_matches(['\r', '\n']).to_owned()
    };
    let original =
        user_command::run(dir, &["rev-parse", "--path-format=absolute", "--git-path", "hooks"]).await?.ok()?.text();
    let original = original.trim_end_matches(['\r', '\n']);
    let path = data.join(format!("git-amend-{}", uuid::Uuid::new_v4()));
    let prepare = || -> io::Result<Hooks> {
        let builder = fs::DirBuilder::new();
        #[cfg(unix)]
        let builder = {
            use std::os::unix::fs::DirBuilderExt;
            let mut builder = builder;
            builder.mode(0o700);
            builder
        };
        builder.create(&path)?;
        let hooks = Hooks(path.clone());
        hook(&path.join("reference-transaction"), CHECK_REF)?;
        for name in [
            "pre-commit",
            "prepare-commit-msg",
            "commit-msg",
            "post-commit",
            "post-rewrite",
            "post-index-change",
            "fsmonitor-watchman",
        ] {
            if Path::new(original).join(name).is_file() {
                hook(&path.join(name), "")?;
            }
        }
        Ok(hooks)
    };
    let _hooks = prepare().map_err(|_| conflict("Cannot prepare the Git amend transaction"))?;
    let hooks_path = path.to_str().ok_or_else(|| conflict("Invalid Git amend path"))?;
    let config = format!("core.hooksPath={hooks_path}");
    let mut command = user_command::command(dir, &["-c", &config, "commit", "--amend", "-m", message]);
    command
        .env("CN_AMEND_HOOKS", hooks_path)
        .env("CN_AMEND_HEAD", head)
        .env("CN_AMEND_REF", reference)
        .env("CN_ORIGINAL_HOOKS", original);
    if let Some(value) = std::env::var_os("GIT_CONFIG_PARAMETERS") {
        command.env("CN_ORIGINAL_GIT_CONFIG_PARAMETERS", value);
    } else {
        command.env_remove("CN_ORIGINAL_GIT_CONFIG_PARAMETERS");
    }
    let result = user_command::execute(command).await?;
    // Git can reject the old ref under lock before invoking the prepared hook.
    // Qualify that refusal against HEAD so the client also refreshes this case.
    let hook_rejected = path.join("head-conflict").is_file();
    let moved = !hook_rejected
        && result.code != 0
        && user_command::run(dir, &["rev-parse", "--verify", "--quiet", "HEAD"])
            .await
            .is_ok_and(|current| current.code == 1 || current.code == 0 && current.text().trim() != head);
    if hook_rejected || moved {
        return Err(coded(Status::CONFLICT, "HEAD changed", "git_head_changed"));
    }
    result.mutation()
}
