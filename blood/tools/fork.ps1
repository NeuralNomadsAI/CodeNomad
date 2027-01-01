# Locks this worktree's packages on a commit of the Blood fork, `join` by default: fork.ps1 [branch or commit].
# `git checkout blood/package.lock` undoes it. See blood/FORK.md.
param($Ref = 'join')
. "$PSScriptRoot\fork-env.ps1"
$sha = git -C $forkRepo rev-parse --verify "$Ref^{commit}"
if ($LASTEXITCODE) { exit 1 }
$env:BLOOD_PKG_OFFICIAL_REPO = $null
Use-Fork $sha
$root = Split-Path $PSScriptRoot
$env:BLOOD_CACHE_DIR = 'R:\cn-blood\cache\' + (Split-Path (Split-Path $root) -Leaf)
Set-Location $root
& "$env:LOCALAPPDATA\Programs\Blood\bin\blood.exe" pkg update
exit $LASTEXITCODE
