# The application on a project of 19,200 sessions and 212 checkouts (try-scale.mjs) while ten agents work at once:
# what the window does meanwhile, and how long its thread left a question without an answer, asked from outside.
# Usage: pwsh -NoProfile -File blood\tools\try-scale.ps1 -App <exe> [-Seconds 300] [-Most 50] [-Pictures <folder>]
param(
    [Parameter(Mandatory)] [string] $App, [int] $Seconds = 300, [int] $Most = 50,
    [string] $Pictures = (Join-Path ((Test-Path R:\cn-tmp) ? 'R:\cn-tmp' : [IO.Path]::GetTempPath()) "scale-$(Get-Date -Format yyyyMMdd-HHmmss)"),
    [string] $Server
)
$ErrorActionPreference = 'Stop'
New-Item -ItemType Directory $Pictures -Force | Out-Null
$root = "$Pictures\profile"
$desktop = "cn-scale-$PID"
. "$PSScriptRoot\steps.ps1"
$first = 'First trial session'
Start-Trial '-Fill', "`"$PSScriptRoot\try-scale.mjs`""
try {
    Step 'start' -Needed {
        $script:trial = Wait-Until 'trial' { Read-Trial } 180
        Sign-In
        Wait-Until 'start screen' { Has 'Browse for a folder' } | Out-Null
    }
    Step 'open the project' -Needed {
        Press 'Browse for a folder'
        Press 'trial-repository'
        # Measured while the project opens and its sessions are read.
        $said = (Drive 'window:CodeNomad', 'watch', 'on:Open', 'wait:20000', 'watched').Trim()
        Wait-Until 'its sessions' { Has $first } | Out-Null
        Shot 'open'
        Answers $said $Most
    }
    Step 'start again on the project, agents at work' { Measure-Launch }
    Step "$Seconds s with ten agents, nobody at the window" { Measure-Stall $Seconds $Most }
    # Each act and the three seconds after it.
    foreach ($act in @(
        @('open a conversation', 'on:First trial session'), @('open another', 'on:Second trial session'),
        @('Git and its checkouts', 'on:Git'), @('Files', 'on:Files'), @('Missions', 'on:Missions'), @('Status', 'on:Status'),
        @('the filters', 'on:Search sessions'), @('a search', 'type:queries'), @('the palette', 'key:80+ctrl+shift'), @('a name in it', @('r', 'e', 'v', 'i', 'e', 'w', ' ', '4', '2' | ForEach-Object { "type:$_" }))
    )) {
        Step $act[0] {
            $said = (Drive (@('window:CodeNomad', 'watch') + $act[1] + @('wait:3000', 'watched'))).Trim()
            Shot ($act[0] -replace '\W+', '-')
            Answers $said $Most
        }
    }
    Step 'idle' { Measure-Idle }
} catch {
    if ($_.Exception.Message -ne 'stop') { $script:failed++; "FAIL  $($_.Exception.Message)" }
} finally {
    Stop-Trial
}
"$(if ($script:failed) { "$script:failed failed" } else { 'all passed' }); pictures in $Pictures"
exit [int]($script:failed -gt 0)
