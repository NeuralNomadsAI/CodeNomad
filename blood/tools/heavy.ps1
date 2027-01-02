# Measures an application under heavy use, from outside and on a hidden desktop: a conversation of 2,000 messages with
# long code and 300 tool calls, 500 conversations in the list, ten tabs (heavy-fill.mjs writes them in the isolated
# profile of try.ps1). The same steps and the same meter (heavy-meter.cs) serve the Blood and the Rust application.
# Usage: pwsh -NoProfile -File blood\tools\heavy.ps1 -App EXE -Server EXE [-Rust] [-Large] [-Launches 5] [-Minutes 60] [-Out FILE]
#   -Server    the codenomad-rs.exe both applications talk to: a release build, the same for both
#   -Rust      -App is the Rust application
#   -Large     the main project has 19,197 sessions, 18,893 of them subagents, and 212 checkouts
#   -Minutes   minutes of use replayed, one every four seconds or so, for the memory
#   -Out       a folder for the results and the pictures of each step
# Nothing else builds while it measures speed (quiet.ps1), the replay excepted. Start two of these together: each fills its project, then they take turns.
param(
    [Parameter(Mandatory)] [string] $App, [Parameter(Mandatory)] [string] $Server, [switch] $Rust, [switch] $Large,
    [int] $Launches = 5, [int] $Minutes = 60, [string] $Out = 'R:\cn-tmp\heavy-out'
)
$ErrorActionPreference = 'Stop'
$env:HEAVY_LARGE = $Large ? '1' : ''
$name = $Rust ? 'rust' : 'blood'
$root = "R:\cn-tmp\heavy-$name"; $desk = "cn-heavy-$name"
New-Item -ItemType Directory $Out -Force | Out-Null
# Another run measures there: emptying its folder would spoil it.
if (Get-CimInstance Win32_Process | Where-Object { $_.ProcessId -ne $PID -and $_.CommandLine -match "$([regex]::Escape($root))(\\|`"|\s|$)" }) { throw "$root is in use by another run" }
for ($i = 0; $i -lt 20 -and (Test-Path $root); $i++) { Remove-Item $root -Recurse -Force -ErrorAction SilentlyContinue; Start-Sleep -Milliseconds 500 }
if (Test-Path $root) { throw "$root is still in use: what is left of the run before would be measured" }

Add-Type -AssemblyName System.Drawing.Common, System.Drawing, UIAutomationClient, UIAutomationTypes
$refs = @(Get-ChildItem "$PSHOME\ref\*.dll" | Where-Object Name -ne WindowsBase.dll | ForEach-Object FullName) + @('System.Drawing.Common', 'System.Private.Windows.GdiPlus', 'System.Private.Windows.Core', 'UIAutomationClient', 'UIAutomationTypes', 'WindowsBase' | ForEach-Object { "$PSHOME\$_.dll" } | Where-Object { Test-Path $_ }) | Sort-Object { Split-Path $_ -Leaf } -Unique
Add-Type -ReferencedAssemblies $refs -IgnoreWarnings -TypeDefinition (Get-Content "$PSScriptRoot\heavy-meter.cs" -Raw)

$results = [ordered]@{}
. "$PSScriptRoot\quiet.ps1"
$strip = $Rust ? 'wheel:500,55,480' : 'wheel:500,22,480'
function Note($what, $value) { $results[$what] = $value; "$what`: $value"; "$what`: $value" | Add-Content "$Out\$name.txt" }
function Median($v) { $s = @($v | Sort-Object); [Math]::Round($s[[int][Math]::Floor($s.Count / 2)]) }
function Point($label, $nth = 0) { $at = [Meter]::Find($label, $nth); if (!$at) { [Meter]::Shot("$Out\$name-missing.png"); throw "Nothing named $label (see $name-missing.png)" }; $at }
function Click($at, $quiet = 800) { [Meter]::Settle("click:$at", $quiet, 20000) }
function Mine { Get-Process ([IO.Path]::GetFileNameWithoutExtension($App)) -ErrorAction SilentlyContinue | Where-Object Path -eq $App }
# Windows puts a hidden window on any core. The slow ones of a mixed processor take twice as long: a window in front of
# the user runs on the fast ones, which come first.
function Fast { $p = Mine; if ((Get-CimInstance Win32_Processor).Name -match '14900') { $p | ForEach-Object { $_.ProcessorAffinity = 0xFFFF } } }
function Memory {
    $p = Mine; $gpu = (Get-CimInstance Win32_PerfFormattedData_GPUPerformanceCounters_GPUProcessMemory -ErrorAction SilentlyContinue | Where-Object Name -like "pid_$($p.Id)_*" | Measure-Object DedicatedUsage -Sum).Sum
    "$([int]($p.PrivateMemorySize64 / 1MB)) MB private, $([int]($p.WorkingSet64 / 1MB)) MB in RAM, $([int]($gpu / 1MB)) MB on the GPU, $($p.HandleCount) handles"
}
function Sign-In {
    if ($Rust) { return Click (Point 'Connect|Se connecter') 1500 }
    $null = Click (Point 'Password|Mot de passe' 1) 300; $null = [Meter]::Settle("type:$($trial.password)", 300, 3000)
    [Meter]::Settle('key:13', 1500, 20000)
}
# The user closes the window and starts the application again; the server and the profile stay.
function Again {
    $old = (Mine).Id; Set-Content "$root\again" ''; [Meter]::Send('close')
    for ($i = 0; $i -lt 6000; $i++) { $p = Mine | Where-Object Id -ne $old | Select-Object -First 1; if ($p) { return $p.Id }; if ($i -eq 2000) { Stop-Process -Id $old -Force -ErrorAction SilentlyContinue }; Start-Sleep -Milliseconds 5 }
    throw 'The application did not come back'
}

Remove-Item "$Out\$name.txt" -ErrorAction SilentlyContinue
# The first program of a hidden desktop hosts the language bar, which costs it memory and threads: not ours to count.
$bar = & 'D:\opencode_bundles-work\hidden-desktop\launch-hidden.ps1' -CommandLine "$env:WINDIR\System32\charmap.exe" -Desktop $desk; Start-Sleep 4
$arguments = @('-NoProfile', '-File', "`"$PSScriptRoot\try.ps1`"", '-Keep', '-App', "`"$App`"", '-Server', "`"$Server`"", '-Root', $root, '-Fill', "`"$PSScriptRoot\heavy-fill.mjs`"", '-Desktop', $desk) + $($Rust ? '-Rust' : @())
$job = Start-Process (Get-Process -Id $PID).Path -ArgumentList $arguments -WindowStyle Hidden -PassThru -RedirectStandardOutput "$Out\$name-try.log" -RedirectStandardError "$Out\$name-try.err"
try {
    while (!(Test-Path "$root\try.json")) { if ($job.HasExited) { throw "$(Get-Content "$Out\$name-try.log", "$Out\$name-try.err" -Tail 20)" }; Start-Sleep -Milliseconds 300 }
    $trial = Get-Content "$root\try.json" -Raw | ConvertFrom-Json
    Note 'content' ((Get-Content "$Out\$name-try.log" | Select-String 'tool calls').Line)
    do {
        while (Quiet-Owner) { Start-Sleep -Milliseconds 100 }
        [IO.File]::WriteAllText($quiet, "$PID"); Start-Sleep -Milliseconds 300
    } until ((Quiet-Owner) -eq $PID)
    # What had started ends first.
    for ($i = 0; $i -lt 600 -and (Get-Process blood, clang, lld-link, rustc -ErrorAction SilentlyContinue); $i++) { Start-Sleep 1 }
    $from = Get-Date; Note 'builds still running when it began' @(Get-Process blood, clang, lld-link, rustc -ErrorAction SilentlyContinue).Count
    [Meter]::Open($desk); $null = [Meter]::Attach((Mine).Id, 20000); Fast; [Meter]::Resize(1400, 900); $null = [Meter]::Settle('', 1500, 15000)
    Note 'memory on the sign-in screen' (Memory)
    [Meter]::Ask(); $null = Sign-In; $rest = [Meter]::Rest(120000)
    Note 'first sign-in: until the application rests, ms' $rest; Note 'first sign-in: longest without an answer, then in total, ms' ([Meter]::Answers() -join ' / ')
    if ($Rust) {
        # Blood opens what the server has open; here each project comes from the start screen.
        for ($i = 0; $i -lt 10; $i++) {
            if ($i) { $null = Click (Point 'New tab') 600 }
            if ($i -gt 6) { 1..6 | ForEach-Object { [Meter]::Send('wheel:940,600,-240'); Start-Sleep -Milliseconds 120 } }
            $null = Click "900,$($i -gt 6 ? 796 - 56 * (9 - $i) : 426 + 56 * $i)" 700
        }
    }
    1..4 | ForEach-Object { [Meter]::Send($strip); Start-Sleep -Milliseconds 120 }
    $null = Click (Point 'trial-repository') 1500
    Note 'memory, ten tabs' (Memory)
    [Meter]::Shot("$Out\$name-tabs.png")

    $window = @(); $sign = @(); $tabs = @(); $openFirst = @(); $openLast = @(); $rests = @(); $longest = @(); $openHeld = @()
    for ($n = 0; $n -lt $Launches; $n++) {
        # Another conversation is left on screen: the heavy one is then opened cold.
        $null = Click (Point 'Second trial session') 800
        $id = Again; $window += [Meter]::Attach($id, 20000); Fast; $s = [Meter]::Settle('', 1000, 15000); $sign += [Math]::Max($s[2], $window[-1])
        [Meter]::Resize(1400, 900); $null = [Meter]::Settle('', 500, 5000)
        [Meter]::Ask(); $s = Sign-In; $tabs += $s[1]; $rests += [Meter]::Rest(120000); $longest += [Meter]::Answers()[0]; [Meter]::Shot("$Out\$name-connected.png")
        if (![Meter]::Find('Heavy conversation', 0)) { 1..4 | ForEach-Object { [Meter]::Send($strip); Start-Sleep -Milliseconds 120 }; $null = Click (Point 'trial-repository') 1500 }
        $at = Point 'Heavy conversation'; [Meter]::Ask(); $s = Click $at 2000; $openHeld += [Meter]::Answers()[0]; $openFirst += $s[0]; $openLast += $s[1]
    }
    [Meter]::Shot("$Out\$name-heavy.png")
    Note 'start: process to window, ms' "$(Median $window) (each: $(($window | ForEach-Object { [int]$_ }) -join ', '))"
    Note 'start: process to a complete sign-in screen, ms' "$(Median $sign) (each: $(($sign | ForEach-Object { [int]$_ }) -join ', '))"
    Note 'start: password accepted to complete screen with tabs, ms' "$(Median $tabs) (each: $(($tabs | ForEach-Object { [int]$_ }) -join ', '))"
    Note 'start: then until the application rests, ms' "$(Median $rests) (each: $($rests -join ', '))"
    Note 'start: longest without an answer, ms' "$(Median $longest) (each: $($longest -join ', '))"
    Note 'open the heavy conversation: longest without an answer, ms' "$(Median $openHeld) (each: $($openHeld -join ', '))"
    Note 'open the heavy conversation: first change, ms' "$(Median $openFirst) (each: $(($openFirst | ForEach-Object { [int]$_ }) -join ', '))"
    Note 'open the heavy conversation: complete, ms' "$(Median $openLast) (each: $(($openLast | ForEach-Object { [int]$_ }) -join ', '))"
    Note 'memory, heavy conversation open' (Memory)
    Note 'idle, heavy conversation open, % of a core' ([Meter]::Cpu(15000))

    Note 'scroll up, 60 wheel steps a second' ([Meter]::Frames('wheel:620,450,360', 16, 8000)); [Meter]::Shot("$Out\$name-up.png")
    Note 'scroll down, 60 wheel steps a second' ([Meter]::Frames('wheel:620,450,-360', 16, 6000))
    Note 'scroll the list of 500, 60 wheel steps a second' ([Meter]::Frames(((@('wheel:200,500,-360') * 40 + @('wheel:200,500,360') * 40) -join '|'), 16, 5000))
    1..40 | ForEach-Object { [Meter]::Send('wheel:200,500,1200'); [Meter]::Send('wheel:620,450,-4800'); Start-Sleep -Milliseconds 60 }; $null = [Meter]::Settle('', 1000, 10000)
    $null = Click '620,830' 500
    Note 'typing, 12 letters a second' ([Meter]::Frames('type:a|type:n|type:d|type: ', 80, 6000)); [Meter]::Shot("$Out\$name-typed.png")
    $null = [Meter]::Settle('type: long', 300, 3000); [Meter]::Send('key:13'); Start-Sleep -Milliseconds 1500
    Note 'streaming a long answer' ([Meter]::Frames('', 0, 8000)); [Meter]::Shot("$Out\$name-streaming.png")
    Note 'streaming a long answer, scrolling' ([Meter]::Frames('wheel:620,450,120|wheel:620,450,-120', 16, 5000))
    for ($i = 0; $i -lt 60 -and [Meter]::Cpu(1000) -gt 2; $i++) {}
    Note 'idle after the answer, % of a core' ([Meter]::Cpu(20000))

    # An hour of use: each minute opens another project and two of its conversations, scrolls, comes back to the heavy
    # one and scrolls it; every other minute sends a message. Places are found once: reading the accessible tree costs memory.
    $places = 2..6 | ForEach-Object { Point "project-0$_" }; $home_ = Point 'trial-repository'; $heavy = Point 'Heavy conversation'; $top = [int](Point 'Second trial session').Split(',')[1]
    $step = [int](Point 'First trial session').Split(',')[1] - $top
    $step = [Math]::Abs($step); $track = @()
    # Memory does not need the machine: others build from here.
    if ((Quiet-Owner) -eq $PID) { Remove-Item $quiet }
    if ($Minutes) { [Meter]::Ask() }
    for ($m = 0; $m -lt $Minutes; $m++) {
        $null = Click $places[$m % 5] 120
        foreach ($row in ($m % 18), (($m + 7) % 18)) {
            $null = Click "150,$($top + $row * $step)" 120
            1..15 | ForEach-Object { [Meter]::Send('wheel:620,450,360'); Start-Sleep -Milliseconds 16 }
        }
        if ($m % 2) { $null = Click '620,830' 60; $null = [Meter]::Settle('type:hello', 60, 1000); [Meter]::Send('key:13') }
        $null = Click $home_ 120; $null = Click $heavy 120
        1..30 | ForEach-Object { [Meter]::Send("wheel:620,450,$($m % 3 ? 720 : -720)"); Start-Sleep -Milliseconds 16 }
        if (($m + 1) % 15 -eq 0) { $track += Memory }
    }
    if ($Minutes) {
        $held = [Meter]::Answers()
        Note 'longest without an answer while replaying, then in total, ms' ($held -join ' / ')
        [Meter]::Shot("$Out\$name-after.png")
        Note "memory after each quarter of $Minutes minutes replayed" ($track -join ' | ')
        Start-Sleep 20
        Note 'memory twenty seconds later' (Memory)
        Note 'idle after that, % of a core' ([Meter]::Cpu(20000))
    }
    [Meter]::Send('close'); $null = $job.WaitForExit(20000)
}
finally {
    Get-Process charmap -ErrorAction SilentlyContinue | Where-Object Id -eq $bar | Stop-Process
    if ((Quiet-Owner) -eq $PID) { Remove-Item $quiet }
    if ($from) { Note 'the machine was held, seconds' ([int]((Get-Date) - $from).TotalSeconds) }
    # The trial's second process holds every other one.
    Get-CimInstance Win32_Process -Filter "ParentProcessId=$($job.Id)" | Where-Object CommandLine -Like '*try.ps1* -Inner *' | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
    if (!$job.HasExited) { Stop-Process -Id $job.Id -Force }
    $results | ConvertTo-Json | Set-Content "$Out\$name.json"
}
