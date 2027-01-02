# macOS

Not built or run.

- Blood 0.0.28 ships no Intel compiler (its only Mac archive is `macos-arm64`). `--target macos-x64` is cross-compile only, without CI, and linking needs the macOS SDK.
- The test VM (macOS 15.8 on Hyper-V) has no Metal device, and `ui` opens no window without one (`ui_metal_create` in `mac/metal_mac.m`).
- Needed: a Mac with Metal. Apple Silicon builds natively; an Intel Mac runs a cross-build.

Without a run: the Intel VM compiles the C and Objective-C files with `clang -arch arm64 -c`, and `build --emit ir --target macos-arm64` on any system reports what the Blood refuses.

## The macOS run

`tools/ci-run.ps1` pushes `HEAD` to `ci/blood-macos` once no run waits for a macOS machine, and `.github/workflows/blood-macos.yml` runs it on one Apple Silicon machine, without an Actions cache (the repository's is full).

- The run fetches from [our fork](https://github.com/NeuralNomadsAI/blood) the commit `package.lock` pins: push a new `join` there before locking it.
- At the end: delete the branch `ci/blood-macos`.
