# The only writer of feat/blood: gathers what land.ps1 queued, checks the batch once, pushes it. A batch that fails is split.
# Runs in its own worktree until R:\cn-blood\queue\stop exists.
$env:GIT_EDITOR = 'false'; $env:GIT_TERMINAL_PROMPT = '0'; $env:CN_LANDING = '1'
Set-Location (Split-Path (Split-Path $PSScriptRoot)); $box = 'R:\cn-blood\queue'; [void](New-Item -ItemType Directory -Force $box)
$one = [Threading.Mutex]::new($false, 'Local\cn-blood-integrate')   # two at once would corrupt the worktree
if (!$one.WaitOne(0)) { 'integrate.ps1 already runs.'; exit 1 }

function Answer($e, $text) {
    [IO.File]::WriteAllText("$box\$($e.name).txt", $text)
    git update-ref -d $e.ref $e.sha 2>$null   # unless the task queued something newer
    "$(Get-Date -Format HH:mm:ss) $($e.name): $(($text -split "`n")[0])"
}
function Land($batch) {
    git checkout -q --detach feat/blood; git reset -q --hard
    $taken = @()
    foreach ($e in $batch) {
        $before = git rev-parse HEAD
        $new = @(git rev-list --reverse --no-merges --right-only --cherry-pick "HEAD...$($e.sha)")
        if (!$new) { Answer $e 'Landed already'; continue }
        git cherry-pick --allow-empty --keep-redundant-commits @new 2>&1 | Out-Null
        if ($LASTEXITCODE) {
            git cherry-pick --abort 2>$null; git reset -q --hard $before
            Answer $e 'Conflict with what landed meanwhile: run land.ps1 again, it rebases and shows it.'; continue
        }
        $taken += $e
    }
    if (!$taken) { return }
    $said = pwsh -NoProfile -File "$PSScriptRoot\bl.ps1" check . 2>&1 | Out-String
    if (!$LASTEXITCODE) {
        git push -q . HEAD:refs/heads/feat/blood 2>$null
        if ($LASTEXITCODE) { Land $taken; return }
        foreach ($e in $taken) { Answer $e "Landed in $(git rev-parse --short HEAD)" }
        $sent = git push -q origin feat/blood 2>&1 | Out-String
        if ($LASTEXITCODE) { "$(Get-Date -Format HH:mm:ss) GITHUB REFUSED THE PUSH: $sent" }
    } elseif ($taken.Count -eq 1) { Answer $taken[0] ("The workspace does not check with your commits:`n" + $said.Substring([math]::Max(0, $said.Length - 6000)))
    } else { $half = [int][math]::Floor($taken.Count / 2); Land $taken[0..($half - 1)]; Land $taken[$half..($taken.Count - 1)] }
}
while (!(Test-Path "$box\stop")) {
    $batch = @(git for-each-ref refs/blood/queue --sort=creatordate --format='%(refname) %(objectname)' | ForEach-Object { $r, $s = $_ -split ' '; @{ ref = $r; sha = $s; name = $r -replace '.*/' } })
    if ($batch) { $t = Get-Date; Land $batch; "$(Get-Date -Format HH:mm:ss) batch of $($batch.Count) in $([int]((Get-Date) - $t).TotalSeconds) s" } else { Start-Sleep 3 }
}