# The whole user journey through the application of this branch, on a hidden desktop, before a trial: each step
# is checked in the window's accessibility tree and in what the server or OpenCode recorded, prints one line and
# leaves a picture. Then the CPU over 10 idle seconds and the memory. Exit code 1 when a step failed.
# Usage: pwsh -NoProfile -File blood\tools\journey.ps1 [-NoBuild] [-Pictures <folder>]
param(
    [switch] $NoBuild,
    [string] $Pictures = (Join-Path ((Test-Path R:\cn-tmp) ? 'R:\cn-tmp' : [IO.Path]::GetTempPath()) "journey-$(Get-Date -Format yyyyMMdd-HHmmss)"),
    [string] $App = 'R:\cn-blood\out\journey-app.exe',
    # Another server than try.ps1's, such as the one built from blood\server.
    [string] $Server
)
$ErrorActionPreference = 'Stop'
$pwsh = (Get-Process -Id $PID).Path
New-Item -ItemType Directory $Pictures -Force | Out-Null

if (!$NoBuild) {
    # The same sources as the last build need none.
    $tree = if (!(git -C "$PSScriptRoot\.." status --porcelain -- .)) { git -C $PSScriptRoot rev-parse HEAD:blood }
    if ($tree -and (Test-Path $App) -and $tree -eq (Get-Content "$App.tree" -ErrorAction SilentlyContinue)) { 'ok    build (unchanged)' }
    else {
        $time = [Diagnostics.Stopwatch]::StartNew()
        Remove-Item "$App.tree" -ErrorAction SilentlyContinue
        & $pwsh -NoProfile -File "$PSScriptRoot\bl.ps1" build cn.app.main.main --dev -o $App *> "$Pictures\build.log"
        if ($LASTEXITCODE) { "FAIL  build (see $Pictures\build.log)"; exit 1 }
        if ($tree) { Set-Content "$App.tree" $tree }
        "ok    build, $([int]$time.Elapsed.TotalSeconds) s"
    }
}

$root = "$Pictures\profile"
$desktop = "cn-journey-$PID"
. "$PSScriptRoot\steps.ps1"
function Server-Login {
    $web = $script:trial
    Invoke-RestMethod "$($web.url)/api/auth/login" -Method Post -ContentType 'application/json' -SessionVariable login `
        -Body (@{ username = 'codenomad'; password = $web.password } | ConvertTo-Json) | Out-Null
    $login
}
function Server-Data([string] $path, [hashtable] $patch) {
    $url = "$($script:trial.url)/api/storage/$path"
    if ($patch) { Invoke-RestMethod $url -Method Patch -WebSession (Server-Login) -ContentType 'application/json' -Body ($patch | ConvertTo-Json -Depth 8) }
    else { Invoke-RestMethod $url -WebSession (Server-Login) }
}
# Each file of the server's data folder and its hash; logs and lock files say nothing, and the Missions
# database is the server's alone, which holds it open.
function Server-Files {
    $files = @{}
    foreach ($f in Get-ChildItem "$root\server" -Recurse -File) {
        $name = [IO.Path]::GetRelativePath("$root\server", $f.FullName)
        if ($name -notmatch '^logs\\|^missions\.sqlite|\.lock$') { $files[$name] = (Get-FileHash $f.FullName).Hash }
    }
    $files
}

$first = 'First trial session'
$second = 'Second trial session'
# Until the times are measured, pictures are drawn a second time and compared, as often as a fifth of the time allows: an old one stops the application.
$env:CODENOMAD_DRAW_TWICE = '1'
# Every step at the size of a large project: the first alpha froze on one.
Start-Trial '-Second', '-Fill', "`"$PSScriptRoot\try-scale.mjs`""
try {
    Step 'start the server, OpenCode and the application' -Needed {
        $script:trial = Wait-Until 'trial' { Read-Trial } 180
        Wait-Until 'connect card' { Has-Card } | Out-Null
        Shot 'start'
    }
    # What a newer or another CodeNomad could have saved: members this application does not know must stay.
    Step 'leave unknown data on the server' -Needed {
        Server-Data 'config/ui' @{ zzzJourney = 'kept' } | Out-Null
        $saved = @((Server-Data 'state/ui').remoteServers)
        $saved[0] | Add-Member zzzJourney 'kept'
        Server-Data 'state/ui' @{ zzzJourney = 'kept'; remoteServers = $saved
            recentFolders = @(@{ path = $script:trial.repository; lastAccessed = 1000; zzzJourney = 'kept' }) } | Out-Null
        $script:files = Server-Files
    }
    Step 'sign in' -Needed {
        Sign-In
        Wait-Until 'start screen' { Has 'Browse for a folder' } | Out-Null
        Shot 'signed-in'
    }
    Step 'open the repository' -Needed {
        Press 'Browse for a folder'
        Press 'trial-repository'
        Press 'Open'
        Wait-Until 'both sessions in the sidebar' { $t = Tree; (Has $first $t) -and (Has $second $t) } | Out-Null
        $web = $script:trial
        if (@(Invoke-RestMethod "$($web.url)/api/workspaces" -WebSession (Server-Login)).location.directory -notcontains $web.repository) { throw 'the server has no such workspace' }
        Shot 'repository'
    }
    Step 'send a prompt and see the answer stream' {
        Press $first
        Send $first 'a long answer'
        Wait-Until 'part of the answer while it runs' { $t = Tree; (Has 'Working' $t) -and (Has 'RUST' $t) -and !(Session $first).outcome }
        Shot 'streaming'
        Wait-End $first 'a long answer' 'succeeded'
        Shot 'answered'
    }
    Step 'a prompt that calls a tool' {
        Send $first 'use a tool'
        Wait-Until 'tool card' { Has 'shell Read the history' } | Out-Null
        Press 'Allow Once'
        Wait-End $first 'use a tool' 'succeeded'
        if (!(Messages $first | ForEach-Object content | Where-Object { $_.type -eq 'tool' -and $_.state.status -eq 'completed' })) { throw 'OpenCode has no completed tool call' }
        Shot 'tool'
    }
    Step 'stop a slow answer' {
        Press $second
        Send $second 'a slow long answer'
        Wait-Until 'answer running' { (Has 'Working') -and (Messages $second | Where-Object type -eq 'assistant') } | Out-Null
        Press 'Stop session'
        Wait-End $second 'a slow long answer' 'interrupted'
        Shot 'stopped'
    }
    Step 'switch conversations' {
        Press $first
        Wait-Until "the first conversation's tool card" { Has 'shell Read the history' } | Out-Null
        Press $second
        Wait-Until 'the other conversation' { !(Has 'shell Read the history') } | Out-Null
        Press $first
        Wait-Until "the first conversation again" { Has 'shell Read the history' } | Out-Null
        Shot 'switched'
    }
    Step 'Files' {
        Add-Content "$($script:trial.repository)\README.md" 'Edited during the journey.'
        Set-Content "$($script:trial.repository)\journey-notes.md" 'new file'
        Press 'Files'
        Wait-Until 'both files' { $t = Tree; (Has 'README.md' $t) -and (Has 'journey-notes.md' $t) } | Out-Null
        Shot 'files'
    }
    Step 'Git' {
        if (@(git -C $script:trial.repository status --porcelain).Count -ne 2) { throw 'the repository does not have the two changes' }
        # Git is inside Files, which the step before opened.
        Press 'Changes'
        Wait-Until 'both changes' { $t = Tree; (Has 'Staged Changes' $t) -and (Has 'README.md' $t) -and (Has 'journey-notes.md' $t) } | Out-Null
        Shot 'git'
    }
    Step 'Missions' {
        Press 'Missions'
        Wait-Until 'an open mission map' { Has 'No missions yet' } | Out-Null
        if (!(Test-Path "$root\server\missions.sqlite")) { throw 'the server has no Missions record' }
        Shot 'missions'
    }
    Step 'Settings and back' {
        Press 'Settings (Ctrl+,)'
        Wait-Until 'Settings' { Has 'Settings sections' (Tree 'Settings') } | Out-Null
        Shot 'settings' 'Settings'
        Drive 'window:Settings', 'close' | Out-Null
        Wait-Until 'Settings closed' { (Drive 'list') -notmatch ' Settings ' } | Out-Null
        Wait-Until 'the conversation' { Has 'shell Read the history' } | Out-Null
    }
    Step 'a saved server in a tab of its own' {
        $other = $script:trial.second
        # Whatever fails here, the next steps find the first server's tab in front, as they expect.
        try {
            Press 'New tab (Ctrl+N)'
            Press 'Second server'
            Wait-Until 'its sign-in' { Has 'Username' } | Out-Null
            Press-Card 'Password' 'Mot de passe' 1
            Drive 'window:CodeNomad', "type:$($other.password)" | Out-Null
            Press 'Connect'
            Wait-Until 'admission' { !(Has 'Username') } | Out-Null
            Press 'Browse for a folder'
            Press 'other-repository'
            Press 'Open'
            Press 'Other server session'
            Press 'Message'
            Drive 'window:CodeNomad', 'type:hello other server', 'key:13' | Out-Null
            Wait-Until 'the prompt in the other OpenCode' { Messages 'Other server session' $other.state | Where-Object { $_.type -eq 'user' -and $_.text -eq 'hello other server' } } | Out-Null
            if ((Messages $first) + (Messages $second) | Where-Object text -eq 'hello other server') { throw 'the prompt also reached the first server' }
            Shot 'other-server'
        } catch { Shot 'other-server-failed'; throw } finally { Press 'trial-repository' }
        Wait-Until 'this server''s conversations' { $t = Tree; (Has $first $t) -and !(Has 'Other server session' $t) } | Out-Null
    }
    Step 'close and reopen on the last conversation' {
        Restart-App
        Wait-Until 'the last conversation' { Has 'shell Read the history' } | Out-Null
        Shot 'reopened'
    }
    Step 'reopen the other server''s tab' {
        # The other server's tab came back too, and its host still knows the sign-in.
        Press 'other-repository'
        Wait-Until 'the other server''s conversation' { $t = Tree; (Has 'Other server session' $t) -and (Has 'RUST' $t) -and !(Has 'Username' $t) } | Out-Null
        Shot 'reopened-other'
    }
    Step 'draw each picture once, for the times' {
        Press 'trial-repository'
        New-Item "$root\once" -ItemType File | Out-Null
        Restart-App
        Wait-Until 'the last conversation' { Has 'shell Read the history' } | Out-Null
        # What it reads at start is not rest.
        Start-Sleep 60
    }
    Step 'idle' { Measure-Idle }
    Step 'ten agents at work never hold the window' { Measure-Stall 12 }
    # A second Rust window would add recent folders, per-folder records, permission answers, the sign-in of a
    # saved server, the Missions takeover marker and the server's cache of integrations.
    Step 'the server''s data is as a second Rust window would leave it' {
        $config = Server-Data 'config/ui'
        $state = Server-Data 'state/ui'
        $recent = $state.recentFolders | Where-Object path -eq $script:trial.repository
        $other = $state.remoteServers | Where-Object id -eq 'second'
        foreach ($kept in @{ preferences = $config; state = $state; 'recent folder' = $recent; 'saved server' = $other }.GetEnumerator()) {
            if ($kept.Value.zzzJourney -ne 'kept') { throw "the $($kept.Key) lost a member" }
        }
        $after = Server-Files
        $changed = @(foreach ($name in @($script:files.Keys) + @($after.Keys) | Sort-Object -Unique) { if ($script:files[$name] -ne $after[$name]) { $name } })
        $lost = @($script:files.Keys | Where-Object { !$after[$_] })
        $odd = @($changed | Where-Object { $_ -notmatch '^(state\.yaml$|instances\\|permission-receipts\\|remote-server-credentials\.json$|missions-1x\.done$|integrations-catalog\.json$)' })
        if ($lost -or $odd) { throw "removed: $($lost -join ', '); changed: $($odd -join ', ')" }
        "changed: $($changed -join ', ')"
    }
    Step 'application log' {
        $bad = Get-Content "$root\app.log" | Where-Object { $_ -match 'panic|^\[fatal' } | Select-Object -First 1
        if ($bad) { throw $bad }
    }
} catch {
    if ($_.Exception.Message -ne 'stop') { $script:failed++; "FAIL  journey: $($_.Exception.Message)" }
} finally {
    Stop-Trial
}
"$(if ($script:failed) { "$script:failed failed" } else { 'all passed' }); pictures in $Pictures"
exit [int]($script:failed -gt 0)
