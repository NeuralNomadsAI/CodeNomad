# What journey.ps1 and panels.ps1 share: steps in the trial's window. The caller sets $root, $desktop, $Pictures, $App and, for another server than try.ps1's, $Server.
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
    $time = [Diagnostics.Stopwatch]::StartNew()
    try {
        $note = @(& $do) | Where-Object { $_ -is [string] }
        "ok    $name$(if ($note) { " ($note)" }), $([int]$time.Elapsed.TotalSeconds) s"
    }
    catch {
        $script:failed++
        "FAIL  ${name}: $($_.Exception.Message)"
        try { Shot 'failed' } catch {}
        if ($Needed) { throw 'stop' }
    }
}

# OpenCode's own record: the first server's, or the one whose state folder is given.
function Api([string] $path, [string] $state = "$root\home\.local\state", $body) {
    $service = Get-Content "$state\opencode\service.json" -Raw | ConvertFrom-Json
    $auth = @{ Authorization = 'Basic ' + [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes("opencode:$($service.password)")) }
    $post = if ($body) { @{ Method = 'Post'; ContentType = 'application/json'; Body = (ConvertTo-Json $body -Compress) } } else { @{} }
    (Invoke-RestMethod "$($service.url.TrimEnd('/'))$path" -Headers $auth -TimeoutSec 20 @post).data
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
# try.ps1's inner process owns a Job Object: stopping it stops the server, OpenCode and the application.
function Start-Trial([string[]] $more = @()) {
    if ($Server) { $more += '-Server', "`"$Server`"" }
    New-Item -ItemType Directory $root -Force | Out-Null
    $script:runner = Start-Process (Get-Process -Id $PID).Path -PassThru -WindowStyle Hidden -RedirectStandardOutput "$Pictures\try.log" -RedirectStandardError "$Pictures\try.err" `
        -ArgumentList (@('-NoProfile', '-File', "`"$PSScriptRoot\try.ps1`"", '-Inner', '-Root', "`"$root`"", '-App', "`"$App`"", '-Desktop', $desktop) + $more)
}
function Stop-Trial {
    if ($runner -and !$runner.HasExited) { $runner.Kill(); [void]$runner.WaitForExit(10000) }
    foreach ($log in 'app.log', 'server*.log', 'server*.err', 'opencode*.err') { Copy-Item "$root\$log" $Pictures -ErrorAction SilentlyContinue }
    for ($i = 0; $i -lt 20 -and (Test-Path $root); $i++) { Remove-Item $root -Recurse -Force -ErrorAction SilentlyContinue; Start-Sleep -Milliseconds 500 }
}
# Closes the window and waits until it is back on the same server and profile.
function Restart-App {
    $pid_ = (Read-Trial).pid
    New-Item "$root\again" -ItemType File | Out-Null
    Drive 'window:CodeNomad', 'close' | Out-Null
    Wait-Until 'the application again' { $now = Read-Trial; $now -and $now.pid -ne $pid_ } 90 | Out-Null
    Sign-In
}
function Measure-Idle {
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
