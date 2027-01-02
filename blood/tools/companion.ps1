# Proves that the Blood server, started with --companion, can work beside a Rust one on the same OpenCode: see companion.mjs.
# On throwaway data: 19,200 sessions, 212 checkouts, ten agents at work, a Mission made from Blood, then its window closed.
# -Alone proves instead that Blood does all the work itself once the other CodeNomad is gone. -Folder is the settings folder that one
# has then, such as a copy of a real one.
# -Handover proves that Missions go from a real Rust server, killed, to Blood and back (`CODENOMAD_MISSIONS_ALONE`): none lost, none twice.
# Usage: pwsh -NoProfile -File blood\tools\companion.ps1 -Blood EXE [-Rust EXE] [-Seconds 90] [-NoControl] [-OpenCode EXE] [-Alone [-Folder DIR] | -Handover]
param(
    [Parameter(Mandatory)] [string] $Blood, [string] $Rust = 'R:\cn-blood\rust-app\app\codenomad-rs.exe', [int] $Seconds = 90, [switch] $NoControl, [switch] $Alone, [string] $Folder, [switch] $Handover,
    [string] $OpenCode = 'R:\cn-native-cli\opencode-2.6.7\node_modules\@opencode\cli\bin\opencode.exe',
    [string] $Root = (Join-Path ((Test-Path R:\cn-tmp) ? 'R:\cn-tmp' : [IO.Path]::GetTempPath()) "companion-$PID")
)
$env:CN_NODE = (Get-Command node.exe).Source; $env:CN_BLOOD = $Blood; $env:CN_SECONDS = $Seconds; $env:CN_CONTROL = $NoControl ? '' : '1'
$env:CN_OPENCODE = $OpenCode; $env:CN_ALONE = $Alone ? '1' : ''; $env:CN_PROFILE = $Folder; $env:CN_HANDOVER = $Handover ? '1' : ''; $env:CN_RUST = $Rust
& (Get-Process -Id $PID).Path -NoProfile -File "$PSScriptRoot\try.ps1" -Keep -Root $Root -Server $Rust -OpenCode $env:CN_OPENCODE -App "$PSScriptRoot\companion.cmd" -Fill "$PSScriptRoot\try-scale.mjs" -Desktop "cn-companion-$PID"
$said = @(Get-Content "$Root\app.log" -ErrorAction SilentlyContinue); $said
$passed = $said -match '^passed$'
if ($passed) { Remove-Item $Root -Recurse -Force -ErrorAction SilentlyContinue } else { "Profile and logs: $Root" }
exit [int](!$passed)
