# What journey.ps1, panels.ps1, try-losses.ps1 and try-paired.ps1 share: steps in the trial's window. The caller sets $root, $desktop, $Pictures, $App and, for another server than try.ps1's, $Server.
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
function Send([string] $title, [string] $prompt, [string] $window = 'CodeNomad') {
    Press 'Message' 0 $window
    Drive "window:$window", "type:$prompt", 'key:13' | Out-Null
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
# Before sign-in the application speaks the desktop's language; afterwards the trial's server says English.
function Has-Card { (Has 'Server address or link') -or (Has 'Adresse ou lien du serveur') }
function Press-Card([string] $name, [string] $french, [int] $nth = 0) { Press ((Has 'Adresse ou lien du serveur') ? $french : $name) $nth }
function Sign-In {
    Wait-Until 'connect card' { Has-Card } | Out-Null
    Press-Card 'Password' 'Mot de passe' 1
    Drive 'window:CodeNomad', "type:$($script:trial.password)" | Out-Null
    Press-Card 'Connect' 'Se connecter'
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
function Restart-App([scriptblock] $shown = {}) {
    $pid_ = (Read-Trial).pid
    New-Item "$root\again" -ItemType File | Out-Null
    Drive 'window:CodeNomad', 'close' | Out-Null
    Wait-Until 'the application again' { $now = Read-Trial; $now -and $now.pid -ne $pid_ } 90 | Out-Null
    Wait-Until 'connect card' { Has-Card } | Out-Null
    & $shown | Out-Null
    Sign-In
}
function Start-Agents([int] $seconds) {
    Start-Process node -PassThru -WindowStyle Hidden -RedirectStandardOutput "$Pictures\agents.log" -RedirectStandardError "$Pictures\agents.err" `
        -ArgumentList "`"$PSScriptRoot\try-scale.mjs`"", 'work', "`"$root\home\.local\state\opencode\service.json`"", "`"$($script:trial.repository)`"", $seconds
}
# Agents work at once in other conversations: the window must answer all the while, whatever the project's size.
function Measure-Stall([int] $seconds, [int] $most = 50) {
    $work = Start-Agents ($seconds + 3)
    Start-Sleep 2
    $before = (App-Process).TotalProcessorTime; $time = [Diagnostics.Stopwatch]::StartNew()
    $said = "$(Drive 'window:CodeNomad', 'watch', "wait:$($seconds * 1000)", 'watched')".Trim()
    $said += "; {0:n1} % of one core" -f (((App-Process).TotalProcessorTime - $before).TotalMilliseconds / $time.ElapsedMilliseconds * 100)
    [void]$work.WaitForExit(90000)
    if ($work.ExitCode) { throw "the agents: $(Get-Content "$Pictures\agents.err" -Raw)" }
    "$(Answers $said $most); $(Get-Content "$Pictures\agents.log")"
}
# The minute after the application starts again: what the window leaves without an answer, and the processor time.
function Measure-Launch([int] $seconds = 60, [int] $most = 50) {
    $work = Start-Agents ($seconds + 20)
    Restart-App { Drive 'window:CodeNomad', 'watch' }
    $said = "$(Drive 'window:CodeNomad', "wait:$($seconds * 1000)", 'watched')".Trim()
    $spent = (App-Process).TotalProcessorTime.TotalSeconds
    Shot 'launched'
    [void]$work.WaitForExit(90000)
    "$(Answers "$said; $([Math]::Round($spent, 1)) s of processor time" $most)"
}
function Answers([string] $said, [int] $most = 50) {
    if ($said -notmatch 'answers in (\d+)' -or [int]$Matches[1] -gt $most) { throw $said }
    $said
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
# What OpenCode recorded: one line per message with words, its ID and its text, oldest first.
function Recorded([string] $title) {
    $all = Messages $title; [array]::Reverse($all)
    foreach ($m in $all) {
        $text = if ($m.type -eq 'user') { $m.text } elseif ($m.type -eq 'assistant') { ($m.content | Where-Object type -eq 'text' | ForEach-Object text) -join "`n`n" }
        if ($text) { "$($m.id) $text" }
    }
}
# What the window saved of the rows it shows.
function Shown([string] $title) {
    $id = (Session $title).id
    $file = Get-ChildItem "$root\home" -Recurse -Filter 'recent-transcripts-v1.json' -ErrorAction SilentlyContinue | Select-Object -First 1
    if (!$file) { return }
    $saved = Get-Content $file -Raw | ConvertFrom-Json -Depth 20 | Where-Object session -eq $id
    foreach ($r in $saved.rows) { "$($r[0]) $($r[2])" }
}
function Same([string] $title) {
    $script:want = ''; $script:got = ''
    try {
        Wait-Until 'same text' {
            $script:want = (Recorded $title | Select-Object -Last 8) -join "`0"; $script:got = (Shown $title | Select-Object -Last 8) -join "`0"
            $script:want -and $script:want -ceq $script:got
        } 30 | Out-Null
    } catch { Set-Content "$Pictures\recorded.txt" $script:want; Set-Content "$Pictures\shown.txt" $script:got; throw "the window holds another text than OpenCode (recorded.txt, shown.txt)" }
    "$($script:want.Length) characters"
}
# The answer to this prompt, sent once, ends; the window then holds what OpenCode recorded.
function Whole([string] $title, [string] $prompt) {
    Wait-End $title $prompt 'succeeded'
    if (@(Messages $title | Where-Object { $_.type -eq 'user' -and $_.text -eq $prompt }).Count -ne 1) { throw "'$prompt' was sent more than once" }
    Same $title
}
