# Times the opening of both applications, alternating: from the process to a window that can be seen, then to its last
# change. Medians on a hidden desktop, and no password: the sign-in screen of a server that does not exist.
# Usage: pwsh -NoProfile -File blood\tools\opening.ps1 -Apps EXE,EXE [-Starts 9] [-Pictures FOLDER]
# With try.ps1, the only way to start the Rust application here: left alone it serves on the user's port 9898, whatever
# USERPROFILE and APPDATA say, and opens again every window of a start that was killed.
param([Parameter(Mandatory)] [string[]] $Apps, [int] $Starts = 9, [string] $Pictures)
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\job.ps1"
. "$PSScriptRoot\quiet.ps1"
Add-Type -AssemblyName System.Drawing.Common, System.Drawing, UIAutomationClient, UIAutomationTypes
$refs = @(Get-ChildItem "$PSHOME\ref\*.dll" | Where-Object Name -ne WindowsBase.dll | ForEach-Object FullName) + @('System.Drawing.Common', 'System.Private.Windows.GdiPlus', 'System.Private.Windows.Core', 'UIAutomationClient', 'UIAutomationTypes', 'WindowsBase' | ForEach-Object { "$PSHOME\$_.dll" } | Where-Object { Test-Path $_ }) | Sort-Object { Split-Path $_ -Leaf } -Unique
Add-Type -ReferencedAssemblies $refs -IgnoreWarnings -TypeDefinition (Get-Content "$PSScriptRoot\heavy-meter.cs" -Raw)

$hidden = 'D:\opencode_bundles-work\hidden-desktop\launch-hidden.ps1'
$root = "R:\cn-tmp\opening-$PID"; $desk = "cn-opening-$PID"
function Free-Port { $l = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 0); $l.Start(); $p = $l.LocalEndpoint.Port; $l.Stop(); $p }
function Median($v) { $s = @($v | Sort-Object); [int]$s[[int][Math]::Floor($s.Count / 2)] }
function Users-Port { (Get-NetTCPConnection -State Listen -LocalPort 9898 -ErrorAction SilentlyContinue | Sort-Object LocalAddress | ForEach-Object { "$($_.LocalAddress) $($_.OwningProcess)" }) -join ', ' }
# Only what this script started: the exact files, and not before it did.
$from = Get-Date
function Ours { Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.StartTime -ge $from -and ($_.Path -in $Apps -or $_.Path -in ($Apps | ForEach-Object { "$(Split-Path $_)\codenomad-rs.exe" })) } }
# A new profile for each start: its own configuration, ports and address, and no saved window.
function New-Profile {
    Remove-Item "$root\profile" -Recurse -Force -ErrorAction SilentlyContinue
    New-Item -ItemType Directory "$root\profile\r", "$root\profile\l", "$root\profile\rust-state" -Force | Out-Null
    $script:url = "http://127.0.0.1:$(Free-Port)"
    $set = @{
        USERPROFILE = "$root\profile"; HOME = "$root\profile"; APPDATA = "$root\profile\r"; LOCALAPPDATA = "$root\profile\l"
        CLI_CONFIG = "$root\profile\config.json"; CLI_HTTP_PORT = "$(Free-Port)"; CLI_HTTPS_PORT = "$(Free-Port)"
        RUNE_BACKEND = "$url/"; RUNE_STATE_DIR = "$root\profile\rust-state"
    }
    foreach ($e in $set.GetEnumerator()) { Set-Item "env:$($e.Key)" $e.Value }
}
foreach ($name in @(Get-ChildItem env: | ForEach-Object Name)) { if ($name -match '^(OPENCODE_|CNRS_|CODENOMAD_|CLI_|RUNE_)') { Remove-Item "env:$name" } }

$Apps = @($Apps -split ',' | ForEach-Object { (Resolve-Path $_).Path }); $port = Users-Port
if (Ours) { throw 'One of these applications is already running.' }
$seen = @{}; $last = @{}
try {
    New-Profile
    # Hosts Windows' language bar, which the first program of a hidden desktop pays for, and keeps the desktop.
    $bar = & $hidden -CommandLine "$env:WINDIR\System32\charmap.exe" -WorkingDirectory $root -Desktop $desk
    [Meter]::Open($desk)
    while (Quiet-Owner) { Start-Sleep 1 }
    [IO.File]::WriteAllText($quiet, "$PID"); $held = Get-Date
    "$(@(Get-Process blood, clang, lld-link, rustc -ErrorAction SilentlyContinue).Count) builds still running, processor at $([int](Get-CimInstance Win32_Processor).LoadPercentage) %, $(Get-Date -Format 'yyyy-MM-dd HH:mm')"
    # The first start of each fills the disk's cache and does not count.
    for ($n = 0; $n -le $Starts; $n++) {
        # Each in turn goes first: the place in the round shows in the times.
        foreach ($k in 0..($Apps.Count - 1)) {
            $app = $Apps[($k + $n) % $Apps.Count]
            # Five minutes at most with the machine.
            if (((Get-Date) - $held).TotalSeconds -gt 280) { break }
            New-Profile; $name = [IO.Path]::GetFileNameWithoutExtension($app)
            $start = Start-ThreadJob { param($hidden, $line, $root, $desk) & $hidden -CommandLine $line -WorkingDirectory $root -Desktop $desk } -ArgumentList $hidden, "`"$app`" $($name -ceq 'CodeNomad' ? '' : $url)", $root, $desk
            # The oldest: the application starts its own file again as its server.
            while (!($p = Get-Process $name -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $app -and $_.StartTime -ge $from } | Sort-Object StartTime | Select-Object -First 1)) { if ($start.State -eq 'Failed') { Receive-Job $start }; Start-Sleep -Milliseconds 2 }
            $at = [Meter]::Attach($p.Id, 20000); $rest = [Meter]::Settle('', 600, 8000)[2]
            if ($n) { $seen[$app] += , $at; $last[$app] += , [Math]::Max($rest, $at) } elseif ($Pictures) { [Meter]::Shot("$Pictures\$name.png") }
            # Closed as the user does. A server of its own follows within seconds.
            [Meter]::Send('close'); if (!$p.WaitForExit(5000)) { Stop-Process -Id $p.Id -Force }
            for ($i = 0; $i -lt 200 -and (Ours); $i++) { Start-Sleep -Milliseconds 100 }
            if ($left = Ours) { throw "Still running after $name closed: $($left.Path -join ', ')" }
            if ((Users-Port) -ne $port) { throw "The user's port 9898 changed hands: $port, then $(Users-Port)" }
        }
    }
    foreach ($app in $Apps) { "$app`n  seen after $(Median $seen[$app]) ms ($(($seen[$app] | ForEach-Object { [int]$_ }) -join ', ')), last change after $(Median $last[$app]) ms ($(($last[$app] | ForEach-Object { [int]$_ }) -join ', '))" }
}
finally {
    if ((Quiet-Owner) -eq $PID) { Remove-Item $quiet; "The machine was held $([int]((Get-Date) - $held).TotalSeconds) s" }
    Ours | Stop-Process -Force
    Get-Process charmap -ErrorAction SilentlyContinue | Where-Object Id -eq $bar | Stop-Process -Force
    Start-Sleep 1; Remove-Item $root -Recurse -Force -ErrorAction SilentlyContinue
    "Left running: $(@(Ours).Count). Port 9898: $(Users-Port)"
}