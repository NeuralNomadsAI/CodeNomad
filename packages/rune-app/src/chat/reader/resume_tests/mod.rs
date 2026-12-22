/// The headless frame that applies a deferred trimmed sync and leaves its restore scroll pending.
/// A longer headless step reaches the restore's timer deadline, and Rune delivers the layout
/// reports queued before it at that sub-step, so the restore settles within the same step.
const SYNC_DELIVERY_FRAME: f64 = 0.004;

mod deferred_sync_gestures;
mod manual_scroll_resume;
mod probe_delivery_gestures;
mod rail_and_reversal;
mod replay_diagonal_and_tool_panes;
mod replay_inbox_and_queue;
mod replay_keyboard_navigation;
mod replay_pointer_and_axis;
mod replay_resize;
mod replay_streaming;
mod rotation_and_resize;
mod send_offline;
mod sync_undo_lifecycle;
