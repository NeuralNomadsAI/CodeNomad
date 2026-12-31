# Native browser (server side): not ported

`server-rs/src/native_browser` (holds, window channels, page diagnostics, tab actions) has no Blood port; only the client contract exists. Unblocked today except for window admission, which needs the auth gate.
