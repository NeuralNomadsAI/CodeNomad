//! The files that say whether this server runs the Missions. The plugins and their switches read them too.
use crate::App;

pub const FILE: &str = "missions.sqlite";
/// Present while the user switched Missions off: nothing is sent or launched, and agents lose the tools.
const OFF: &str = "missions.off";

/// This server runs the Missions, even while their record is not open yet.
pub fn present(app: &App) -> bool {
    app.data.join(FILE).exists()
}

pub fn switched_on(app: &App) -> bool {
    !app.data.join(OFF).exists()
}

pub fn switch(app: &App, on: bool) -> std::io::Result<()> {
    let off = app.data.join(OFF);
    if !on {
        return std::fs::File::create(off).map(drop);
    }
    std::fs::remove_file(off).or_else(|err| if err.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(err) })
}
