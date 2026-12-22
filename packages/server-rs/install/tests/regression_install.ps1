# pwsh -NoProfile -File install/tests/regression_install.ps1 [cnrs-release.exe path]
# Exercise the scripts with private pointers and simulated OS, verifier and HTTP boundaries.
param([string]$Tool = '')
$ErrorActionPreference = 'Stop'
$global:LASTEXITCODE = 0
if (!$Tool) { $Tool = $env:CNRS_RELEASE }
if (!$Tool) { $Tool = 'cnrs-release.exe' }
$resolvedTool = (Get-Command $Tool -ErrorAction Stop).Source
$sandbox = Join-Path $PSScriptRoot ([guid]::NewGuid().ToString())
$work = Join-Path $sandbox 'windows'
$failures = 0
$env:CLI_CONFIG = $null
function Check($case, $ok, $detail) {
  if (!$ok) { $script:failures++ }
  Write-Host "$(if ($ok) {'PASS'} else {'FAIL'}) $case : $detail"
}
try {
  New-Item -ItemType Directory $work | Out-Null
  Copy-Item "$PSScriptRoot/../windows/*.ps1" $work
  Copy-Item "$work/health.ps1" "$work/health.real.ps1"
  Add-Content "$work/common.ps1" @'

function Assert-PrivateTree {}
function Initialize-PrivateRoot {}
function Protect-Folder($Path) { New-Item -ItemType Directory -Force $Path | Out-Null }
function Install-Release($Layout, $Dir) { $Dir }
function Test-StagedRelease {
  if ($case -like 'I5*') { throw 'A missing plugin' }
  'A'
}
function Request-Restart($Layout) {
  if ($case -eq 'I8-interrupt') { exit 93 }
  $v = Get-Pointer $Layout 'current'
  Add-Content "$Root/run/restarts" $v
  Set-Text "$Root/run/active" $v
  Set-BackendInputs
}
function Set-BackendInputs {
  Set-Text "$Root/run/backend-port" (Read-Env "$Root/config/install.conf")['PORT']
  Set-Text "$Root/run/backend-profile" (Read-Env "$Root/config/codenomad-rs.env")['CLI_CONFIG']
}
function Get-Process {
  $p = [pscustomobject]@{Path = "$Root\releases\A\codenomad-rs.exe"}
  $p | Add-Member ScriptMethod WaitForExit {
    if (!(Test-Path "$Root/run/stop.request")) { throw 'stop not requested' }
    if ($case -eq 'I8-timeout') { return $false }
    Remove-Item "$Root/run/supervisor.pid", "$Root/run/stop.request", "$Root/run/daemon-port"
    return $true
  }
  $p
}
function Invoke-RestMethod([int]$TimeoutSec, [int]$OperationTimeoutSeconds) {
  if ($TimeoutSec -ne 1 -or ($PSVersionTable.PSVersion -ge [version]'7.4' -and $OperationTimeoutSeconds -ne 1)) {
    throw 'unbounded health request'
  }
  if ($args -contains '-SessionVariable') { Set-Variable -Scope 1 session 'mock' }
  else { [pscustomobject]@{serverVersion='A'; serverId=$reportedId} }
}
function New-ScheduledTaskAction { [pscustomobject]@{Execute='stub'; Arguments='mock'} }
function Get-ScheduledTask {
  if (Test-Path "$Root/run/task") { [pscustomobject]@{Actions=@(New-ScheduledTaskAction)} }
}
function New-ScheduledTaskSettingsSet {}
function New-ScheduledTaskTrigger {}
function New-ScheduledTaskPrincipal {}
function Register-ScheduledTask($TaskName) { Set-Text "$Root/run/task" $TaskName }
function Unregister-ScheduledTask($TaskName) {
  if ($TaskName -ne (Get-Content "$Root/run/task")) { throw 'unexpected task removal' }
  Remove-Item "$Root/run/task"
}
function Start-ScheduledTask {
  if (!(Test-Path "$Root/run/task")) { throw 'task missing' }
  if ($case -eq 'I8-fail-start' -and (Get-Content "$Root/run/profile-port") -eq '47003') { throw 'start refused' }
  Add-Content "$Root/run/starts" 'start'
  Set-Text "$Root/run/supervisor.pid" '1235'
  Set-Text "$Root/run/daemon-port" (Read-Env "$Root/config/install.conf")['DAEMON_PORT']
  Set-Text "$Root/run/markers" (Read-Env "$Root/config/opencode.env")['CNRS_TEST_PLUGIN_MARKERS']
  Set-BackendInputs
}
function Get-FakeVersion { if ($case -like 'I8-fail-*') { '2.5.2' } else { '2.5.1' } }
function Set-FakeDaemon($key, $value) {
  if ($case -eq "I8-fail-$key") { $global:LASTEXITCODE = 1; return }
  if ($key -eq 'port') { Set-Text "$Root/run/profile-port" $value }
  $global:LASTEXITCODE = 0
}
'@
  . "$work/common.ps1"
  $uuid = 'ec7a951b-779c-411a-88df-24e64c907cbf'
  foreach ($case in 'control-id','control-mismatch','I1','I1-custom','I1-stale','I1-missing','I1-simple','I1-invalid','I1-terminal','I1-terminal-mismatch','control-return','I2','I2-log','control-current','I4','I4-failed','I4-prior','I5-manual','I5','old-tool','I8') {
    $Root = Join-Path $work $case
    foreach ($dir in 'bin','run/logs','config','state/host.data','releases/A','releases/B','opencode/2.5.1') {
      New-Item -ItemType Directory "$Root/$dir" | Out-Null
    }
    Copy-Item $resolvedTool "$Root/bin/cnrs-release.exe"
    Set-Text "$Root/current.txt" 'A'
    Set-Text "$Root/run/active" 'A'
    Set-Text "$Root/run/rust.pid" '1234'
    Set-Text "$Root/config/install.conf" "PORT=47000`nDAEMON_PORT=47001`n"
    Set-Text "$Root/config/codenomad-rs.env" "CNRS_SERVER_PASSWORD=fixture`n"
    if ($case -like 'I1*' -or $case -in 'control-id','control-mismatch') {
      $reportedId = if ($case -eq 'control-mismatch') { [guid]::Empty.ToString() } else { $uuid }
      Set-Text "$Root/releases/A/VERSION" 'A'
      $storedId = switch ($case) {
        I1-simple { $uuid.Replace('-', '').ToUpperInvariant() }
        I1-invalid { $uuid.Replace('ec7a', 'ec7a-') }
        default { $uuid }
      }
      Set-Text "$Root/state/host.data/config.yaml" "server:`n  serverId: '$storedId'`n"
      Set-Text "$Root/state/host.data/config.yaml.server-id" $uuid
      Set-Text "$Root/state/host.data/plugin-provision.json" '{"state":"provisioned","pid":1234,"expected":1,"features":[{"feature":"codenomad","sha256":"fixture","provider":null,"ready":true}],"connections":1}'
      if ($case -ne 'I1') { Set-Text "$Root/state/host.json" "{`"serverId`":`"$uuid`"}" }
      if ($case -in 'I1-custom','I1-stale','I1-missing','I1-terminal','I1-terminal-mismatch') {
        $env:CLI_CONFIG = 'profile.yml'
        if ($case -notlike 'I1-terminal*') {
          Add-Content "$Root/config/codenomad-rs.env" 'CLI_CONFIG=profile.yml'
          $env:CLI_CONFIG = 'host.data'
        }
        $custom = [guid]::NewGuid().ToString()
        if ($case -in 'I1-custom','I1-terminal-mismatch') { $reportedId = $custom }
        if ($case -ne 'I1-missing') { Set-Text "$Root/state/profile.yml" "server: {serverId: '$custom'}" }
      }
      try {
        $PSNativeCommandUseErrorActionPreference = $true
        $result = & "$work/health.ps1" -Root $Root -TimeoutSeconds 1 | ConvertFrom-Json
        Check $case ($result.healthy -eq ($case -notin 'control-mismatch','I1-stale','I1-missing','I1-invalid','I1-terminal-mismatch')) ($result | ConvertTo-Json -Compress)
      } catch { Check $case $false $_.Exception.Message }
      $PSNativeCommandUseErrorActionPreference = $false
      $env:CLI_CONFIG = $null
      continue
    }
    Set-Text "$work/health.ps1" @'
param($Root)
$active = [IO.File]::ReadAllText("$Root/run/active")
if ($case -like 'I8*' -and (Get-Content "$Root/run/backend-port") -eq '47004') { exit 1 }
if ($case -eq 'I8-logon' -and (Get-Content "$Root/run/backend-profile") -ne (Read-Env "$Root/config/codenomad-rs.env")['CLI_CONFIG']) { exit 1 }
if ($case -eq 'I2' -and $active -eq 'B') { throw 'status unreadable' }
if ($active -ne [IO.File]::ReadAllText("$Root/current.txt")) { exit 1 }
if ($active -eq 'B' -and $case -notin 'I4','control-current') { exit 1 }
exit 0
'@
    if ($case -eq 'I8') {
      # Only the two external CLI calls are replaced. No executable, task or daemon is started.
      $install = [IO.File]::ReadAllText("$work/install.ps1").Replace('& $OpenCode --version','Get-FakeVersion').Replace('& "$nativeDir\opencode.exe" service set','Set-FakeDaemon')
      Set-Text "$work/install.ps1" $install
      Set-Text "$Root/config/release-trust" 'fixture'
      Set-Text "$Root/opencode/2.5.1/opencode.exe" ''
      $env:CLI_CONFIG = 'inherited.yml'
      $base = $Root
      foreach ($existing in $false, $true) {
        $Root = "$base-first-$existing"
        New-Item -ItemType Directory "$Root/bin","$Root/config","$Root/opencode/2.5.1","$Root/run" | Out-Null
        Copy-Item $resolvedTool "$Root/bin/cnrs-release.exe"
        Set-Text "$Root/config/release-trust" 'fixture'
        Set-Text "$Root/opencode/2.5.1/opencode.exe" ''
        Set-Text "$Root/run/active" 'A'
        if ($existing) { Set-Text "$Root/run/task" 'existing' }
        $failed = $false
        try { & "$work/install.ps1" -Root $Root -Release A -OpenCode stub -Port 47004 }
        catch { $failed = $_.Exception.Message -match 'health' }
        $task = Get-Content "$Root/run/task" -ErrorAction SilentlyContinue
        $kept = if ($existing) { $task -eq 'existing' } else { !$task }
        Check "I8-first-existing-$existing" ($failed -and $kept -and !(Test-Path "$Root/current.txt") -and !(Test-Path "$Root/run/supervisor.pid")) "task present=$([bool]$task)"
      }
      $Root = $base
      & "$work/install.ps1" -Root $Root -Release A -OpenCode stub -DaemonPort 47001
      $env:CLI_CONFIG = 'other.yml'
      & "$work/install.ps1" -Root $Root -Release A -OpenCode stub -DaemonPort 47001
      Check 'I1-pinned' ((Read-Env "$Root/config/codenomad-rs.env")['CLI_CONFIG'] -eq 'inherited.yml') 'keep the installed profile'
      Check 'control-port' (@(Get-Content "$Root/run/starts").Count -eq 1 -and !(Test-Path "$Root/run/restarts") -and (Get-Content "$Root/run/daemon-port") -eq '47001') 'same configuration'
      Add-Content "$Root/config/opencode.env" "CNRS_TEST_PLUGIN_MARKERS=$Root/manual"
      & "$work/install.ps1" -Root $Root -Release A -OpenCode stub
      Check 'I8-manual' ((Get-Content "$Root/run/markers") -eq "$Root/manual") 'apply edited daemon environment'
      $envFile = "$Root/config/codenomad-rs.env"
      Set-Text $envFile ([IO.File]::ReadAllText($envFile).Replace('inherited.yml','manual.yml'))
      & "$work/install.ps1" -Root $Root -Release A -OpenCode stub
      & "$work/install.ps1" -Root $Root -Release A -OpenCode stub
      $supervisorStarts = @(Get-Content "$Root/run/starts").Count
      $restarts = @(Get-Content "$Root/run/restarts" -ErrorAction SilentlyContinue).Count
      Check 'I8-backend-edit' ($supervisorStarts -eq 2 -and $restarts -eq 1 -and (Get-Content "$Root/run/backend-profile") -eq 'manual.yml') "starts=$supervisorStarts restarts=$restarts"
      $profileA = [IO.File]::ReadAllText($envFile)
      $profileB = $profileA.Replace('manual.yml','edited.yml')
      Set-Text $envFile $profileB
      $case = 'I8-interrupt'
      & "$work/install.ps1" -Root $Root -Release A -OpenCode stub
      $interrupted = $LASTEXITCODE -eq 93 -and (Get-Content "$Root/run/backend-profile") -eq 'manual.yml'
      $case = 'I8-retry'
      & "$work/install.ps1" -Root $Root -Release A -OpenCode stub
      $activeProfile = Get-Content "$Root/run/backend-profile"
      Check $case ($interrupted -and $activeProfile -eq 'edited.yml') "active=$activeProfile"
      Set-Text $envFile $profileA
      & "$work/install.ps1" -Root $Root -Release A -OpenCode stub
      Set-Text $envFile $profileB
      $refused = $false
      try {
        & "$work/install.ps1" -Root $Root -Release A -OpenCode stub -Port 47004
        $refused = $LASTEXITCODE -ne 0
      } catch { $refused = $true }
      $live = Get-Content "$Root/run/backend-port"
      Check 'I8-backend-listen' ($refused -and $live -eq '47000' -and (Read-Env "$Root/config/install.conf")['PORT'] -eq $live -and @(Get-Content "$Root/run/starts").Count -eq 2) "active=$live"
      $recovered = Get-Content "$Root/run/backend-profile"
      Set-Text $envFile $profileA
      & "$work/install.ps1" -Root $Root -Release A -OpenCode stub
      $activeProfile = Get-Content "$Root/run/backend-profile"
      Check 'I8-revert-edit' ($recovered -eq 'edited.yml' -and $activeProfile -eq 'manual.yml') "recovered=$recovered active=$activeProfile"
      $case = 'I8-logon'
      Set-Text $envFile $profileB
      Set-BackendInputs
      Set-Text $envFile $profileA
      $healthy = $false
      foreach ($attempt in 1,2) {
        try { & "$work/install.ps1" -Root $Root -Release A -OpenCode stub; $healthy = $true; break }
        catch { if ($_.Exception.Message -notmatch 'health') { throw } }
      }
      $activeProfile = Get-Content "$Root/run/backend-profile"
      Check $case ($healthy -and $activeProfile -eq 'manual.yml') "active=$activeProfile"
      $case = 'I8-timeout'
      $refused = $false
      try { & "$work/install.ps1" -Root $Root -Release A -OpenCode stub -DaemonPort 47002 }
      catch { $refused = $_.Exception.Message -eq 'supervisor did not stop' }
      Check $case ($refused -and !(Test-Path "$Root/run/stop.request") -and (Read-Env "$Root/config/install.conf")['DAEMON_PORT'] -eq '47001') 'stop timed out'
      $case = 'I8'
      & "$work/install.ps1" -Root $Root -Release A -OpenCode stub -DaemonPort 47002
      $configured = (Read-Env "$Root/config/install.conf")['DAEMON_PORT']
      $live = [IO.File]::ReadAllText("$Root/run/daemon-port")
      Check $case ($configured -eq '47002' -and $live -eq $configured) "configured=$configured active=$live backend restarts=$(Get-Content "$Root/run/restarts" -ErrorAction SilentlyContinue)"
      New-Item -ItemType Directory "$Root/opencode/2.5.2" | Out-Null
      Set-Text "$Root/opencode/2.5.2/opencode.exe" ''
      $legacy = "$Root/state/opencode/native.db"
      Set-Text $legacy 'fixture'
      Add-Content "$Root/config/opencode.env" "OPENCODE_DB=$legacy"
      $files = @("$Root/opencode/current.txt","$Root/config/install.conf","$Root/config/opencode.env","$Root/config/codenomad-rs.env")
      $original = (Get-FileHash $files).Hash -join ','
      foreach ($key in 'port','hostname','current.txt','install.conf','opencode.env','codenomad-rs.env','daemon.sha256','backend.sha256','start','listen') {
        $case = "I8-fail-$key"
        $refused = $false
        $blocked = $files | Where-Object { (Split-Path $_ -Leaf) -eq $key }
        if ($key -like '*.sha256') {
          $blocked = "$Root/run/$key"
          Set-Text $blocked 'unconfirmed'
        }
        if ($blocked) { (Get-Item $blocked).IsReadOnly = $true }
        try {
          & "$work/install.ps1" -Root $Root -Release A -OpenCode stub -Port 47004 -DaemonPort 47003 -TestMarkers "$Root/markers" -Plugins 'codenomad'
          $refused = $key -eq 'listen' -and $LASTEXITCODE -ne 0
        }
        catch {
          $refused = if ($blocked) { $_.Exception.GetBaseException() -is [UnauthorizedAccessException] }
                     elseif ($key -eq 'start') { $_.Exception.Message -eq 'start refused' }
                     elseif ($key -eq 'listen') { $_.Exception.Message -match 'health' }
                     else { $_.Exception.Message -eq "opencode service set $key failed" }
        }
        finally { if ($blocked) { (Get-Item $blocked).IsReadOnly = $false } }
        $same = $original -eq ((Get-FileHash $files).Hash -join ',') -and !(Get-ChildItem $Root -Recurse -Filter '*.tmp')
        $live = Get-Content "$Root/run/daemon-port" -ErrorAction SilentlyContinue
        $profile = Get-Content "$Root/run/profile-port"
        $dbKept = (Get-Content $legacy -ErrorAction SilentlyContinue) -eq 'fixture'
        $backend = Get-Content "$Root/run/backend-port"
        Check $case ($refused -and $same -and $dbKept -and $live -eq '47002' -and $profile -eq $live -and $backend -eq '47000') "preserved=$same db=$dbKept active=$live profile=$profile backend=$backend"
      }
      continue
    }
    if ($case -ne 'I2-log') { Set-Text "$Root/run/logs/supervisor.log" 'fixture' }
    Set-Text "$Root/previous.txt" 'P'
    Set-Text "$Root/releases/A/codenomad-rs.exe" ''
    if ($case -eq 'old-tool') {
      Copy-Item "$env:SystemRoot\System32\where.exe" "$Root/bin/cnrs-release.exe"
      $uErr = try { & "$work/update.ps1" -Root $Root -Release B; '' } catch { $_.Exception.Message }
      $rErr = try { & "$work/rollback.ps1" -Root $Root; '' } catch { $_.Exception.Message }
      $PSNativeCommandUseErrorActionPreference = $true
      $hJson = & "$work/health.real.ps1" -Root $Root -TimeoutSeconds 1 | ConvertFrom-Json
      $hRc = $LASTEXITCODE
      $PSNativeCommandUseErrorActionPreference = $false
      $current = Get-Pointer (Get-Layout $Root) 'current'
      $prev = Get-Pointer (Get-Layout $Root) 'previous'
      $active = [IO.File]::ReadAllText("$Root/run/active")
      $starts = @(Get-Content "$Root/run/restarts" -ErrorAction SilentlyContinue)
      $ok = $uErr -like '*-Tools*' -and $rErr -like '*-Tools*' -and $hRc -eq 1 -and !$hJson.healthy -and $hJson.reason -like '*-Tools*' -and $current -eq 'A' -and $prev -eq 'P' -and $active -eq 'A' -and !$starts
      Check $case $ok "update=$uErr rollback=$rErr health=$($hJson.reason) current=$current previous=$prev active=$active starts=$($starts -join ',')"
      continue
    }
    if ($case -like 'I4*' -or $case -in 'I5-manual','control-current') { Set-Text "$Root/current.txt" 'B'; Set-Text "$Root/previous.txt" 'A' }
    if ($case -eq 'I4-prior') { Set-Text "$Root/prior.txt" 'P' }
    if ($case -in 'I5-manual','control-current') { Set-Text "$Root/run/active" 'B' }
    try {
      if ($case -eq 'I5-manual') { & "$work/rollback.ps1" -Root $Root }
      else { & "$work/update.ps1" -Root $Root -Release B }
      $rc = $LASTEXITCODE
    }
    catch { $rc = $_.Exception.Message }
    $current = Get-Pointer (Get-Layout $Root) 'current'
    $prev = Get-Pointer (Get-Layout $Root) 'previous'
    $active = [IO.File]::ReadAllText("$Root/run/active")
    $starts = @(Get-Content "$Root/run/restarts" -ErrorAction SilentlyContinue)
    $ok = switch ($case) {
      control-current { $rc -eq 0 -and !$starts -and $prev -eq 'A' }
      I4 { $rc -eq 0 -and $active -eq 'B' -and $current -eq 'B' -and $prev -eq 'A' }
      I4-failed { $rc -eq 2 -and $current -eq 'A' -and $active -eq 'A' -and !$prev }
      I5-manual { $rc -eq 'A missing plugin' -and !$starts }
      I5 { $starts -notcontains 'A' -and $rc -eq 'A missing plugin' -and $current -eq 'B' }
      default { $rc -eq 2 -and $active -eq 'A' -and $current -eq 'A' -and $prev -eq 'P' }
    }
    Check $case $ok "exit=$rc current=$current previous=$prev active=$active starts=$($starts -join ',')"
  }
} finally { Remove-Item -LiteralPath $sandbox -Recurse -Force }
if ($failures) { exit 1 }
