# Our fork of Blood

What Blood lacks is built in the fork, in Blood, or the feature is left out: no workaround in `cn.app`.

- The compiler is official; packages and `std` come from our commit, and `tools/fork-env.ps1` points Blood at the one `package.lock` pins.
- So anything under `pkg/` can change or be added (`ui`'s Blood, C and shaders), and `std/`, runtime included: `fork-env.ps1` compiles it once per version (`blood build --std-store`). The compiler cannot, nor what it writes itself into a program: the size of an arena (`__blood_arena_cap`), the program's entry. A change to `std` has every worktree compile again from nothing.
- A new package is `pkg/<name>/`; the application declares `Dep { name: "<name>", source: .Blood }` and `fork.ps1` pins its commit and hash in `package.lock`.
- Borrowed code keeps its licence file there, and `pkg/<name>/ORIGIN` names the source, commit and licence. On its branch, commit it unchanged first and each change after: an update is then the upstream difference.
- Clone: `R:\cn-blood\blood-fork\repo`. Never `git gc` or `prune` it: the repositories it served for 0.0.28 borrow its objects. Without it, `fork-env.ps1` fetches the pinned commit from the public fork.
- Public fork: https://github.com/NeuralNomadsAI/blood (remote `published`). `origin` stays Anomaly's, never pushed to. Branches in progress stay local; nothing private in code or messages.
- One branch per new package or per fix, from the release `workspace.blood` names, in its own worktree: `git -C <repo> worktree add ..\<name> -b 030/<name> v0.0.30` for 0.0.30.
- A branch brings a test, in a file of its own, that fails without it. Borrowed code keeps its author in the commit.
- Try it: `pwsh -NoProfile -File blood\tools\fork.ps1 <branch>`, then `bl.ps1` as usual.
- A test that writes to the clipboard runs through `R:\cn-blood\blood-fork\station.ps1`: a hidden desktop shares the user's clipboard.
- Ship it: rebased on `join-<version>`, test passing and application tried, hand the branch to the session that runs the merge train. It alone merges with `--no-ff` into `join-<version>`, tests, pushes the join and the merged branches to `published` (never with force), then lands the lock with the application's tests and `journey.ps1` passing.
- Windows shaders are compiled ahead: after editing `shaders.hlsl`, `pkg/ui/win/build-dxil.sh` regenerates them (`dxc` is in the Windows SDK).

## Moving to a release

Every release is taken. A worktree uses the one its `workspace.blood` names, each in its own folder (`%LOCALAPPDATA%\Programs\Blood-<version>`; `Blood` is 0.0.28), so nobody else is disturbed before they rebase.

1. In a clean worktree, `pwsh -NoProfile -File blood\tools\upgrade.ps1 <version>`. It installs the release on Windows and in WSL, pins it, applies Blood's rewrites, locks the packages, and prints the release notes and our lines that name a fault of Blood.
2. `bl.ps1 check .`, and correct what the notes call breaking. Then the tests, one folder at a time (`test .` passes the 30 minutes `bl.ps1` allows while nothing is cached), and a release build: `check` accepts code that they refuse.
3. Go through the printed lines: remove each workaround the release makes useless, and correct `gaps/`.
4. Fork: each owner takes their branch over with `git branch 031/<name> 030/<name>` and `git rebase --onto v0.0.31 v0.0.30 031/<name>`. Never rebase another's branch. A subject Blood now does itself is left behind. `join-<new>` starts at the release with the merges the application needs; `fork.ps1` locks it.
5. Compare with the version before, on the same machine and under the same load: `journey.ps1`, `try-scale.ps1`, `cn.app.sizes.main` and `cn.app.sidebar.timing.main`. A loss of speed is explained, or the move waits.
6. Linux: `tools/build-linux.sh` in the WSL distro `blood-build`.
7. Land everything as one move and tell the agents at work: rebase, then `bl.ps1` as usual.
