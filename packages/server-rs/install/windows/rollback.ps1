# rollback.ps1 -Root <folder>: swap current.txt and previous.txt, restart the backend, check health.
param([Parameter(Mandatory)][string]$Root)
. (Join-Path $PSScriptRoot 'common.ps1')
$L = Get-Layout $Root
Assert-IdentityTool $L
$running = Get-Pointer $L 'current'; $target = Get-Pointer $L 'previous'
Assert-RollbackTarget $L $target
Set-Pointer $L 'current' $target
Set-Pointer $L 'previous' $running
Write-Log "rolling back $running -> $target"
Request-Restart $L
& (Join-Path $PSScriptRoot 'health.ps1') -Root $L.Root
exit $LASTEXITCODE
