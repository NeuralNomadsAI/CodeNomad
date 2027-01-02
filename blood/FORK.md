# Our fork of Blood

What Blood lacks is built in the fork, in Blood, or the feature is left out: no workaround in `cn.app`.

- The compiler is official; packages come from our commit, and `tools/fork-env.ps1` points Blood at the one `package.lock` pins.
- So anything under `pkg/` can change or be added (`ui`'s Blood, C and shaders); the compiler and `std` cannot.
- A new package is `pkg/<name>/`; the application declares `Dep { name: "<name>", source: .Blood }` and `fork.ps1` pins its commit and hash in `package.lock`.
- Borrowed code keeps its licence file there, and `pkg/<name>/ORIGIN` names the source, commit and licence. On its branch, commit it unchanged first and each change after: an update is then the upstream difference.
- Clone: `R:\cn-blood\blood-fork\repo`, checked out on `join`. Without it, `fork-env.ps1` fetches the pinned commit from the public fork.
- Public fork: https://github.com/NeuralNomadsAI/blood (remote `published`). `origin` stays Anomaly's, never pushed to. Branches in progress stay local; nothing private in code or messages.
- One branch per new package or per fix, from the release, in its own worktree: `git -C <repo> worktree add ..\<name> -b <name> v0.0.28`.
- A branch brings a test, in a file of its own, that fails without it. Borrowed code keeps its author in the commit.
- Try it: `pwsh -NoProfile -File blood\tools\fork.ps1 <branch>`, then `bl.ps1` as usual.
- A test that writes to the clipboard runs through `R:\cn-blood\blood-fork\station.ps1`: a hidden desktop shares the user's clipboard.
- Ship it, test passing and application tried: `git -C <repo> merge --no-ff <branch>`, run `fork.ps1`, then land the lock with the application's tests and `journey.ps1` passing.
- Windows shaders are compiled ahead: after editing `shaders.hlsl`, `pkg/ui/win/build-dxil.sh` regenerates them (`dxc` is in the Windows SDK).
- Next version: `git rebase --onto vNEW vOLD <branch>` and a new `join`. A subject Blood now does itself is not merged again.
