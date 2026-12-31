# Lands the commits of this worktree on feat/blood: test the named packages, then, one task at a time, rebase, check everything, push.
# Usage: pwsh -NoProfile -File blood\tools\land.ps1 <package folder>...
$env:GIT_EDITOR = 'false'; $env:GIT_TERMINAL_PROMPT = '0'
$bl = "$PSScriptRoot\bl.ps1"; Set-Location (Split-Path (Split-Path $PSScriptRoot))
function Rebase { git rebase -q feat/blood; if ($LASTEXITCODE) { 'Rebase conflict: resolve it, git rebase --continue, then run this again.'; exit 1 } }
if (git status --porcelain) { 'Commit your changes first.'; exit 1 }
Rebase
foreach ($p in $args) { pwsh -NoProfile -File $bl test $p; if ($LASTEXITCODE) { "Tests failed: $p"; exit 1 } }
$turn = [Threading.Mutex]::new($false, 'Local\cn-blood-land')
try { [void]$turn.WaitOne() } catch [Threading.AbandonedMutexException] {}
try {
    $env:CN_LANDING = '1'
    for ($i = 0; $i -lt 4; $i++) {
        Rebase
        pwsh -NoProfile -File $bl check .
        if ($LASTEXITCODE) { 'The workspace no longer checks after the rebase.'; exit 1 }
        git push -q . HEAD:refs/heads/feat/blood 2>$null
        if (!$LASTEXITCODE) { "Landed $(git log --oneline -1)"; break }
    }
    if ($i -eq 4) { 'feat/blood kept moving; run this again.'; exit 1 }
} finally { $turn.ReleaseMutex() }
git push -q origin feat/blood 2>$null
exit 0