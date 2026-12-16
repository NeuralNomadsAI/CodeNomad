//! Frame size budget and repair hints for dropped frames.
use super::{Input, Result, Sender, State};

// Both relays admit 32 MiB of native routing payload, before the workspace envelope.
pub(super) const FRAME_LIMIT: usize = (32 << 20) + 4096;

pub(super) async fn reread_marked(
    epoch: u64,
    out: &Sender<Input>,
    state: &State,
    inbox_mark: u64,
) -> Result<()> {
    if let Some(signals) = &state.catalogue {
        signals.invalidate_all();
    } else {
        let mark = if inbox_mark > 0 {
            inbox_mark
        } else {
            state.inbox.record_ingress()
        };
        let version = state.bump_version();
        out.send(Input::Hint(epoch, version, mark)).await?;
    }
    Ok(())
}
