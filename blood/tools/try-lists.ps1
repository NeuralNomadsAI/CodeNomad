# How long the session list and its states take to be on screen, on a project of 19,200 sessions and 212 checkouts
# (try-scale.mjs) behind a server whose worktree listing takes 3.7 s (try-slow.mjs): at the first opening of the
# project, then at the next launch, from what was saved. Times are from the press that starts each.
# Usage: pwsh -NoProfile -File blood\tools\try-lists.ps1 -App <exe> [-Pictures <folder>]
param(
    [Parameter(Mandatory)] [string] $App,
    [string] $Pictures = (Join-Path ((Test-Path R:\cn-tmp) ? 'R:\cn-tmp' : [IO.Path]::GetTempPath()) "lists-$(Get-Date -Format yyyyMMdd-HHmmss)"),
    [string] $Server
)
$ErrorActionPreference = 'Stop'
New-Item -ItemType Directory $Pictures -Force | Out-Null
$root = "$Pictures\profile"
$desktop = "cn-lists-$PID"
. "$PSScriptRoot\steps.ps1"

# A root of the opened folder, one of another checkout, the two states set below, and the arrow of a session with others
# under it. A read of the window takes 0.2 to 0.4 s: a time is that of the read which saw the mark, no finer.
$marks = [ordered]@{ 'first rows' = 'First trial session'; 'other checkouts' = 'Fix the flaky test 60'; 'asks' = 'Needs Permission'; 'works' = "'Working"; 'arrows' = 'Expand session' }
# From now, when each mark was first in the window.
function Time-Marks([int] $seconds = 90) {
    $since = [Diagnostics.Stopwatch]::StartNew()
    $at = [ordered]@{}
    while ($at.Count -lt $marks.Count -and $since.Elapsed.TotalSeconds -lt $seconds) {
        $tree = (Tree) -join "`n"
        foreach ($m in $marks.GetEnumerator()) { if (!$at.Contains($m.Key) -and $tree -match $m.Value) { $at[$m.Key] = [int]$since.ElapsedMilliseconds } }
    }
    $at
}
function Prompt-Session([string] $title, [string] $text) { Api "/api/session/$((Session $title).id)/prompt" -body @{ text = $text } | Out-Null }
# The lines of try-slow.mjs for session lists, once none came for twenty seconds (a page can take that long on a busy machine): when each was answered.
function Lists([long] $from) {
    $end = [DateTime]::Now.AddSeconds(180)
    do {
        Start-Sleep 1
        $all = @(Get-Content "$root\slow.log" | ForEach-Object { $a = $_.Split(' '); if ($a[3] -match '^api/session\?' -and [long]$a[0] -ge $from) { [long]$a[0] } })
    } while ([DateTime]::Now -lt $end -and (!$all -or [DateTimeOffset]::Now.ToUnixTimeMilliseconds() - $all[-1] -lt 20000))
    $all
}
function Report([string] $what, $at, [long] $from, [hashtable] $most) {
    $pages = @(Lists $from)
    # How long the window left a question without an answer meanwhile, asked from outside.
    # Every request the application made until its list was whole.
    $asked = @(Get-Content "$root\slow.log" | Where-Object { $at_ = [long]$_.Split(' ')[0]; $at_ -ge $from -and $at_ -le $pages[-1] }).Count
    $answers = "$(Drive 'window:CodeNomad', 'watched')".Trim()
    $said = @($marks.Keys | ForEach-Object { "$_ $($at.Contains($_) ? "$($at[$_]) ms" : 'never')" }) + "whole list $($pages[-1] - $from) ms in $($pages.Count) list requests, $asked requests in all" + $answers
    "$what`: $($said -join ', ')"
    # A run which showed nothing measured nothing.
    if (!$at.Contains('first rows')) { throw "$what`: the list never showed" }
    foreach ($m in $most.GetEnumerator()) {
        $got = if ($m.Key -eq 'whole list') { $pages[-1] - $from } elseif ($at.Contains($m.Key)) { $at[$m.Key] } else { [int]::MaxValue }
        if ($got -gt $m.Value) { throw "$what`: $($m.Key) took more than $($m.Value) ms ($($said -join ', '))" }
    }
}

$more = @('-Fill', "`"$PSScriptRoot\try-scale.mjs`"", '-Slow', '3700')
Start-Trial $more
try {
    Step 'start' -Needed {
        $script:trial = Wait-Until 'trial' { Read-Trial } 180
        Prompt-Session 'First trial session' 'command'
        Sign-In
        Wait-Until 'start screen' { Has 'Browse for a folder' } 120 | Out-Null
        Press 'Browse for a folder'
        Press 'trial-repository'
        Wait-Until 'the folder' { Has 'Open' } | Out-Null
    }
    Step 'open the project' {
        Prompt-Session 'Second trial session' 'slow long answer'
        $from = [DateTimeOffset]::Now.ToUnixTimeMilliseconds()
        Drive 'window:CodeNomad', 'watch', 'on:Open' | Out-Null
        $at = Time-Marks
        Shot 'opened'
        Report 'opened' $at $from @{ 'first rows' = 1500; 'other checkouts' = 3000; 'asks' = 7000; 'works' = 2500; 'arrows' = 5000; 'whole list' = 20000 }
    }
    Step 'the next launch' {
        Wait-Until 'an answer to have ended' { !(Has 'Working') } 90 | Out-Null
        Prompt-Session 'Second trial session' 'slow long answer'
        Start-Sleep 5
        $old = (Read-Trial).pid
        New-Item "$root\again" -ItemType File | Out-Null
        Drive 'window:CodeNomad', 'close' | Out-Null
        Wait-Until 'the application again' { $now = Read-Trial; $now -and $now.pid -ne $old } 90 | Out-Null
        Wait-Until 'connect card' { Has-Card } | Out-Null
        Press-Card 'Password' 'Mot de passe' 1
        Drive 'window:CodeNomad', "type:$($script:trial.password)" | Out-Null
        $from = [DateTimeOffset]::Now.ToUnixTimeMilliseconds()
        Drive 'window:CodeNomad', 'watch' | Out-Null
        Press-Card 'Connect' 'Se connecter'
        $at = Time-Marks
        Shot 'launched'
        # Before the whole list came, unfolding asks for what is under the session.
        Press 'Expand session'
        $under = Wait-Until 'what is under the session to be asked for' { Get-Content "$root\slow.log" | Where-Object { $_ -match 'api/session\?.*parentID=ses_' -and [long]$_.Split(' ')[0] -ge $from } | Select-Object -First 1 } 10
        if ($under.Split(' ')[2] -ne '200') { throw "next launch: unfolding was refused ($under)" }
        Wait-Until 'a session under the unfolded one' { Has 'Look for slow queries 1' } 10 | Out-Null
        Report 'next launch' $at $from @{ 'first rows' = 1000; 'other checkouts' = 1000; 'asks' = 1500; 'works' = 1500; 'arrows' = 1000; 'whole list' = 20000 }
    }
} catch {
    if ($_.Exception.Message -ne 'stop') { $script:failed++; "FAIL  $($_.Exception.Message)" }
} finally {
    Copy-Item "$root\slow.log" $Pictures -ErrorAction SilentlyContinue
    Stop-Trial
}
"$(if ($script:failed) { "$script:failed failed" } else { 'all passed' }); pictures in $Pictures"
exit [int]($script:failed -gt 0)
