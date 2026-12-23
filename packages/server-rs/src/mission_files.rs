//! The files that say whether this server runs the Missions. The plugins and their switches read them too.
use crate::App;

pub const FILE: &str = "missions.sqlite";
/// Present while Missions are switched off: nothing is sent or launched, and agents lose the tools. Holds the reason
/// when the user did not do it.
const OFF: &str = "missions.off";

/// This server runs the Missions, even while their record is not open yet.
pub fn present(app: &App) -> bool {
    app.data.join(FILE).exists()
}

pub fn switched_on(app: &App) -> bool {
    !app.data.join(OFF).exists()
}

pub fn switch(app: &App, on: bool) -> std::io::Result<()> {
    if on { switch_on(app) } else { switch_off(app, "") }
}

pub fn switch_on(app: &App) -> std::io::Result<()> {
    std::fs::remove_file(app.data.join(OFF))
        .or_else(|err| if err.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(err) })
}

pub fn switch_off(app: &App, reason: &str) -> std::io::Result<()> {
    std::fs::write(app.data.join(OFF), reason)
}

pub fn off_reason(app: &App) -> String {
    let reason = std::fs::read_to_string(app.data.join(OFF)).unwrap_or_default();
    if reason.is_empty() { "Missions are switched off".into() } else { reason }
}
