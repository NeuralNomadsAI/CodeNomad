use crate::history::Result;
use std::path::PathBuf;

pub(super) struct Request {
    pub(super) executable: PathBuf,
    pub(super) root: PathBuf,
    pub(super) profile: String,
    pub(super) persistent: bool,
}

impl Request {
    pub(super) fn parse(
        executable: Option<String>,
        root: Option<String>,
        profile: Option<String>,
        persistent: Option<String>,
    ) -> Option<Result<Self>> {
        if executable.is_none() && root.is_none() && persistent.is_none() {
            return None;
        }
        Some((|| {
            let executable = PathBuf::from(executable.ok_or("missing local server executable")?);
            let root = PathBuf::from(root.ok_or("missing isolated host root")?);
            let profile = crate::host::profile_name(&profile.ok_or("missing trial profile")?)?;
            let persistent = match persistent.as_deref() {
                None | Some("false") => false,
                Some("true") => true,
                _ => return Err("invalid persistent host setting".into()),
            };
            if !executable.is_absolute() || !root.is_absolute() || !profile.starts_with("trial-") {
                return Err("invalid isolated launch settings".into());
            }
            if !executable.is_file() || (!persistent && root.exists()) {
                return Err("local server or isolated root unavailable".into());
            }
            Ok(Self {
                executable,
                root,
                profile,
                persistent,
            })
        })())
    }
}

pub(super) enum BootPlan {
    Isolated(Request),
    Desktop { executable: PathBuf },
}

pub(super) struct BootInputs<'a> {
    pub(super) backend: Option<String>,
    pub(super) server_bin: Option<String>,
    pub(super) host_root: Option<String>,
    pub(super) profile: Option<String>,
    pub(super) persistent: Option<String>,
    pub(super) no_autolaunch: Option<String>,
    pub(super) headless: bool,
    pub(super) args: &'a [String],
    pub(super) current_exe: Option<PathBuf>,
}

fn autolaunch_disabled(no_autolaunch: Option<&str>, headless: bool, args: &[String]) -> bool {
    if headless {
        return true;
    }
    if no_autolaunch.is_some_and(|raw| {
        let trimmed = raw.trim();
        trimmed == "1"
            || trimmed.eq_ignore_ascii_case("true")
            || trimmed.eq_ignore_ascii_case("yes")
    }) {
        return true;
    }
    args.iter().any(|arg| {
        arg == "--snap"
            || arg.starts_with("--snap=")
            || arg == "--tree"
            || arg.starts_with("--tree=")
            || arg == "--scene"
            || arg.starts_with("--scene=")
            || arg == "--test-support-info"
            || arg.starts_with("--gallery-")
            || arg.starts_with("--probe-")
    })
}

pub(super) fn resolve_boot_plan(inputs: BootInputs<'_>) -> Option<Result<BootPlan>> {
    if inputs.backend.is_some() {
        return None;
    }
    if let Some(request) = Request::parse(
        inputs.server_bin,
        inputs.host_root,
        inputs.profile,
        inputs.persistent,
    ) {
        return Some(request.map(BootPlan::Isolated));
    }
    if autolaunch_disabled(
        inputs.no_autolaunch.as_deref(),
        inputs.headless,
        inputs.args,
    ) {
        return None;
    }
    let current_exe = inputs.current_exe?;
    let executable = crate::host::discover_sibling_server(&current_exe)?;
    Some(Ok(BootPlan::Desktop { executable }))
}
