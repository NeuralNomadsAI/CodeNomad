# install.ps1 -Root <folder> -Release <release> -OpenCode <opencode.exe> -Tools <folder> -PublicKey <release.pub>
#   [-Port 47911] [-DaemonPort 47913] [-HttpsBind IP:PORT -HttpsName NAME] [-TestMarkers <folder>]
# Idempotent first install of the per-user background service: a scheduled task
# of the current user (at logon, no elevation) starts bin\cnrs-supervisor.exe, a
# Windows-subsystem executable without console. -Tools holds cnrs-release.exe and
# cnrs-supervisor.exe; -PublicKey is pinned on the first install, every release
# must verify against the pinned key and carry a serial above the highest one
# accepted (see common.ps1 Install-Release). Everything lives under -Root.
param(
  [Parameter(Mandatory)][string]$Root, [Parameter(Mandatory)][string]$Release, [Parameter(Mandatory)][string]$OpenCode,
  [string]$Tools = '', [string]$PublicKey = '', [int]$Port = 0, [int]$DaemonPort = 0, 
  [string]$HttpsBind = '', [string]$HttpsName = '', [string]$TestMarkers = ''
)
. (Join-Path $PSScriptRoot 'common.ps1')
if ($HttpsBind -and !$HttpsName) { throw '-HttpsBind needs -HttpsName' }
$L = Get-Layout $Root
# E1: the root is private before anything is created in it; children inherit that DACL.
Initialize-PrivateRoot $L.Root
foreach ($dir in $L.Run, $L.Bin, $L.OpenCode) { New-Item -ItemType Directory -Force $dir | Out-Null }
Protect-Folder $L.Config; Protect-Folder $L.State
if (!(Get-Trust $L | Where-Object { Test-Path $_ }) -and (!$PublicKey -or !$Tools)) { throw 'first install needs -PublicKey and -Tools' }
if ($Tools) {
  $candidate = Join-Path $Tools 'cnrs-release.exe'
  if (!(Test-IdentityTool $candidate)) { throw "tool $candidate lacks identity support: rebuild cnrs-release.exe" }
  foreach ($name in 'cnrs-release.exe', 'cnrs-supervisor.exe') {
    $source = Join-Path $Tools $name; $target = Join-Path $L.Bin $name
    if (!(Test-Path $target) -or (Get-FileHash $source).Hash -ne (Get-FileHash $target).Hash) {
      # The running supervisor keeps its image; a changed one applies at its next start.
      if (Test-Path $target) { Move-Item -Force $target "$target.$([guid]::NewGuid()).old" }
      Copy-Item $source $target
    }
  }
}
Assert-IdentityTool $L
if ($PublicKey) {
  # First install: pins the key at serial 0. Later: the key must be the pinned one
  # (after a rotation, the announced key); refused when releases are staged
  # without a trust state (restore it or -Purge).
  $pinned = "$(& (Join-Path $L.Bin 'cnrs-release.exe') pin $PublicKey @(Get-Trust $L) $L.Releases 2>&1)".Trim()
  if ($LASTEXITCODE) { throw "release key refused: $pinned" }
  if ($pinned) { Write-Log $pinned }
}
$version = Install-Release $L $Release

# Pinned copy of the native CLI, independent of any global OpenCode install.
$reported = "$(& $OpenCode --version)".Trim()
if ($reported -notmatch '^(?:opencode v)?(\d+\.\d+\.\d+)$') { throw "unexpected OpenCode version '$reported'" }
$nativeVersion = $Matches[1]
$nativeDir = Join-Path $L.OpenCode $nativeVersion
if (!(Test-Path "$nativeDir\opencode.exe")) {
  New-Item -ItemType Directory -Force "$nativeDir.tmp" | Out-Null
  Copy-Item $OpenCode "$nativeDir.tmp\opencode.exe"
  Rename-Item "$nativeDir.tmp" $nativeVersion
}
$nativePointer = Join-Path $L.OpenCode 'current.txt'

$secret = { [Convert]::ToBase64String([Security.Cryptography.RandomNumberGenerator]::GetBytes(32)) -replace '[/+=]', '' }
$confFile = Join-Path $L.Config 'install.conf'
$daemonFile = Join-Path $L.Config 'opencode.env'
$rustFile = Join-Path $L.Config 'codenomad-rs.env'
$conf = Read-Env $confFile
$oldDaemonPort = $conf['DAEMON_PORT']
if ($Port) { $conf['PORT'] = "$Port" } elseif (!$conf.Contains('PORT')) { $conf['PORT'] = '47911' }
# Fixed daemon endpoint: the backend reconnects (and reprovisions) after a daemon restart.
if ($DaemonPort) { $conf['DAEMON_PORT'] = "$DaemonPort" } elseif (!$conf.Contains('DAEMON_PORT')) { $conf['DAEMON_PORT'] = '47913' }

$oc = Join-Path $L.State 'opencode'
$daemon = Read-Env $daemonFile
# One profile for every daemon, started by the supervisor or by the backend's CLI discovery:
# its database and service record keep their defaults inside the profile.
foreach ($pair in @(@('USERPROFILE', $oc), @('HOME', $oc), @('APPDATA', "$oc\AppData\Roaming"), @('LOCALAPPDATA', "$oc\AppData\Local"),
    @('TEMP', "$oc\tmp"), @('TMP', "$oc\tmp"), @('XDG_DATA_HOME', "$oc\data"), @('XDG_CONFIG_HOME', "$oc\config"),
    @('XDG_CACHE_HOME', "$oc\cache"),
    @('OPENCODE_DISABLE_MODELS_FETCH', '1'), @('OPENCODE_DISABLE_FFF', '1'), @('OPENCODE_CONFIG_PROJECT_DISABLE', '1'))) {
  $daemon[$pair[0]] = $pair[1]
}
foreach ($key in 'XDG_STATE_HOME', 'OPENCODE_DB') { $daemon.Remove($key) }
$db = "$oc\data\opencode\opencode.db"
$migrate = (Test-Path "$oc\native.db") -and !(Test-Path $db)
if (!$daemon.Contains('OPENCODE_SERVER_PASSWORD')) { $daemon['OPENCODE_SERVER_PASSWORD'] = & $secret }
if ($TestMarkers) { $daemon['CNRS_TEST_PLUGIN_MARKERS'] = $TestMarkers; New-Item -ItemType Directory -Force $TestMarkers | Out-Null }
foreach ($dir in "$oc\AppData\Roaming", "$oc\AppData\Local", "$oc\tmp", (Join-Path $L.State 'projects')) { New-Item -ItemType Directory -Force $dir | Out-Null }

$rust = Read-Env $rustFile
if (!$rust.Contains('CNRS_SERVER_PASSWORD')) { $rust['CNRS_SERVER_PASSWORD'] = & $secret }
if (!$rust.Contains('CLI_CONFIG')) {
  $profilePath = $env:CLI_CONFIG ?? 'host.data'
  if ($profilePath -match '[\r\n]') { throw 'invalid CLI_CONFIG' }
  $rust['CLI_CONFIG'] = $profilePath
}
# The backend finds (or starts) the daemon through its CLI, which reads the daemon's profile.
$rust.Remove('CNRS_OPENCODE_SERVICE_FILE')
foreach ($key in 'USERPROFILE', 'HOME', 'APPDATA', 'LOCALAPPDATA', 'TEMP', 'TMP', 'XDG_DATA_HOME', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME',
    'OPENCODE_DISABLE_MODELS_FETCH', 'OPENCODE_DISABLE_FFF', 'OPENCODE_CONFIG_PROJECT_DISABLE') { $rust[$key] = $daemon[$key] }
foreach ($key in 'CNRS_PROVISION_PLUGINS', 'CNRS_PLUGIN_ASSETS', 'CNRS_PLUGIN_PROFILE_ROOT') { $rust.Remove($key) }
# The files this server writes in the configuration of its own OpenCode.
$rust['CNRS_WRITE_OPENCODE_FILES'] = '1'
$rust['CNRS_OPENCODE_PROFILE_ROOT'] = $oc
if ($HttpsBind) {
  $rust['CNRS_HTTPS_BIND'] = $HttpsBind; $rust['CNRS_HTTPS_NAME'] = $HttpsName
}

# Compare with the last applied launch inputs, including edits made before this install.
function Get-LaunchDigest([string]$InputsText) {
  [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData([Text.Encoding]::UTF8.GetBytes($InputsText)))
}
$stamp = Join-Path $L.Run 'daemon.sha256'
$backendStamp = Join-Path $L.Run 'backend.sha256'
$daemonText = Format-Env $daemon
$backendText = Format-Env $rust
$daemonDigest = Get-LaunchDigest "$nativeVersion`n$($conf['DAEMON_PORT'])`n$daemonText"
$backendDigest = Get-LaunchDigest "$($conf['PORT'])`n$backendText"
$files = [ordered]@{
  $nativePointer = $nativeVersion
  $confFile = Format-Env $conf
  $daemonFile = $daemonText
  $rustFile = $backendText
}
$current = Join-Path $L.Root 'current.txt'
if (!(Get-Pointer $L 'current')) { $files[$current] = $version }
$before = @{}
foreach ($path in @($files.Keys) + @($stamp, $backendStamp)) {
  if ([IO.File]::Exists($path)) { $before[$path] = [Text.Encoding]::UTF8.GetString([IO.File]::ReadAllBytes($path)) }
}

function Register-Supervisor {
  $action = New-ScheduledTaskAction -Execute (Join-Path $L.Bin 'cnrs-supervisor.exe') -Argument "`"$($L.Root)`""
  $task = Get-ScheduledTask -TaskName $L.Task -ErrorAction SilentlyContinue
  if ($task -and $task.Actions[0].Execute -eq $action.Execute -and $task.Actions[0].Arguments -eq $action.Arguments) { return $false }
  $settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -ExecutionTimeLimit ([TimeSpan]::Zero) -MultipleInstances IgnoreNew
  $trigger = New-ScheduledTaskTrigger -AtLogOn -User "$env:USERDOMAIN\$env:USERNAME"
  # Interactive token of the current user, limited rights: no elevation needed.
  $principal = New-ScheduledTaskPrincipal -UserId "$env:USERDOMAIN\$env:USERNAME" -LogonType Interactive -RunLevel Limited
  Register-ScheduledTask -TaskName $L.Task -Action $action -Trigger $trigger -Settings $settings -Principal $principal -Description "CodeNomad Rust backend ($($L.Root))" -Force:([bool]$task) | Out-Null
  Write-Log "registered task $($L.Task)"
  return !$task
}

function Set-DaemonPort($PortNumber) {
  $saved = @{}
  try {
    foreach ($key in $daemon.Keys) {
      $saved[$key] = [Environment]::GetEnvironmentVariable($key)
      [Environment]::SetEnvironmentVariable($key, $daemon[$key])
    }
    foreach ($pair in @(@('hostname', '127.0.0.1'), @('port', $PortNumber))) {
      & "$nativeDir\opencode.exe" service set $pair[0] $pair[1] | Out-Null
      if ($LASTEXITCODE) { throw "opencode service set $($pair[0]) failed" }
    }
  } finally { foreach ($key in $saved.Keys) { [Environment]::SetEnvironmentVariable($key, $saved[$key]) } }
}

function Get-Supervisor {
  $supervisor = Get-Pid $L 'supervisor'
  if ($supervisor) { Get-Process -Id $supervisor -ErrorAction SilentlyContinue }
}
function Stop-Supervisor($SupervisorProcess) {
  if (!$SupervisorProcess) { return }
  $stop = Join-Path $L.Run 'stop.request'
  Set-Text $stop ''
  if (!$SupervisorProcess.WaitForExit(30000)) { [IO.File]::Delete($stop); throw 'supervisor did not stop' }
}
function Confirm-ServiceHealth {
  try {
    & (Join-Path $PSScriptRoot 'health.ps1') -Root $L.Root
    if ($LASTEXITCODE) { throw 'service health check failed' }
  } catch {
    # A logon may have loaded a different profile since the last successful install.
    [IO.File]::Delete($backendStamp)
    throw
  }
}

# restart.request only replaces the backend. Stop both children before changing the daemon's launch inputs.
Assert-PrivateTree $L
$process = Get-Supervisor
$stopped = $process -and ($migrate -or $before[$stamp] -cne $daemonDigest -or $before[$nativePointer] -ne $nativeVersion)
$startBoth = !$process -or $stopped
$backendChanged = $before[$backendStamp] -cne $backendDigest
# A retry must reapply uncertain inputs, even if recovery launched a manually edited profile.
if ($startBoth) { [IO.File]::Delete($stamp) }
if ($startBoth -or $backendChanged) { [IO.File]::Delete($backendStamp) }
if ($stopped) { Stop-Supervisor $process }
$moved = @()
$published = @()
$portChanged = $false
$createdTask = $false
$started = $false
$restarted = $false
try {
  foreach ($path in $files.Keys) {
    if ($before[$path] -ceq $files[$path]) { continue }
    Set-Text $path $files[$path]
    $published += $path
  }
  if ($migrate) {
    New-Item -ItemType Directory -Force (Split-Path $db) | Out-Null
    foreach ($suffix in '', '-wal', '-shm') {
      if (Test-Path -LiteralPath "$oc\native.db$suffix") {
        [IO.File]::Move("$oc\native.db$suffix", "$db$suffix")
        $moved += $suffix
      }
    }
    Write-Log "moved the daemon database to $db"
  }
  Set-DaemonPort $conf['DAEMON_PORT']
  $portChanged = $oldDaemonPort -and $oldDaemonPort -ne $conf['DAEMON_PORT']
  $createdTask = Register-Supervisor
  if ($startBoth) {
    Start-ScheduledTask -TaskName $L.Task
    $started = $true
  } elseif ($backendChanged -or $published) {
    Write-Log 'configuration changed: restarting the backend'
    $restarted = $true
    Request-Restart $L
  }
  Confirm-ServiceHealth
} catch {
  if ($started) { Stop-Supervisor (Get-Supervisor) }
  if ($createdTask -and !$process) { Unregister-ScheduledTask -TaskName $L.Task -Confirm:$false }
  foreach ($path in $published) {
    if ($before.ContainsKey($path)) { Set-Text $path $before[$path] } else { [IO.File]::Delete($path) }
  }
  if ($portChanged) { Set-DaemonPort $oldDaemonPort }
  foreach ($suffix in $moved) {
    # SQLite may have checkpointed and removed its sidecars while opening the profile.
    if (!$suffix -or (Test-Path -LiteralPath "$db$suffix")) { [IO.File]::Move("$db$suffix", "$oc\native.db$suffix") }
  }
  if ($stopped) { Start-ScheduledTask -TaskName $L.Task }
  elseif ($restarted) { Request-Restart $L }
  if ($stopped -or $restarted) { Confirm-ServiceHealth }
  throw
}
if ($startBoth) { Set-Text $stamp $daemonDigest }
if ($startBoth -or $backendChanged) { Set-Text $backendStamp $backendDigest }
