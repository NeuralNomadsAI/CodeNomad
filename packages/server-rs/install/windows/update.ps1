# update.ps1 -Root <folder> -Release <release folder>
# Stages the release beside the others, keeps the running one in previous.txt,
# switches current.txt, restarts the backend (the OpenCode daemon keeps running)
# and rolls back automatically when the health check fails (exit 2).
param([Parameter(Mandatory)][string]$Root, [Parameter(Mandatory)][string]$Release)
. (Join-Path $PSScriptRoot 'common.ps1')
$L = Get-Layout $Root
Assert-PrivateTree $L
Assert-IdentityTool $L
$version = Install-Release $L $Release
$running = Get-Pointer $L 'current'
if (!$running) { throw 'not installed: run install.ps1' }
$health = Join-Path $PSScriptRoot 'health.ps1'
$previous = Get-Pointer $L 'previous'
$prior = Join-Path $L.Root 'prior.txt'
function Confirm-Health([switch]$Restart) {
  try {
    if ($Restart) { Request-Restart $L }
    & $health -Root $L.Root
    if ($LASTEXITCODE) { return }
  } catch { Write-Log $_.Exception.Message; return }
  [IO.File]::Delete($prior)
  Write-Log "release $version healthy"
  exit 0
}
if ($running -eq $version) {
  # current may have been published before the restart completed.
  Confirm-Health
  $running = $previous
  Write-Log "resuming update to $version"
} else {
  # Keep the older rollback pointer across either interrupted swap.
  if ($previous -ne $running) {
    if ($previous) { Set-Pointer $L 'prior' $previous } else { [IO.File]::Delete($prior) }
    Set-Pointer $L 'previous' $running
  }
  Set-Pointer $L 'current' $version
  Write-Log "updating $running -> $version"
}
Confirm-Health -Restart
Write-Log "release $version failed its health check: rolling back to $running"
Get-Content -LiteralPath (Join-Path $L.Run 'logs\supervisor.log') -Tail 5 -ErrorAction SilentlyContinue | ForEach-Object { Write-Log $_ }
# The failed release never becomes a rollback target.
Assert-RollbackTarget $L $running
Set-Pointer $L 'current' $running
$previousFile = Join-Path $L.Root 'previous.txt'
if (Test-Path -LiteralPath $prior) { [IO.File]::Move($prior, $previousFile, $true) } else { [IO.File]::Delete($previousFile) }
Request-Restart $L 30
& $health -Root $L.Root
if ($LASTEXITCODE) { throw "rollback to $running is unhealthy too" }
Write-Log "rolled back to $running"
exit 2
