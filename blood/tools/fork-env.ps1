# Dot-sourced by what runs blood: puts the release workspace.blood names on PATH, and points it at the
# fork commit package.lock pins (blood/FORK.md).
$forkRepo = (Test-Path R:\) ? 'R:\cn-blood\blood-fork\repo' : "$env:LOCALAPPDATA\cn-blood\blood-fork\repo"
$bloodVersion = [regex]::Match([IO.File]::ReadAllText("$PSScriptRoot\..\workspace.blood"), 'toolchain: "([^"]+)"').Groups[1].Value
# One folder per release, so that worktrees on different ones work side by side; `Blood` is the first installed, 0.0.28.
$bloodHome = "$env:LOCALAPPDATA\Programs\Blood$(if ($bloodVersion -ne '0.0.28') { "-$bloodVersion" })"
if (!(Test-Path "$bloodHome\bin\blood.exe")) { throw "Blood $bloodVersion is not installed in $bloodHome (tools\upgrade.ps1)" }
$env:PATH = "$bloodHome\bin;$env:PATH"

# Blood accepts a locked commit only from a repository whose release tag is that commit: one served
# repository per fork commit, holding that commit alone: cut from the clone at each read, it takes minutes on a busy PC and Blood gives up.
function Use-Fork([string]$Sha) {
    $tag = "v$bloodVersion"
    $served = "$(Split-Path $forkRepo)\served\$Sha.git"
    if (!(Test-Path "$served\refs\tags\$tag")) {
        $from = 'https://github.com/NeuralNomadsAI/blood.git'; $what = $Sha
        if (Test-Path "$forkRepo\.git") {
            if ($Sha -eq (git -C $forkRepo rev-parse --verify -q "$tag^{commit}")) { return }
            git -C $forkRepo update-ref "refs/keep/$Sha" $Sha 2>$null
            if (!$LASTEXITCODE) { $from = $forkRepo; $what = "refs/keep/$Sha" }
        }
        # Made aside: another agent may be making the same one.
        $making = "$served.$PID"
        git init -q --bare $making
        git -C $making fetch -q --depth 1 $from "${what}:refs/tags/$tag"
        if ($LASTEXITCODE) { Remove-Item $making -Recurse -Force; throw "the fork's commit $Sha is neither in $forkRepo nor in the public fork" }
        try { [IO.Directory]::Move($making, $served) } catch { if (!(Test-Path $served)) { throw } }
        if (Test-Path $making) { Remove-Item $making -Recurse -Force }
    }
    $env:BLOOD_PKG_OFFICIAL_REPO = $served
}

# A copy of the sources has no lock until it makes one.
if (Test-Path "$PSScriptRoot\..\package.lock") {
    Use-Fork ([regex]::Match([IO.File]::ReadAllText("$PSScriptRoot\..\package.lock"), 'commit: "([0-9a-f]{40})"').Groups[1].Value)
}
