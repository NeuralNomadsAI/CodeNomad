# Tries the Blood application against reality: a private OpenCode and an existing Rust server in a throwaway
# profile, with a test repository that already has two sessions. Nothing of the user's own CodeNomad or
# OpenCode is read or written; ports are free ones. Closing the application stops everything and removes
# the profile. All children are in one Job Object, so nothing outlives this script.
# OpenCode asks before every shell command and file edit. A file "restart" in the profile, holding "server" or
# "opencode", restarts that one; "renewed" restarts the server with another certificate for the same key.
# Usage: pwsh -NoProfile -File blood\tools\try.ps1 [-Visible] [-Build] [-Keep] [-Desktop name] [-Second] [-Pair]
#   -Visible  the window opens on the user's desktop instead of the hidden one (only with their consent)
#   -Build    rebuilds the application (it is built once when missing)
#   -Keep     keeps the profile and the logs
#   -Desktop  the hidden desktop: one per trial, for trials at the same time
#   -Second   adds a second server, with its own OpenCode, to the first one's saved servers
#   -Pair     the first server also listens over HTTPS on the Hyper-V switch and prints a pairing link
#   -Fill     a script that fills the profile, as heavy-fill.mjs does
#   -Rust     -App is the Rust application: it takes the address and the password from its environment
#   -Log      request-log.mjs stands between the application and the server (requests.jsonl in the profile) and
#             between the server and OpenCode (opencode-requests.jsonl)
#   -Slow     the application reaches the first server through try-slow.mjs, whose worktree answers take this long (ms)
param(
    [switch] $Visible, [switch] $Build, [switch] $Keep, [switch] $Rust, [switch] $Log, [string] $Fill, [switch] $Second, [switch] $Pair,
    [string] $App = 'R:\cn-blood\out\cn-try-app.exe',
    [string] $Server = 'R:\cn-cargo\rune-bump\debug\codenomad-rs.exe',
    [string] $OpenCode = 'R:\cn-native-cli\opencode-2.6.7\node_modules\@opencode\cli\bin\opencode.exe',
    [string] $Desktop = 'cn-try',
    [string] $Root, [string] $Remote, [int] $Slow, [switch] $Inner
)
$ErrorActionPreference = 'Stop'

if (!$Inner) {
    foreach ($file in $Server, $OpenCode) { if (!(Test-Path $file)) { "Missing: $file"; exit 2 } }
    if ($Build -or !(Test-Path $App)) {
        & (Get-Process -Id $PID).Path -NoProfile -File "$PSScriptRoot\bl.ps1" build cn.app.main.main --dev -o $App
        if ($LASTEXITCODE) { exit $LASTEXITCODE }
    }
    if (!$Root) { $Root = Join-Path ((Test-Path R:\cn-tmp) ? 'R:\cn-tmp' : [IO.Path]::GetTempPath()) ('cn-try-' + [Guid]::NewGuid().ToString('N').Substring(0, 8)) }
    New-Item -ItemType Directory $Root -Force | Out-Null
    $pass = @('-NoProfile', '-File', $PSCommandPath, '-Inner', '-Root', $Root, '-App', $App, '-Server', $Server, '-OpenCode', $OpenCode, '-Desktop', $Desktop)
    if ($Visible) { $pass += '-Visible' }
    if ($Second) { $pass += '-Second' }
    if ($Pair) { $pass += '-Pair' }
    if ($Rust) { $pass += '-Rust' }
    if ($Log) { $pass += '-Log' }
    if ($Fill) { $pass += '-Fill', $Fill }
    if ($Slow) { $pass += '-Slow', $Slow }
    try { & (Get-Process -Id $PID).Path @pass; $code = $LASTEXITCODE }
    finally {
        if (!$Keep) {
            for ($i = 0; $i -lt 20 -and (Test-Path $Root); $i++) { Remove-Item $Root -Recurse -Force -ErrorAction SilentlyContinue; Start-Sleep -Milliseconds 500 }
        }
        if (Test-Path $Root) { "Profile and logs: $Root" }
    }
    exit $code
}

. "$PSScriptRoot\job.ps1"

function Free-Port { $l = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 0); $l.Start(); $p = $l.LocalEndpoint.Port; $l.Stop(); $p }
function Secret { [Guid]::NewGuid().ToString('N').Substring(0, 12) }
function Wait-For($what, [scriptblock] $check) {
    for ($i = 0; $i -lt 600; $i++) { $v = & $check; if ($v) { return $v }; Start-Sleep -Milliseconds 100 }
    throw "Timed out waiting for $what (logs in $Root, rerun with -Keep)"
}
function Start-Quiet($file, [string[]] $arguments, $log) {
    Start-Process -FilePath $file -ArgumentList $arguments -WorkingDirectory $Root -WindowStyle Hidden -PassThru `
        -RedirectStandardOutput "$Root\$log.log" -RedirectStandardError "$Root\$log.err"
}

# A private profile: nothing inherited that names a store, a credential or an installation.
$git = Split-Path (Get-Command git.exe).Source
$node = (Get-Command node.exe).Source
$pwshHome = Split-Path (Get-Process -Id $PID).Path
foreach ($name in @(Get-ChildItem env: | ForEach-Object Name)) {
    if ($name -match '^(OPENCODE_|CNRS_|CODENOMAD_(?!DRAW_TWICE$)|CLI_|XDG_|GIT_|AWS_|AZURE_|GOOGLE_|CLOUDSDK_|npm_)|(_API_KEY|_TOKEN|_PASSWORD)$') { Remove-Item "env:$name" }
}
$home_ = "$Root\home"
$dirs = @{
    HOME = $home_; USERPROFILE = $home_; APPDATA = "$home_\AppData\Roaming"; LOCALAPPDATA = "$home_\AppData\Local"
    TEMP = "$Root\tmp"; TMP = "$Root\tmp"; XDG_CONFIG_HOME = "$home_\.config"; XDG_DATA_HOME = "$home_\.local\share"
    XDG_STATE_HOME = "$home_\.local\state"; XDG_CACHE_HOME = "$home_\.cache"; OPENCODE_CONFIG_DIR = "$Root\opencode-config"
}
foreach ($d in $dirs.GetEnumerator()) { New-Item -ItemType Directory $d.Value -Force | Out-Null; Set-Item "env:$($d.Key)" $d.Value }
$env:HOMEDRIVE = Split-Path $home_ -Qualifier; $env:HOMEPATH = $home_.Substring($env:HOMEDRIVE.Length)
$env:PATH = @((Split-Path $OpenCode), $git, "$env:SystemRoot\System32", $env:SystemRoot, $pwshHome) -join ';'
$env:OPENCODE_DB = "$Root\opencode.db"
$env:OPENCODE_DISABLE_MODELS_FETCH = '1'; $env:OPENCODE_DISABLE_AUTOUPDATE = '1'
$env:OPENCODE_DISABLE_PROJECT_CONFIG = '1'; $env:OPENCODE_CONFIG_PROJECT_DISABLE = '1'
# The only provider is try-model.mjs, on this machine: no real model can be called.
$model = Start-Quiet $node "`"$PSScriptRoot\try-model.mjs`"", "`"$Root\model.port`"" 'model'
$modelPort = Wait-For 'the trial model' { if ($model.HasExited) { throw (Get-Content "$Root\model.err" -Raw) }; Get-Content "$Root\model.port" -Raw -ErrorAction SilentlyContinue }
$env:OPENCODE_CONFIG_CONTENT = '{"update":"disable","model":"trial/trial","enabled_providers":["trial"],"disabled_providers":["opencode"],"permissions":[{"action":"shell","resource":"*","effect":"ask"},{"action":"edit","resource":"*","effect":"ask"}],"providers":{"trial":{"package":"@opencode/ai/providers/openai-compatible","settings":{"baseURL":"http://127.0.0.1:' + $modelPort.Trim() + '/v1","apiKey":"none"},"models":{"trial":{},"trial2":{}}}}}'
# Disabling it refuses direct pairing too; no tunnel opens without `--remote-control`.
if (!$Pair) { $env:CODENOMAD_REMOTE_CONTROL = 'disabled' }
# A hidden desktop does not hide a Windows notification: it pops up on the user's.
if (!$Visible) { $env:CODENOMAD_QUIET_TOASTS = '1' }
# A debug build of the server runs Missions only when asked; everything it writes for them stays in this profile.
$env:CODENOMAD_MISSIONS_ENGINE = 'server'

function Start-Daemon($log) { Start-Quiet $OpenCode 'serve', '--service', '--hostname', '127.0.0.1', '--port', '0', '--print-logs' $log }
function Start-Web($side, $port, $password, [string[]] $extra, $log) {
    # The steps name what they press in English.
    New-Item -ItemType Directory "$side\server" -Force | Out-Null
    if (!(Test-Path "$side\server\config.yaml")) { Set-Content "$side\server\config.yaml" "ui:`n  settings:`n    locale: en" }
    $env:CODENOMAD_SERVER_PASSWORD = $password
    Start-Quiet $Server (@('serve', '--config', "`"$side\server\config.json`"", '--http=true', '--http-port', "$port", '--workspace-root', "`"$side`"") + $extra) $log
    Remove-Item env:CODENOMAD_SERVER_PASSWORD
}

function Fill-Profile([hashtable] $vars) {
    $vars.TRY_ROOT = $Root
    foreach ($v in $vars.GetEnumerator()) { Set-Item "env:$($v.Key)" $v.Value }
    & $node $Fill | Out-Host
    if ($LASTEXITCODE) { throw "$Fill failed" }
    foreach ($v in $vars.Keys) { Remove-Item "env:$v" }
}

# One server with its OpenCode, whose folder and test repository with its sessions are under $side.
function Start-Side($side, $repository, [string[]] $titles, [string[]] $extra, $suffix) {
    $repo = "$side\$repository"
    New-Item -ItemType Directory $repo -Force | Out-Null
    Set-Content "$repo\README.md" '# Trial repository'
    git -C $repo init -q
    git -C $repo add README.md
    # OpenCode names a project after its remote: it comes before the sessions.
    if ($Remote) { git -C $repo remote add origin $Remote }
    git -C $repo -c user.name=Trial -c user.email=trial@example.invalid commit -q -m 'first commit'

    $daemon = Start-Daemon "opencode$suffix"
    $service = Wait-For 'OpenCode' {
        if ($daemon.HasExited) { throw "OpenCode stopped: $(Get-Content "$Root\opencode$suffix.err" -Tail 20)" }
        Get-Content "$($env:XDG_STATE_HOME)\opencode\service.json" -Raw -ErrorAction SilentlyContinue | ConvertFrom-Json
    }
    $auth = @{ Authorization = 'Basic ' + [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes("opencode:$($service.password)")) }
    # It writes its address before it can answer: on a busy machine that takes seconds.
    Wait-For 'OpenCode to answer' {
        try { Invoke-RestMethod "$($service.url.TrimEnd('/'))/api/session" -Headers $auth -TimeoutSec 60 | Out-Null; $true }
        catch { if ("$($_.ErrorDetails.Message)" -notmatch 'service_starting') { throw } }
    } | Out-Null
    if ($Fill -and !$suffix) { Fill-Profile @{ TRY_REPO = $repo; TRY_OPENCODE = $service.url.TrimEnd('/'); TRY_AUTH = $auth.Authorization } }
    foreach ($title in $titles) {
        $body = @{ location = @{ directory = $repo }; title = $title } | ConvertTo-Json -Compress
        Invoke-RestMethod "$($service.url.TrimEnd('/'))/api/session" -Method Post -Headers $auth -ContentType 'application/json' -Body $body -TimeoutSec 60 | Out-Null
    }

    if ($Log -and !$suffix) {
        # The server finds OpenCode through a copy of its registration that names a relay. Restarting OpenCode
        # would leave the copy pointing at the old one.
        $relay = Free-Port
        $null = Start-Quiet $node "`"$PSScriptRoot\request-log.mjs`"", "$(([Uri]$service.url).Port)", "$relay", "`"$Root\opencode-requests.jsonl`"" 'opencode-requests'
        New-Item -ItemType Directory "$Root\logged\opencode" -Force | Out-Null
        $service.url = "http://127.0.0.1:$relay"
        $service | ConvertTo-Json | Set-Content "$Root\logged\opencode\service.json"
        $env:XDG_STATE_HOME = "$Root\logged"
    }
    $port = Free-Port
    $password = Secret
    $web = Start-Web $side $port $password $extra "server$suffix"
    $url = "http://127.0.0.1:$port"
    Wait-For 'the server' {
        if ($web.HasExited) { throw "The server stopped: $(Get-Content "$Root\server$suffix.err" -Tail 20)" }
        try { Invoke-WebRequest "$url/api/meta" -SkipHttpErrorCheck -TimeoutSec 2 } catch {}
    } | Out-Null
    @{ url = $url; port = $port; password = $password; repository = $repo; state = $env:XDG_STATE_HOME; daemon = $daemon; web = $web }
}

# `pair` prints a link to a terminal only: it runs in a hidden console whose screen is then read.
function Pairing-Link($config, $address) {
    Set-Content "$Root\pair.ps1" @"
`$ui = `$Host.UI.RawUI
`$ui.BufferSize = [Management.Automation.Host.Size]::new(400, 3000)
Clear-Host
& '$Server' pair --address $address --config '$config'
`$cells = `$ui.GetBufferContents([Management.Automation.Host.Rectangle]::new(0, 0, 399, `$ui.CursorPosition.Y))
Set-Content '$Root\pair.txt' @(for (`$y = 0; `$y -lt `$cells.GetLength(0); `$y++) { (-join `$(for (`$x = 0; `$x -lt 400; `$x++) { `$cells[`$y, `$x].Character })).TrimEnd() })
"@
    Start-Process (Get-Process -Id $PID).Path -ArgumentList '-NoProfile', '-File', "`"$Root\pair.ps1`"" -WindowStyle Hidden -Wait
    $link = @(Get-Content "$Root\pair.txt") -match '^https://' | Select-Object -First 1
    if (!$link) { throw "No pairing link: $(Get-Content "$Root\pair.txt" -Raw)" }
    $link
}

$extra = @('--https=false')
if ($Pair) {
    # The Hyper-V switch address: pairing needs one that is not loopback, and only this PC and its VMs reach it.
    $address = (Get-NetIPAddress -AddressFamily IPv4 | Where-Object InterfaceAlias -match 'Default Switch').IPAddress
    if (!$address) { throw '-Pair needs the Hyper-V Default Switch.' }
    $extra = '--https=true', '--host', $address, '--https-port', "$(Free-Port)"
}
$first = Start-Side $Root 'trial-repository' 'First trial session', 'Second trial session' $extra ''
$url, $password, $repo, $daemon, $web = $first.url, $first.password, $first.repository, $first.daemon, $first.web
if ($Fill) { Fill-Profile @{ TRY_REPO = $repo; TRY_SERVER = $url; TRY_PASSWORD = $password } }
$appUrl = $url
if ($Log) {
    $relay = Free-Port
    $null = Start-Quiet $node "`"$PSScriptRoot\request-log.mjs`"", "$($first.port)", "$relay", "`"$Root\requests.jsonl`"" 'requests'
    $appUrl = "http://127.0.0.1:$relay"
}
if ($Slow) {
    $null = Start-Quiet $node "`"$PSScriptRoot\try-slow.mjs`"", $appUrl, $Slow, "`"$Root\slow.port`"", "`"$Root\slow.log`"" 'slow'
    $appUrl = "http://127.0.0.1:$((Wait-For 'the slow server' { Get-Content "$Root\slow.port" -Raw -ErrorAction SilentlyContinue }).Trim())"
}
if ($Rust) { $env:RUNE_BACKEND = "$appUrl/"; $env:RUNE_PASSWORD = $password; $env:RUNE_STATE_DIR = "$Root\rust-state" }
$pairing = if ($Pair) { Pairing-Link "$Root\server\config.json" $address }
$other = $null
if ($Second) {
    # Another computer's server: its own OpenCode, saved in the first server's list.
    $kept = @{}
    foreach ($name in 'XDG_CONFIG_HOME', 'XDG_DATA_HOME', 'XDG_STATE_HOME', 'XDG_CACHE_HOME', 'OPENCODE_CONFIG_DIR', 'OPENCODE_DB') {
        $kept[$name] = (Get-Item "env:$name").Value
        Set-Item "env:$name" "$Root\second\$($name.ToLower())"
    }
    New-Item -ItemType Directory "$Root\second" -Force | Out-Null
    $side = Start-Side "$Root\second" 'other-repository' 'Other server session' '--https=false' '-second'
    $other = @{ url = $side.url; password = $side.password; repository = $side.repository; state = $side.state }
    foreach ($e in $kept.GetEnumerator()) { Set-Item "env:$($e.Key)" $e.Value }
    Invoke-RestMethod "$url/api/auth/login" -Method Post -ContentType 'application/json' -SessionVariable login `
        -Body (@{ username = 'codenomad'; password = $password } | ConvertTo-Json) | Out-Null
    Invoke-RestMethod "$url/api/storage/state/ui" -Method Patch -WebSession $login -ContentType 'application/json' `
        -Body (@{ remoteServers = @(@{ id = 'second'; name = 'Second server'; baseUrl = $other.url; skipTlsVerify = $false }) } | ConvertTo-Json -Depth 4) | Out-Null
    "Second     $($other.url), password $($other.password)"
}

"Server     $url"
"Password   $password"
"Repository $repo"
if ($pairing) { "Pairing    $pairing" }
"Close the application window to stop everything."
# Creating $Root\again before closing the window opens it once more on the same server and profile; an address
# written in it is the one it is opened on. With $Root\once there, it draws each picture once from then on.
do {
    $given = "$(Get-Content "$Root\again" -Raw -ErrorAction SilentlyContinue)".Trim()
    $to = $Rust ? '' : ('"{0}"' -f ($given ? $given : $appUrl))
    if (Test-Path "$Root\once") { Remove-Item env:CODENOMAD_DRAW_TWICE -ErrorAction SilentlyContinue }
    $command = "cmd.exe /s /c `"`"$App`" $to >> `"$Root\app.log`" 2>&1`""
    Remove-Item "$Root\again" -ErrorAction SilentlyContinue
    $appPid = & 'D:\opencode_bundles-work\hidden-desktop\launch-hidden.ps1' -CommandLine $command -WorkingDirectory $Root -Desktop $Desktop -Visible:$Visible
    @{ root = $Root; url = $url; password = $password; repository = $repo; second = $other; pairing = $pairing; desktop = $(if ($Visible) { '' } else { $Desktop }); pid = $appPid; opencode = $daemon.Id } |
        ConvertTo-Json | Set-Content "$Root\try.json"
    $restarts = 0
    while (Get-Process -Id $appPid -ErrorAction SilentlyContinue) {
        if (Test-Path "$Root\restart") {
            $which = (Get-Content "$Root\restart" -Raw).Trim()
            Remove-Item "$Root\restart"
            $restarts++
            # Each is one process that this script started; neither is ever stopped by its tree.
            if ($which -eq 'opencode') { Stop-Process -Id $daemon.Id -Force; [void]$daemon.WaitForExit(5000); $daemon = Start-Daemon "opencode$restarts" }
            else { if ($which -eq 'renewed') { $extra += '--tlsSANs', 'renewed.example' }; Stop-Process -Id $web.Id -Force; [void]$web.WaitForExit(5000); $web = Start-Web $Root $first.port $password $extra "server$restarts" }
            "Restarted $which."
        }
        Start-Sleep -Milliseconds 200
    }
    "The application closed."
} while (Test-Path "$Root\again")
