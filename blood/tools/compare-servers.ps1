# Starts the Blood server beside the Rust one of live\run.ps1, on the same OpenCode and repository, and
# compares their reads, or times them and then watches both at rest.
# Usage: $env:CN_NODE = (Get-Command node).Source; $env:CN_OTHER_SERVER = '<codenomad blood server exe>'
#        pwsh -NoProfile -File blood\client\live\run.ps1 -Program blood\tools\compare-servers.ps1
# With $env:CN_READS = '<file of reads>' it times those reads instead.
$ErrorActionPreference = 'Stop'
$root = Split-Path $env:CN_LIVE_REPOSITORY
Set-Content "$env:CN_LIVE_REPOSITORY\README.md" '# Trial repository', 'changed'
Set-Content "$env:CN_LIVE_REPOSITORY\new.txt" 'untracked'

$probe = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 0); $probe.Start(); $port = $probe.LocalEndpoint.Port; $probe.Stop()
$env:CODENOMAD_SERVER_PASSWORD = $env:CN_LIVE_PASSWORD
$other = Start-Process $env:CN_OTHER_SERVER -WindowStyle Hidden -PassThru -WorkingDirectory $root `
    -RedirectStandardOutput "$root\other.log" -RedirectStandardError "$root\other.err" `
    -ArgumentList 'serve', '--config', "`"$root\other\config.json`"", '--https=false', '--http=true', '--http-port', "$port", '--workspace-root', "`"$root`"", '--username', 'trial'
Remove-Item env:CODENOMAD_SERVER_PASSWORD
$url = "http://127.0.0.1:$port"
for ($i = 0; ; $i++) {
    if ($other.HasExited -or $i -gt 300) { throw "The other server did not answer: $(Get-Content "$root\other.err" -Tail 20)" }
    try { Invoke-WebRequest "$url/api/auth/status" -SkipHttpErrorCheck -TimeoutSec 2 | Out-Null; break } catch { Start-Sleep -Milliseconds 100 }
}

if (!$env:CN_READS) { & $env:CN_NODE "$PSScriptRoot\compare-servers.mjs" diff $env:CN_LIVE_URL $url; exit $LASTEXITCODE }
& $env:CN_NODE "$PSScriptRoot\compare-servers.mjs" time $env:CN_LIVE_URL $url $env:CN_READS
if ($LASTEXITCODE) { exit $LASTEXITCODE }

# At rest, signed in and with the repository open, no window connected.
Start-Sleep 20
$reference = Get-Process -Id (Get-NetTCPConnection -LocalPort ([uri]$env:CN_LIVE_URL).Port -State Listen)[0].OwningProcess
$processes = [ordered]@{ Rust = $reference; Blood = (Get-Process -Id $other.Id) }
$before = @{}; foreach ($p in $processes.GetEnumerator()) { $before[$p.Key] = $p.Value.TotalProcessorTime }
Start-Sleep 60
foreach ($p in $processes.GetEnumerator()) {
    $p.Value.Refresh()
    '{0}: idle CPU {1:n0} ms in 60 s, working set {2:n0} MB, private {3:n0} MB, {4} threads' -f $p.Key,
        ($p.Value.TotalProcessorTime - $before[$p.Key]).TotalMilliseconds, ($p.Value.WorkingSet64 / 1MB), ($p.Value.PrivateMemorySize64 / 1MB), $p.Value.Threads.Count
}
