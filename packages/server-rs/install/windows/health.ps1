# health.ps1 -Root <folder> [-TimeoutSeconds 45]
# The running backend must be releases\<current>\codenomad-rs.exe, answer an
# authenticated /api/meta with the persisted serverId and report its bundled
# plugins provisioned by this very process. Prints one JSON line; exit 1 otherwise.
param([Parameter(Mandatory)][string]$Root, [int]$TimeoutSeconds = 45)
. (Join-Path $PSScriptRoot 'common.ps1')
$L = Get-Layout $Root
$port = (Read-Env (Join-Path $L.Config 'install.conf'))['PORT']
$backendEnv = Join-Path $L.Config 'codenomad-rs.env'
$password = (Read-Env $backendEnv)['CNRS_SERVER_PASSWORD']
$verifier = Join-Path $L.Bin 'cnrs-release.exe'
$version = Get-Pointer $L 'current'
if (!(Test-IdentityTool $verifier)) {
  [ordered]@{ healthy = $false; version = $version; reason = 'installed cnrs-release.exe lacks identity support: rerun install.ps1 ... -Tools <folder>' } | ConvertTo-Json -Compress
  exit 1
}
$expected = [IO.Path]::GetFullPath((Join-Path $L.Releases "$version\codenomad-rs.exe"))
$deadline = [DateTime]::UtcNow.AddSeconds($TimeoutSeconds)
function Get-RequestTimeout {
  $remaining = [Math]::Ceiling(($deadline - [DateTime]::UtcNow).TotalSeconds)
  if ($remaining -le 0) { throw 'health check timed out' }
  $seconds = [Math]::Min(5.0, $remaining)
  $timeouts = @{ TimeoutSec = $seconds }
  if ($PSVersionTable.PSVersion -ge [version]'7.4') { $timeouts.OperationTimeoutSeconds = $seconds }
  $timeouts
}
$reason = 'starting'
while ([DateTime]::UtcNow -lt $deadline) {
  if ($reason -ne 'starting') {
    Start-Sleep -Seconds 1
    if ([DateTime]::UtcNow -ge $deadline) { break }
  }
  $id = Get-Pid $L 'rust'
  $process = if ($id) { Get-Process -Id $id -ErrorAction SilentlyContinue }
  if (!$process) { $reason = 'backend not running'; continue }
  if ($process.Path -ne $expected) { $reason = 'running binary is not the current release'; continue }
  try {
    $base = "http://127.0.0.1:$port"
    $timeouts = Get-RequestTimeout
    Invoke-RestMethod -NoProxy -Method Post "$base/api/auth/login" -ContentType 'application/json' -SessionVariable session `
      -Body (@{ username = 'codenomad'; password = $password } | ConvertTo-Json -Compress) @timeouts | Out-Null
    $timeouts = Get-RequestTimeout
    $meta = Invoke-RestMethod -NoProxy "$base/api/meta" -WebSession $session @timeouts
  } catch { $reason = 'meta unavailable'; continue }
  $releaseVersion = ([IO.File]::ReadAllText((Join-Path $L.Releases "$version\VERSION"))).Trim()
  if ("$($meta.serverVersion)" -ne $releaseVersion) { $reason = 'serverVersion differs from the current release VERSION'; continue }
  $global:LASTEXITCODE = 0
  $identity = "$(& $verifier identity $L.State $backendEnv windows 2>$null)".Trim()
  if ($LASTEXITCODE -or !$identity -or $identity -cne $meta.PSObject.Properties['serverId']?.Value) {
    $reason = 'serverId missing or differs from configuration'; continue
  }
  $statusFile = Join-Path $L.State 'host.data\plugin-provision.json'
  $status = if (Test-Path $statusFile) { Get-Content -Raw $statusFile | ConvertFrom-Json }
  if (!$status -or $status.state -ne 'provisioned' -or $status.pid -ne $id -or @($status.features).Count -ne $status.expected) { $reason = 'bundled plugins not provisioned'; continue }
  $field = { param($name) $p = $meta.PSObject.Properties[$name]; if ($p) { "$($p.Value)" } else { '' } }
  [ordered]@{ healthy = $true; version = $version; serverVersion = $meta.serverVersion; serverId = $meta.serverId; pid = $id; connections = $status.connections
    remoteUrl = & $field 'remoteUrl'; tlsFingerprint = & $field 'tlsFingerprint'
    plugins = @($status.features | ForEach-Object { [ordered]@{ feature = $_.feature; sha256 = $_.sha256; provider = $_.provider; ready = $_.ready } }) } |
    ConvertTo-Json -Compress -Depth 5
  exit 0
}
[ordered]@{ healthy = $false; version = $version; reason = $reason } | ConvertTo-Json -Compress
exit 1
