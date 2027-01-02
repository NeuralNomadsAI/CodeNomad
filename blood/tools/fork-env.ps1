# Dot-sourced by what runs blood: points it at the fork commit package.lock pins (blood/FORK.md).
$forkRepo = (Test-Path R:\) ? 'R:\cn-blood\blood-fork\repo' : "$env:LOCALAPPDATA\cn-blood\blood-fork\repo"

# Blood accepts a locked commit only from a repository whose release tag is that commit: one served
# repository per fork commit, borrowing the clone's objects.
function Use-Fork([string]$Sha) {
    $tag = 'v' + [regex]::Match([IO.File]::ReadAllText("$PSScriptRoot\..\workspace.blood"), 'toolchain: "([^"]+)"').Groups[1].Value
    if (!(Test-Path "$forkRepo\.git")) {
        git init -q $forkRepo
        git -C $forkRepo fetch -q --depth 1 https://github.com/NeuralNomadsAI/blood.git $Sha
        if ($LASTEXITCODE) { Remove-Item $forkRepo -Recurse -Force; return }
    }
    if ($Sha -eq (git -C $forkRepo rev-parse --verify -q "$tag^{commit}")) { return }
    git -C $forkRepo cat-file -e "$Sha^{commit}" 2>$null
    if ($LASTEXITCODE) { return }
    $served = "$(Split-Path $forkRepo)\served\$Sha.git"
    if (!(Test-Path "$served\refs\tags\$tag")) {
        git -C $forkRepo update-ref "refs/keep/$Sha" $Sha
        git init -q --bare $served
        if (Test-Path "$forkRepo\.git\shallow") { Copy-Item "$forkRepo\.git\shallow" $served }
        [IO.File]::WriteAllText("$served\objects\info\alternates", "$($forkRepo -replace '\\','/')/.git/objects`n")
        git -C $served update-ref "refs/tags/$tag" $Sha
    }
    $env:BLOOD_PKG_OFFICIAL_REPO = $served
}

# A copy of the sources has no lock until it makes one.
if (Test-Path "$PSScriptRoot\..\package.lock") {
    Use-Fork ([regex]::Match([IO.File]::ReadAllText("$PSScriptRoot\..\package.lock"), 'commit: "([0-9a-f]{40})"').Groups[1].Value)
}
