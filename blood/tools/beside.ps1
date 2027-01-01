# Opens the Blood application and its server beside the user's own CodeNomad, on the same OpenCode, and stops both when its
# window closes. The server is a companion (--companion): it never starts, stops or updates OpenCode, and leaves it the agents'
# tools, memory titles, Missions and quota waits to the other CodeNomad. Everything it keeps is in ~/.config/codenomad-blood;
# its ports are 9798 and 9799.
# Usage: pwsh -NoProfile -File blood\tools\beside.ps1 [-App EXE] [-Server EXE]
#   -Desktop  a hidden desktop, to try this script itself
param([string] $App = 'R:\cn-blood\beside\codenomad-blood.exe', [string] $Server = 'R:\cn-blood\beside\codenomad-blood-server.exe', [string] $Desktop, [switch] $Inner)
$ErrorActionPreference = 'Stop'
$data = "$env:USERPROFILE\.config\codenomad-blood"
function Running { try { $r = Get-Content "$data\runtime.json" -Raw | ConvertFrom-Json; if (Get-Process -Id $r.pid -ErrorAction Stop) { $r } } catch {} }

if (!$Inner) {
    foreach ($file in $App, $Server) { if (!(Test-Path $file)) { "Missing: $file"; exit 2 } }
    # It may not be a companion, and would outlive this window.
    if (Running) { "A Blood server already runs on $data (process $((Running).pid)): close it first."; exit 2 }
    $pass = @('-NoProfile', '-File', "`"$PSCommandPath`"", '-Inner', '-App', "`"$App`"", '-Server', "`"$Server`"") + $($Desktop ? @('-Desktop', $Desktop) : @())
    Start-Process (Get-Process -Id $PID).Path -ArgumentList $pass -WindowStyle Hidden
    'The Blood application is opening. Closing its window stops its server too.'
    exit
}

# Nothing outlives this process, even killed.
. "$PSScriptRoot\job.ps1"
# What a calling CodeNomad left would name its own folders and ports.
foreach ($name in @(Get-ChildItem env: | ForEach-Object Name)) { if ($name -match '^(CODENOMAD_|CLI_|CNRS_|RUNE_)') { Remove-Item "env:$name" } }
$env:CLI_COMPANION = '1'; $env:CODENOMAD_BLOOD_SERVER = $Server
New-Item -ItemType Directory "$data\logs" -Force | Out-Null
# The other application already shows them.
if (!(Test-Path "$data\config.yaml")) { Set-Content "$data\config.yaml" "ui:`n  settings:`n    osNotificationsEnabled: false" }
$shown = $Desktop ? @{ Desktop = $Desktop } : @{ Visible = $true }
$window = & 'D:\opencode_bundles-work\hidden-desktop\launch-hidden.ps1' -CommandLine "cmd.exe /s /c `"`"$App`" > `"$data\logs\application.log`" 2>&1`"" -WorkingDirectory $env:USERPROFILE @shown
Wait-Process -Id $window -ErrorAction SilentlyContinue
if ($server_ = Running) {
    Set-Content "$data\stop-request" $server_.startId -NoNewline
    Wait-Process -Id $server_.pid -Timeout 15 -ErrorAction SilentlyContinue
}
