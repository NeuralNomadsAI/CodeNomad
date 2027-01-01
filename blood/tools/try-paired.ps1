# A paired device in the real window on a hidden desktop: paired over HTTPS with a real server, following a real
# subagent, then the server restarted with a renewed certificate, which needs neither a password nor a new link.
# Usage: pwsh -NoProfile -File blood\tools\try-paired.ps1 [-NoBuild] [-Pictures <folder>]
param(
    [switch] $NoBuild,
    [string] $Pictures = "R:\cn-tmp\paired-$(Get-Date -Format yyyyMMdd-HHmmss)",
    [string] $App = 'R:\cn-blood\out\losses-app.exe'
)
$ErrorActionPreference = 'Stop'
New-Item -ItemType Directory $Pictures -Force | Out-Null
if (!$NoBuild) {
    & (Get-Process -Id $PID).Path -NoProfile -File "$PSScriptRoot\bl.ps1" build cn.app.main.main -o $App *> "$Pictures\build.log"
    if ($LASTEXITCODE) { "FAIL  build (see $Pictures\build.log)"; exit 1 }
}
$root = "$Pictures\profile"
$desktop = "cn-paired-$PID"
$first = 'First trial session'
. "$PSScriptRoot\steps.ps1"

try {
    Start-Trial '-Pair'
    Step 'pair over HTTPS and open the repository' -Needed {
        $script:trial = Wait-Until 'trial' { Read-Trial } 180
        $pid_ = $script:trial.pid
        # Opened again on the link, as a click on it does.
        Set-Content "$root\again" $script:trial.pairing
        Wait-Until 'connect card' { Has 'Server address or link' } | Out-Null
        Drive 'window:CodeNomad', 'close' | Out-Null
        Wait-Until 'the application again' { $now = Read-Trial; $now -and $now.pid -ne $pid_ } | Out-Null
        Press 'Browse for a folder'
        Press 'trial-repository'
        Press 'Open'
        Press $first
        Shot 'paired'
    }
    Step 'a prompt and its answer' { Send $first 'a first long answer'; Whole $first 'a first long answer' }
    Step 'a subagent, followed while it works' {
        Send $first 'explore this'
        $child = Wait-Until 'the subagent' { Api '/api/session' | Where-Object parentID -eq (Session $first).id | Select-Object -First 1 }
        # Its row is folded under its parent's.
        Press 'Expand session'
        Press $child.title
        Wait-Until 'its words while it works' { (Has 'Working') -and (Tree) -match 'A slow look' } | Out-Null
        Shot 'subagent'
        # OpenCode says who asks before the prompt itself.
        Whole $child.title (Messages $child.title | Where-Object type -eq 'user').text
        Press $first
        Whole $first 'explore this'
    }
    Step 'the server restarts with a renewed certificate mid-answer' {
        Send $first 'a renewed long answer'
        Start-Sleep 2
        Set-Content "$root\restart" 'renewed'
        $since = [DateTime]::Now
        Whole $first 'a renewed long answer'
        'whole {0:n0} s after the restart' -f ([DateTime]::Now - $since).TotalSeconds
        if (Has 'Server address or link') { throw 'the device was asked to sign in' }
        Send $first 'after the renewal'
        Whole $first 'after the renewal'
        Shot 'renewed'
    }
    Step 'application log' { $bad = Get-Content "$root\app.log" | Where-Object { $_ -match 'panic|trap|^\[fatal' } | Select-Object -First 1; if ($bad) { throw $bad } }
} catch { if ($_.Exception.Message -ne 'stop') { $script:failed++; "FAIL  $($_.Exception.Message)" } }
finally { Stop-Trial }
"$(if ($script:failed) { "$script:failed failed" } else { 'all passed' }); pictures in $Pictures"
exit [int]($script:failed -gt 0)
