# Plays compare-accounts.mjs on the private OpenCode of client\live\run.ps1; see that script for how to run it.
& $env:CN_NODE "$PSScriptRoot\compare-accounts.mjs"
exit $LASTEXITCODE
