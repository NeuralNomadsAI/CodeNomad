# CodeNomad in Blood

A port of CodeNomad from Rust and Rune to [Blood](https://github.com/anomalyco/blood) and its `ui` package, at the release `workspace.blood` names. The Rust sources in this branch are the reference; they do not change here. What is left to do, in order, is in `.codenomad/BLOOD-TODO.md` of the main checkout, outside Git: the coordinator keeps it, and your report says which of its lines moved.

## Packages

| Folder | Package | Ports |
|---|---|---|
| `client/` | `cn.client` | `crates/codenomad-client` |
| `missions/` | `cn.missions` | `crates/codenomad-missions` |
| `sqlite/` | `cn.sqlite` | the SQLite C library, for OpenCode's live database |
| `host/` | `cn.host` | `crates/codenomad-host-process`, Windows install and notifications, desktop updater |
| `webview/` | `cn.webview` | `crates/codenomad-desktop-webview` |
| `panels/` | `cn.panels` | `crates/codenomad-panel-script` |
| `theme/` | `cn.theme` | `crates/rune-theme-codenomad`: tokens, palettes, controls, translations |
| `richtext/` | `cn.richtext` | selectable text, Markdown, code, diffs, ANSI |
| `server/` | `cn.server` | `packages/server-rs` |
| `app/` | `cn.app` | `packages/rune-app` |

One namespace per area, named after the Rust module: `packages/server-rs/src/git/` becomes `server/git/`, namespace `cn.server.git`. `CONTRACTS.md`, once it exists, holds the shared types and how an area plugs into the server and the application.

## What a port is

- Speed and Blood's own ways come first in the application. What `ui` cannot do well is built in our fork of Blood, or left out with a line in `gaps/` for the user to decide; it is never imitated with a workaround. Controls and layouts follow `ui` and `ui.kit`, except where CodeNomad has a reason to differ.
- Everything is written in Blood: no C, and no library in another language, even where the Rust application uses one. The system itself is called from Blood by an `extern service`. The C still here is being replaced; each file leaves in the commit that lands a proven replacement, never before.
- What Blood lacks or does wrong is added to our fork (`FORK.md`), with a test: as a fix in its package, or as a new package there when any application could use it (JavaScript, speech, sound, notifications, web views). `cn.*` keeps only what is CodeNomad's own.
- Same data, same wire formats, same files on disk, same limits. Read the area's document in `dev-docs/AREAS.md` and the Rust code before writing; do not port from its name or its comments.
- Not a transcription. Drop what only served Rust or Rune, use what `std`, Blood's own packages and `ui` already do (`blood pkg search`, `blood map`), and write short, dense code with few comments.
- The Rust tests are the specification. Port those that state a behaviour, grouped as tables where possible. Skip those that check Rust, Rune or a layout.
- A missing piece is never hidden. No stub that pretends to work: leave the feature out and write one line in `gaps/<area>.md` (what, why, what would unblock it). Limits of Blood itself go there too, with the smallest reproduction on its latest release and the number of its issue at anomalyco/blood. Most are already reported: search first, open and closed. Without one, put `issue wanted` on the line and in your report; the coordinator publishes them (one account, 10 a day, no patch, no link to our fork).

## Linux

apt: `clang-19 lld-19 libicu-dev libwayland-dev libxkbcommon-dev libxkbcommon-x11-dev libx11-dev libxcb1-dev libxcb-randr0-dev libvulkan-dev libfreetype-dev libharfbuzz-dev libfontconfig-dev libdbus-1-dev libgtk-3-dev libwebkit2gtk-4.1-dev`; build with `BLOOD_CC` set to clang-19.  
Beside it: Blood in `/opt/blood-<version>` (`tools/upgrade.ps1` puts it in the WSL distro `blood-build`) and [wgpu-native](https://github.com/gfx-rs/wgpu-native/releases) v29.0.1.1, its headers in `/usr/local/include/webgpu` and its libraries in `/usr/local/lib`.

Build in WSL (`tools/build-linux.sh`, distribution `blood-build`) and try there, on a virtual screen, all it is enough for (`tools/linux-journey.mjs`, `tools/one-linux.sh`,
`tools/linux-real.mjs`). The Ubuntu 24.04 VM is only for what WSL cannot prove: start at login, a graphics card, a real screen and its scaling (`linux-journey.mjs --gnome` runs a real GNOME). Never start
it yourself: say in your report what needs it.

## Rules

- Learn the language first: `blood guide`, then `blood guide` with `language`, `ownership`, `effects`, `traps`, `testing`, `packages` and, for screens, `ui`. The skill is in `%LOCALAPPDATA%\Programs\Blood-<version>\share\blood\skill`. A larger working example, with native code, a window and a worker, is `D:\diskitude-blood\src`.
- Work in your own worktree: `pwsh -NoProfile -File D:\CodeNomad\.codenomad\worktrees\feat-blood\blood\tools\start.ps1 <task>`. Never edit `D:\CodeNomad` itself, another worktree, or a folder another task owns. Never use `git stash`: all worktrees share one list, which also holds Pascal's own work; commit instead.
- Run `blood` only through `blood\tools\bl.ps1` (`check <package folder>`, `test <package folder>`, `test -k <name>`). It keeps memory free for the user. Do not `check .` yourself: landing does it once for everyone. Checks are the shared bottleneck: write a whole module, then check it, and do not start other agents. Never run `cargo`.
- Build with `--dev` to try something: `blood build` alone makes the optimized version, 16 minutes against 4 from nothing, 32 s against 16 after a small change. Use `--release` only to measure speed or for the version given to the user. Rebase often and keep the same worktree: starting again from nothing is what costs.
- `bl.ps1` runs Blood on a desktop nobody sees (`unseen.ps1`), because the tests of `ui` open real windows that took the keyboard from the user. Anything else that starts `blood` or a program with a window does the same: `. unseen.ps1`, then `Start-Unseen <program> <arguments> <folder>`.
- If a test run prints "test verdict cache disabled", fix it first: unchanged tests then run again for everyone. The usual cause is a C file including `<wchar.h>` or `<intrin.h>`, which hold inline assembly; `<stdio.h>`, `<string.h>` and `<stdlib.h>` declare the wide functions. Tests using the real disk, network, C code or tasks always run again: test logic without them where you can.
- `R:\cn-blood\quiet.txt` stops everyone's checks: hold it 5 minutes at most, for comparisons of speed only, and leave 15 minutes before taking it again.
- A test sits through no wait it does not need: on Windows a connect to a closed port takes 2 s (listen on the port, or give a timeout), and a product wait is a field the test shortens.
- Provide `std.tasks.Tasks.Deterministic` only to test interleaving: it puts the whole test on the VM (seconds instead of milliseconds) and out of the cache; otherwise `PoolTasks`.
- Land often, at least after each module that checks and passes its tests: commit, then `pwsh -NoProfile -File blood\tools\land.ps1 <your own folder>`, such as `app\files`. The whole test suite takes minutes and runs apart; if it finds yours broken, you are told. The run can be cut at any time; what has not landed is lost.
- Needing something from another area: use what has landed. Otherwise declare the smallest interface you need in your own area and say so in your report.
- Never touch the user's CodeNomad or OpenCode data, services, ports or windows. Tests use temporary folders and free ports. A window opens only through `D:\opencode_bundles-work\hidden-desktop\launch-hidden.ps1`. Start console programs without a window.
- Run a server program only through `try.ps1`, `compat.ps1` or with an explicit throwaway `--config`, even for `--help`: an older build may open the user's folder.
- A trial of the Rust application always gets its own config and ports, and its server is stopped afterwards: through `try.ps1 -Rust`, or with a throwaway home and a trial server's address in `RUNE_BACKEND`. Without that address it starts a server of its own on the default ports, in front of the user's, which outlives its window; stop that one by its path.
- Any repository rule about compiling is about Rust. Checking and testing Blood is expected.