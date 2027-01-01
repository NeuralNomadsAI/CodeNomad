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
    & $pwsh -NoProfile -File "$PSScriptRoot\bl.ps1" build cn.app.main.main -o $App *> "$Pictures\build.log"
    if ($LASTEXITCODE) { "FAIL  build (see $Pictures\build.log)"; exit 1 }
    'ok    build'
}

$root = "$Pictures\profile"
$desktop = "cn-journey-$PID"
$script:failed = 0
$script:picture = 0

function Drive([string[]] $commands) { & "$PSScriptRoot\drive.ps1" $desktop @commands }
function Tree([string] $window = 'CodeNomad') { Drive "window:$window", 'tree' }
# Whether an element has this name, or a name starting with it.
function Has([string] $name, [string] $tree = (Tree)) { $tree -match "(?m)^ *\w+ '$([regex]::Escape($name))" }
function Wait-Until([string] $what, [scriptblock] $check, [int] $seconds = 60) {
    $end = [DateTime]::Now.AddSeconds($seconds)
    do {
        if ($runner -and $runner.HasExited) { throw 'the application stopped' }
        $value = & $check
        if ($value) { return $value }
        Start-Sleep -Milliseconds 300
    } while ([DateTime]::Now -lt $end)
    throw "no $what after $seconds s"
}
function Press([string] $name, [int] $nth = 0, [string] $window = 'CodeNomad') {
    Wait-Until "'$name' to press" { (Has $name (Tree $window)) -and (Drive "window:$window", "on:$name#$nth") -notmatch 'NOT FOUND|ERROR' } | Out-Null
}
function Shot([string] $name, [string] $window = 'CodeNomad') {
    $script:picture++
    Drive "window:$window", ('shot:{0}\{1:d2}-{2}.png' -f $Pictures, $script:picture, $name) | Out-Null
}
# A failed step leaves its picture; the next ones still run unless this one was needed by all of them.
function Step([string] $name, [scriptblock] $do, [switch] $Needed) {
    try {
        $note = @(& $do) | Where-Object { $_ -is [string] }
        "ok    $name$(if ($note) { " ($note)" })"
    }
    catch {
        $script:failed++
        "FAIL  ${name}: $($_.Exception.Message)"
        try { Shot 'failed' } catch {}
        if ($Needed) { throw 'stop' }
    }
}

# OpenCode's own record: the first server's, or the one whose state folder is given.
function Api([string] $path, [string] $state = "$root\home\.local\state") {
    $service = Get-Content "$state\opencode\service.json" -Raw | ConvertFrom-Json
    $auth = @{ Authorization = 'Basic ' + [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes("opencode:$($service.password)")) }
    (Invoke-RestMethod "$($service.url.TrimEnd('/'))$path" -Headers $auth -TimeoutSec 20).data
}
function Session([string] $title, [string] $state = "$root\home\.local\state") { Api '/api/session' $state | Where-Object title -eq $title }
function Messages([string] $title, [string] $state = "$root\home\.local\state") { @(Api "/api/session/$((Session $title $state).id)/message?limit=50" $state) }
# Types a prompt and waits until OpenCode has it.
function Send([string] $title, [string] $prompt) {
    Press 'Message'
    Drive 'window:CodeNomad', "type:$prompt", 'key:13' | Out-Null
    Wait-Until "prompt '$prompt' in OpenCode" { Messages $title | Where-Object { $_.type -eq 'user' -and $_.text -eq $prompt } } | Out-Null
}
# The conversation's run after that prompt ended this way, and the window no longer says it works.
function Wait-End([string] $title, [string] $prompt, [string] $outcome) {
    Wait-Until "'$outcome' end of '$prompt'" {
        $all = Messages $title
        $asked = $all | Where-Object { $_.type -eq 'user' -and $_.text -eq $prompt }
        $all | Where-Object { $_.type -eq 'idle' -and $_.time.created -ge $asked.time.created -and $_.outcome -eq $outcome }
    } | Out-Null
    Wait-Until 'window at rest' { !(Has 'Working') } | Out-Null
}
function Sign-In {
    Wait-Until 'connect card' { Has 'Server address or link' } | Out-Null
    Press 'Password' 1
    Drive 'window:CodeNomad', "type:$($script:trial.password)" | Out-Null
    Press 'Connect'
}
function Read-Trial { try { Get-Content "$root\try.json" -Raw -ErrorAction Stop | ConvertFrom-Json } catch {} }
# The application itself: the child of the shell that redirects its output.
function App-Process {
    $child = Get-CimInstance Win32_Process -Filter "ParentProcessId=$((Read-Trial).pid)" | Where-Object ExecutablePath -eq $App
    if ($child) { Get-Process -Id $child.ProcessId }
}

$first = 'First trial session'
$second = 'Second trial session'
# try.ps1's inner process owns a Job Object: stopping it stops the server, OpenCode and the application.
$arguments = '-NoProfile', '-File', "`"$PSScriptRoot\try.ps1`"", '-Inner', '-Root', "`"$root`"", '-App', "`"$App`"", '-Desktop', $desktop, '-Second'
if ($Server) { $arguments += '-Server', "`"$Server`"" }
$runner = Start-Process $pwsh -PassThru -WindowStyle Hidden -RedirectStandardOutput "$Pictures\try.log" -RedirectStandardError "$Pictures\try.err" -ArgumentList $arguments
try {
    New-Item -ItemType Directory $root -Force | Out-Null

    Step 'start the server, OpenCode and the application' -Needed {
        $script:trial = Wait-Until 'trial' { Read-Trial } 180
        Wait-Until 'connect card' { Has 'Server address or link' } | Out-Null
        Shot 'start'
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
        Invoke-RestMethod "$($web.url)/api/auth/login" -Method Post -ContentType 'application/json' -SessionVariable login `
            -Body (@{ username = 'codenomad'; password = $web.password } | ConvertTo-Json) | Out-Null
        if (@(Invoke-RestMethod "$($web.url)/api/workspaces" -WebSession $login).location.directory -notcontains $web.repository) { throw 'the server has no such workspace' }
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
        Press 'Git'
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
        Press 'New tab (Ctrl+N)'
        Press 'Second server'
        Wait-Until 'its sign-in' { Has 'Username' } | Out-Null
        Press 'Password' 1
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
        Press 'trial-repository'
        Wait-Until 'this server''s conversations' { $t = Tree; (Has $first $t) -and !(Has 'Other server session' $t) } | Out-Null
    }
    Step 'idle' {
        Start-Sleep 3
        $app_ = App-Process
        if (!$app_) { throw 'the application is not running' }
        $before = $app_.TotalProcessorTime
        Start-Sleep 10
        $app_.Refresh()
        $cpu = ($app_.TotalProcessorTime - $before).TotalMilliseconds
        "CPU {0:n0} ms in 10 s ({1:n1} % of one core), memory {2:n0} MB working set, {3:n0} MB private" -f `
            $cpu, ($cpu / 100), ($app_.WorkingSet64 / 1MB), ($app_.PrivateMemorySize64 / 1MB)
    }
    Step 'close and reopen on the last conversation' {
        $pid_ = (Read-Trial).pid
        New-Item "$root\again" -ItemType File | Out-Null
        Drive 'window:CodeNomad', 'close' | Out-Null
        Wait-Until 'the application again' { $now = Read-Trial; $now -and $now.pid -ne $pid_ } 90 | Out-Null
        Sign-In
        Wait-Until 'the last conversation' { Has 'shell Read the history' } | Out-Null
        Shot 'reopened'
    }
    Step 'application log' {
        $bad = Get-Content "$root\app.log" | Where-Object { $_ -match 'panic|^\[fatal' } | Select-Object -First 1
        if ($bad) { throw $bad }
    }
} catch {
    if ($_.Exception.Message -ne 'stop') { $script:failed++; "FAIL  journey: $($_.Exception.Message)" }
} finally {
    if (!$runner.HasExited) { $runner.Kill(); [void]$runner.WaitForExit(10000) }
    foreach ($log in 'app.log', 'server*.log', 'opencode*.err') { Copy-Item "$root\$log" $Pictures -ErrorAction SilentlyContinue }
    for ($i = 0; $i -lt 20 -and (Test-Path $root); $i++) { Remove-Item $root -Recurse -Force -ErrorAction SilentlyContinue; Start-Sleep -Milliseconds 500 }
}
"$(if ($script:failed) { "$script:failed failed" } else { 'all passed' }); pictures in $Pictures"
exit [int]($script:failed -gt 0)
