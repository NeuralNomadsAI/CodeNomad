# Locks this worktree's packages on a commit of the Blood fork, the `join` of its release by default: fork.ps1 [branch or commit].
# `git checkout blood/package.lock` undoes it. See blood/FORK.md.
param($Ref)
. "$PSScriptRoot\fork-env.ps1"
if (!$Ref) { $Ref = "join-$bloodVersion" }
$sha = git -C $forkRepo rev-parse --verify "$Ref^{commit}"
if ($LASTEXITCODE) { exit 1 }
$env:BLOOD_PKG_OFFICIAL_REPO = $null
Use-Fork $sha
$root = Split-Path $PSScriptRoot
$env:BLOOD_CACHE_DIR = 'R:\cn-blood\cache\shared'; $env:BLOOD_CACHE_MAX_GB = '150'
Set-Location $root
blood pkg update
exit $LASTEXITCODE
