# Tries the client against a real, already built server: its own folder, a free port, no way out to the network.
# Usage: pwsh -NoProfile -File blood\tools\try-server.ps1 <codenomad-rs.exe>
param([Parameter(Mandatory)][string]$Server)
$ErrorActionPreference = 'Stop'
$root = Join-Path $env:TEMP "opencode\blood-trial-$PID"
$password = [guid]::NewGuid().ToString('N')
$probe = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 0); $probe.Start(); $port = $probe.LocalEndpoint.Port; $probe.Stop()
$start = [Diagnostics.ProcessStartInfo]::new($Server)
$start.CreateNoWindow = $true; $start.UseShellExecute = $false; $start.WorkingDirectory = (New-Item -ItemType Directory -Force $root).FullName
foreach ($a in '--host', '127.0.0.1', '--https', 'false', '--http', 'true', '--http-port', $port, '--config', "$root\config.yaml", '--workspace-root', $root, '--username', 'trial', '--ui-no-update') { $start.ArgumentList.Add("$a") }
# Nothing of the user's reaches it: only what Windows needs, then a private home.
$keep = 'PATH', 'PATHEXT', 'SYSTEMROOT', 'WINDIR', 'COMSPEC', 'SYSTEMDRIVE', 'OS', 'NUMBER_OF_PROCESSORS', 'PROCESSOR_ARCHITECTURE', 'PROGRAMFILES'
foreach ($k in @($start.Environment.Keys)) { if ($k -notin $keep) { [void]$start.Environment.Remove($k) } }
foreach ($k in 'HOME', 'USERPROFILE', 'APPDATA', 'LOCALAPPDATA', 'ProgramData', 'TEMP', 'TMP', 'XDG_CONFIG_HOME', 'XDG_DATA_HOME', 'XDG_STATE_HOME', 'XDG_CACHE_HOME', 'OPENCODE_CONFIG_DIR') { $start.Environment[$k] = (New-Item -ItemType Directory -Force "$root\$k").FullName }
$start.Environment['OPENCODE_DB'] = "$root\opencode.db"
foreach ($k in 'HTTP_PROXY', 'HTTPS_PROXY', 'CODENOMAD_UPDATE_FEED') { $start.Environment[$k] = 'http://127.0.0.1:9' }
$start.Environment['NO_PROXY'] = '127.0.0.1,localhost'
$start.Environment['CODENOMAD_SERVER_PASSWORD'] = $password
$process = [Diagnostics.Process]::Start($start)
try {
    $code = 0
    foreach ($i in 1..100) {
        if ($process.HasExited) { throw "The server ended with code $($process.ExitCode)." }
        try { $code = (Invoke-WebRequest "http://127.0.0.1:$port/api/auth/status" -SkipHttpErrorCheck -TimeoutSec 2).StatusCode; break } catch { Start-Sleep -Milliseconds 200 }
    }
    if (!$code) { throw 'The server never answered.' }
    $env:CN_TRIAL_URL = "http://127.0.0.1:$port"; $env:CN_TRIAL_PASSWORD = $password
    $env:BLOOD_NO_VERDICT_CACHE = '1'; $env:BLOOD_TEST_TIMEOUT_MS = '180000'
    & pwsh -NoProfile -File "$PSScriptRoot\bl.ps1" test 'cn.client.stream.a real server is followed, answered and heard' --engine native
    $result = $LASTEXITCODE
} finally {
    if (!$process.HasExited) { $process.Kill(); [void]$process.WaitForExit(5000) }
    Remove-Item -Recurse -Force $root -ErrorAction SilentlyContinue
}
exit $result