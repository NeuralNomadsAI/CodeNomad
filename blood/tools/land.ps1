# Lands the commits of this worktree on feat/blood: rebase, check everything, test the named packages, push.
# Usage: pwsh -NoProfile -File blood\tools\land.ps1 <package folder>...
$env:GIT_EDITOR = 'false'; $env:GIT_TERMINAL_PROMPT = '0'
$bl = "$PSScriptRoot\bl.ps1"; Set-Location (Split-Path (Split-Path $PSScriptRoot))
if (git status --porcelain) { 'Commit your changes first.'; exit 1 }
for ($i = 0; $i -lt 8; $i++) {
    git rebase -q feat/blood
    if ($LASTEXITCODE) { 'Rebase conflict: resolve it, git rebase --continue, then run this again.'; exit 1 }
    pwsh -NoProfile -File $bl check .
    if ($LASTEXITCODE) { 'The workspace no longer checks after the rebase.'; exit 1 }
    foreach ($p in $args) { pwsh -NoProfile -File $bl test $p; if ($LASTEXITCODE) { "Tests failed: $p"; exit 1 } }
    git push -q . HEAD:refs/heads/feat/blood 2>$null
    if (!$LASTEXITCODE) { git push -q origin feat/blood 2>$null; "Landed $(git log --oneline -1)"; exit 0 }
}
'Another landing won eight times in a row; run this again.'; exit 1