# An open conversation through what real life does to it, in the real window on a hidden desktop: the stream cut
# mid-answer, the server restarted, OpenCode stalled, the computer asleep, two windows, and switching while it is written.
# After each, the rows the window holds (those it saves for its next start) must equal OpenCode's record.
# Usage: pwsh -NoProfile -File blood\tools\try-losses.ps1 [-NoBuild] [-Pictures <folder>]
param(
    [switch] $NoBuild,
    [string] $Pictures = "R:\cn-tmp\losses-$(Get-Date -Format yyyyMMdd-HHmmss)",
    [string] $Real = 'R:\cn-blood\out\losses-app.exe'
)
$ErrorActionPreference = 'Stop'
New-Item -ItemType Directory $Pictures -Force | Out-Null
if (!$NoBuild) {
    & (Get-Process -Id $PID).Path -NoProfile -File "$PSScriptRoot\bl.ps1" build cn.app.main.main -o $Real *> "$Pictures\build.log"
    if ($LASTEXITCODE) { "FAIL  build (see $Pictures\build.log)"; exit 1 }
}
Add-Type -Namespace Win -Name Proc -MemberDefinition '[DllImport("ntdll.dll")] public static extern int NtSuspendProcess(IntPtr h); [DllImport("ntdll.dll")] public static extern int NtResumeProcess(IntPtr h);'

$root = "$Pictures\profile"
$desktop = "cn-losses-$PID"
$App = "$PSScriptRoot\try-losses.cmd"
$env:CN_NODE = (Get-Command node.exe).Source
$env:CN_REAL_APP = $Real
$first, $second = 'First trial session', 'Second trial session'
. "$PSScriptRoot\steps.ps1"

function Order([string] $what) { Invoke-RestMethod "http://127.0.0.1:$((Get-Content "$root\losses.port" -Raw).Trim())/$what" -Method Post | Out-Null }

try {
    Start-Trial
    Step 'open the repository' -Needed {
        $script:trial = Wait-Until 'trial' { Read-Trial } 180
        Sign-In
        Press 'Browse for a folder'
        Press 'trial-repository'
        Press 'Open'
        Press $first
    }
    Step 'OpenCode stalls for 70 s as a conversation is first read' {
        Api "/api/session/$((Session $second).id)/prompt" -body @{ text = 'written before' } | Out-Null
        Wait-Until 'its answer' { Messages $second | Where-Object type -eq 'idle' } | Out-Null
        $daemon = Get-Process -Id $script:trial.opencode
        [void][Win.Proc]::NtSuspendProcess($daemon.Handle)
        try { Press $second; Start-Sleep 70; Shot 'stalled' } finally { [void][Win.Proc]::NtResumeProcess($daemon.Handle) }
        $since = [DateTime]::Now
        Wait-Until 'the conversation, by itself' { Has 'RUST' } | Out-Null
        'shown {0:n0} s after it answers again' -f ([DateTime]::Now - $since).TotalSeconds
        Same $second; Shot 'answers'
        Press $first
    }
    Step 'nothing lost' { Send $first 'a first long answer'; Whole $first 'a first long answer'; Shot 'whole' }
    Step 'the stream is cut three times mid-answer' {
        Send $first 'a cut long answer'
        foreach ($i in 1..3) { Start-Sleep 3; Order cut }
        Whole $first 'a cut long answer'; Shot 'cut'
    }
    Step 'the server restarts mid-answer, and its password brings everything back' {
        Send $first 'a killed long answer'
        Press 'Message'
        Drive "window:CodeNomad", 'type:not sent yet' | Out-Null
        Start-Sleep 2
        Set-Content "$root\restart" 'server'
        Wait-Until 'sign-in card' { Has 'Server address or link' } | Out-Null
        Shot 'signed-out'
        Press 'Password' 1
        Drive "window:CodeNomad", "type:$($script:trial.password)", 'key:13' | Out-Null
        $since = [DateTime]::Now
        Wait-Until 'card gone' { !(Has 'Server address or link') } | Out-Null
        Whole $first 'a killed long answer'; Shot 'server-back'
        'whole {0:n0} s after signing in' -f ([DateTime]::Now - $since).TotalSeconds
        Press 'Message'
        Drive 'window:CodeNomad', 'key:13' | Out-Null
        Whole $first 'not sent yet'
    }
    Step 'the computer sleeps for a minute mid-answer' {
        Send $first 'a sleeping long answer'
        Start-Sleep 3
        $app_ = Get-Process | Where-Object Path -eq $Real
        [void][Win.Proc]::NtSuspendProcess($app_.Handle)
        Order hold
        Start-Sleep 60
        [void][Win.Proc]::NtResumeProcess($app_.Handle)
        $since = [DateTime]::Now
        Whole $first 'a sleeping long answer'; Shot 'awake'
        'whole {0:n0} s after waking' -f ([DateTime]::Now - $since).TotalSeconds
    }
    Step 'switching conversations while an answer is written' {
        Press $second
        Send $second 'a slow answer to leave'
        foreach ($i in 1..3) { Press $first; Press $second }
        Shot 'switched'
        Press $first
        Send $first 'an answer beside it'
        Press $second
        Whole $second 'a slow answer to leave'
        Press $first; Whole $first 'an answer beside it'
    }
    Step 'two windows on one conversation' {
        $handles = { @((Drive 'list') -split "`n" -match ' CodeNomad ' | ForEach-Object { ($_ -split ' ')[0] }) }
        $one = @(& $handles)[0]
        Drive "window:$one", 'key:78+shift+ctrl' | Out-Null
        $other = Wait-Until 'second window' { & $handles | Where-Object { $_ -ne $one } }
        Press 'trial-repository' 0 $other
        Press $first 0 $other
        Send $first 'a long answer for both' $one
        Start-Sleep 4
        Shot 'one' $one; Shot 'other' $other
        Whole $first 'a long answer for both'
        Send $first 'from the other one' $other
        Whole $first 'from the other one'
        foreach ($w in $one, $other) { Wait-Until 'both windows at rest' { $t = Tree $w; !(Has 'Working' $t) -and (Has 'from the other one' $t) } | Out-Null }
        Shot 'one' $one; Shot 'other' $other
    }
    Step 'application log' { $bad = Get-Content "$root\app.log" | Where-Object { $_ -match 'panic|trap|^\[fatal' } | Select-Object -First 1; if ($bad) { throw $bad } }
} catch { if ($_.Exception.Message -ne 'stop') { $script:failed++; "FAIL  $($_.Exception.Message)" } }
finally { Stop-Trial }
"$(if ($script:failed) { "$script:failed failed" } else { 'all passed' }); pictures in $Pictures"
exit [int]($script:failed -gt 0)
