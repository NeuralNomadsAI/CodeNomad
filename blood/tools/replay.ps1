# Starts replay.mjs in the throwaway profile of client/live/run.ps1: see replay.mjs.
# Usage: $env:CN_NODE = (Get-Command node).Source; $env:CN_OTHER_SERVER = '<codenomad blood server exe>'
#        $env:CN_RUST_SERVER = '<codenomad-rs exe>'; $env:CN_RUST_SOURCES = '<its checkout>'
#        pwsh -NoProfile -File blood\client\live\run.ps1 -Program blood\tools\replay.ps1
if (!$env:CN_RUST_SERVER) { $env:CN_RUST_SERVER = 'R:\cn-cargo\rune-bump\debug\codenomad-rs.exe' }
$env:CN_REPLAY_ROOT = Split-Path $env:CN_LIVE_REPOSITORY
& $env:CN_NODE "$PSScriptRoot\replay.mjs"
exit $LASTEXITCODE
