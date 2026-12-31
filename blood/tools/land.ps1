# Lands the commits of this worktree on feat/blood: rebase, test the named packages, hand them to integrate.ps1, wait for its answer.
# Usage: pwsh -NoProfile -File blood\tools\land.ps1 <your own folder, such as app\files>...   integrate.ps1 runs all the others.
$env:GIT_EDITOR = 'false'; $env:GIT_TERMINAL_PROMPT = '0'
Set-Location (Split-Path (Split-Path $PSScriptRoot))
$name = Split-Path $pwd -Leaf; $ref = "refs/blood/queue/$name"; $answer = "R:\cn-blood\queue\$name.txt"
if (git status --porcelain) { 'Commit your changes first.'; exit 1 }
git rebase -q feat/blood
if ($LASTEXITCODE) { 'Rebase conflict: resolve it, git rebase --continue, then run this again.'; exit 1 }
foreach ($p in $args) { pwsh -NoProfile -File "$PSScriptRoot\bl.ps1" test $p; if ($LASTEXITCODE) { "Tests failed: $p"; exit 1 } }
Remove-Item $answer -ErrorAction SilentlyContinue
git update-ref $ref HEAD
& "$PSScriptRoot\trim.ps1"
for ($i = 0; $i -lt 300; $i++) {
    Start-Sleep 3
    if (Test-Path $answer) {
        $text = [IO.File]::ReadAllText($answer); $text
        if (!$text.StartsWith('Landed')) { exit 1 }
        git rebase -q feat/blood; exit 0
    }
}
'Still queued: go on working, it will land without you. The answer will be in ' + $answer; exit 0