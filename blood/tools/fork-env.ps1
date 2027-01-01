# Dot-sourced by what runs blood: puts the release workspace.blood names on PATH, and points it at the
# fork commit package.lock pins (blood/FORK.md).
$forkRepo = 'R:\cn-blood\blood-fork\repo'
$bloodVersion = [regex]::Match([IO.File]::ReadAllText("$PSScriptRoot\..\workspace.blood"), 'toolchain: "([^"]+)"').Groups[1].Value
# One folder per release, so that worktrees on different ones work side by side; `Blood` is the first installed, 0.0.28.
$bloodHome = "$env:LOCALAPPDATA\Programs\Blood$(if ($bloodVersion -ne '0.0.28') { "-$bloodVersion" })"
if (!(Test-Path "$bloodHome\bin\blood.exe")) { throw "Blood $bloodVersion is not installed in $bloodHome (tools\upgrade.ps1)" }
$env:PATH = "$bloodHome\bin;$env:PATH"

# Blood accepts a locked commit only from a repository whose release tag is that commit: one served
# repository per fork commit, borrowing the clone's objects.
function Use-Fork([string]$Sha) {
    $tag = "v$bloodVersion"
    if (!(Test-Path $forkRepo) -or $Sha -eq (git -C $forkRepo rev-parse "$tag^{commit}")) { return }
    git -C $forkRepo cat-file -e "$Sha^{commit}" 2>$null
    if ($LASTEXITCODE) { return }
    $served = "$(Split-Path $forkRepo)\served\$Sha.git"
    if (!(Test-Path "$served\refs\tags\$tag")) {
        git -C $forkRepo update-ref "refs/keep/$Sha" $Sha
        git init -q --bare $served
        if (Test-Path "$forkRepo\.git\shallow") { Copy-Item "$forkRepo\.git\shallow" $served }
        # Relative, so that WSL reads it too (build-linux.sh).
        [IO.File]::WriteAllText("$served\objects\info\alternates", "../../../repo/.git/objects`n")
        git -C $served update-ref "refs/tags/$tag" $Sha
    }
    $env:BLOOD_PKG_OFFICIAL_REPO = $served
}

# A copy of the sources has no lock until it makes one.
if (Test-Path "$PSScriptRoot\..\package.lock") {
    Use-Fork ([regex]::Match([IO.File]::ReadAllText("$PSScriptRoot\..\package.lock"), 'commit: "([0-9a-f]{40})"').Groups[1].Value)
}
