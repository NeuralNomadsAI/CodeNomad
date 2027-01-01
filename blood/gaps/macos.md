# macOS

Not built or run.

- Blood 0.0.30 ships no Intel compiler (its only Mac archive is `macos-arm64`). `--target macos-x64` is cross-compile only, without CI, and linking needs the macOS SDK.
- The test VM (macOS 15.8 on Hyper-V) has no Metal device, and `ui` opens no window without one (`ui_metal_create` in `mac/metal_mac.m`).
- Needed: a Mac with Metal. Apple Silicon builds natively; an Intel Mac runs a cross-build.
