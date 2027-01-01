# Starts the move to a Blood release, in a clean worktree: upgrade.ps1 0.0.31. What follows is in blood/FORK.md.
# Installs it beside the others on Windows and in WSL, pins it, applies Blood's own rewrites, locks the
# packages, then lists the notes of each release crossed and the lines of ours that name a fault of Blood.
param([Parameter(Mandatory)][ValidatePattern('^\d+\.\d+\.\d+$')][string]$Version)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$blood = Split-Path $PSScriptRoot
. "$PSScriptRoot\fork-env.ps1"
$old = $bloodVersion
Set-Location $blood
if (git status --porcelain -- .) { throw 'Commit your changes first.' }

$got = "R:\cn-blood\downloads\blood-$Version"
$win = "$env:LOCALAPPDATA\Programs\Blood-$Version"; $zip = "blood-$Version-windows-x86_64.zip"; $tar = "blood-$Version-linux-x86_64.tar.gz"
if (!(Test-Path "$got\done")) {
    gh release download "v$Version" -R anomalyco/blood -D $got --clobber -p $zip -p $tar -p SHA256SUMS.txt
    $sums = Get-Content "$got\SHA256SUMS.txt" -Raw
    foreach ($f in $zip, $tar) {
        if ($sums -notmatch "(?im)^$((Get-FileHash "$got\$f").Hash)\s+\*?(\./)?$([regex]::Escape($f))\s*$") { throw "$f is not the published file" }
    }
    New-Item "$got\done" | Out-Null
}
# Unpacked beside, then renamed: a folder with the final name is always whole.
if (!(Test-Path $win)) {
    Remove-Item "$win.new" -Recurse -Force -ErrorAction SilentlyContinue
    Expand-Archive "$got\$zip" "$win.new"
    Move-Item "$win.new" $win
}
$linux = '/mnt/' + $got.Substring(0, 1).ToLower() + ($got.Substring(2) -replace '\\', '/')
wsl -d blood-build -- bash -c "set -e; [ -d /opt/blood-$Version ] || { rm -rf /opt/blood.new; mkdir /opt/blood.new; tar -xzf $linux/$tar -C /opt/blood.new; mv /opt/blood.new /opt/blood-$Version; }"
git -C $forkRepo fetch -q --depth 1 origin tag "v$Version"

$pin = [IO.File]::ReadAllText("$blood\workspace.blood").Replace("toolchain: `"$old`"", "toolchain: `"$Version`"")
[IO.File]::WriteAllText("$blood\workspace.blood", $pin)
# The release's own packages: a fork commit made for the old one does not build with this compiler.
pwsh -NoProfile -File "$PSScriptRoot\fork.ps1" "v$Version"

# `blood rewrite` refuses Windows, and wants the packages locked first.
git add -u -- .
git -c core.autocrlf=false archive -o "$got\tree.tar" (git write-tree)
wsl -d blood-build -- bash -c @"
set -e; rm -rf /tmp/upgrade; mkdir /tmp/upgrade; cd /tmp/upgrade; tar -xf $linux/tree.tar
export GIT_AUTHOR_NAME=x GIT_AUTHOR_EMAIL=x GIT_COMMITTER_NAME=x GIT_COMMITTER_EMAIL=x
git init -q; git add -A -f; git commit -qm x
export BLOOD_TOOLCHAIN=local
/opt/blood-$Version/blood pkg fetch
/opt/blood-$Version/blood rewrite --to $Version --from $old --apply
git diff --binary > $linux/rewrite.patch
"@.Replace("`r", '')
if ((Get-Item "$got\rewrite.patch").Length) { git apply --directory=blood "$got\rewrite.patch" }

foreach ($tag in gh release list -R anomalyco/blood -L 50 --json tagName -q '.[].tagName') {
    if ([version]$tag.TrimStart('v') -gt [version]$old -and [version]$tag.TrimStart('v') -le [version]$Version) { "`n===== $tag"; gh release view $tag -R anomalyco/blood --json body -q .body }
}
"`n===== Ours that name Blood: still true?"
git grep -n -E "Blood $([regex]::Escape($old))|(Blood|``ui``|compiler) (has no|does not|cannot|can't|lacks|refuses)|anomalyco/blood[ #]+[0-9]" -- . ':!sqlite/vendor'
git status -s
