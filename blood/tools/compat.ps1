# Proves that the Blood server can live with a data folder of the Rust one, on throwaway data: see compat.mjs.
# Usage: $env:CN_NODE = (Get-Command node).Source; $env:CN_OTHER_SERVER = '<codenomad blood server exe>'
#        $env:CN_RUST_SERVER = '<codenomad-rs exe>'   # the one run.ps1 uses when unset
#        pwsh -NoProfile -File blood\client\live\run.ps1 -Program blood\tools\compat.ps1
# $env:CN_COMPAT = 'round', 'both' or 'kill' runs one part. $env:CN_COMPAT_DATA = a new folder on a ReFS drive tries that file system.
if (!$env:CN_RUST_SERVER) { $env:CN_RUST_SERVER = 'R:\cn-cargo\rune-bump\debug\codenomad-rs.exe' }
$env:CN_COMPAT_ROOT = Split-Path $env:CN_LIVE_REPOSITORY
# Made-up bot tokens, sealed for this Windows account as both servers seal them.
function Seal($name, $token) {
    $utf8 = [Text.Encoding]::UTF8
    [Convert]::ToBase64String([Security.Cryptography.ProtectedData]::Protect($utf8.GetBytes($token), $utf8.GetBytes("codenomad.$name-token.v1"), 'CurrentUser'))
}
$env:CN_COMPAT_SEALED = @{
    telegram = Seal 'telegram.bot' "123456789:$('A' * 35)"; slack = Seal 'slack.bot' "xoxb-1234567890-$('a' * 24)"
    slackApp = Seal 'slack.app' "xapp-1-A0123456789-1234567890-$('a' * 32)"; discord = Seal 'discord.bot' "MTIzNDU2Nzg5MDEyMzQ1Njc4.Gabcde.$('a' * 38)"
} | ConvertTo-Json -Compress
& $env:CN_NODE "$PSScriptRoot\compat.mjs" ($env:CN_COMPAT ? $env:CN_COMPAT : 'all')
exit $LASTEXITCODE
