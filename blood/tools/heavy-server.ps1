# Puts a server under the weight of a year of use, in the throwaway profile of try.ps1 filled by heavy-fill.mjs -Large:
# 19,197 sessions, 18,893 of them subagents, 212 checkouts, ten projects. OpenCode is real, its model is try-model.mjs.
# Usage: pwsh -NoProfile -File blood\tools\heavy-server.ps1 -Mode scale|endure|kill|crowd -Blood EXE -Rust EXE [-Out FOLDER]
#   scale   the same reads on both, in turn, -Rounds times: times, processor, memory. Nobody else builds meanwhile,
#           for five minutes at a time and fifteen minutes apart (quiet.ps1); the other modes leave them alone
#           CN_SAMPLE="at rest,all sessions" runs those steps again under sample.ps1, for a build with symbols
#   endure  ten conversations streaming and four windows, two of which leave and come back, for -Minutes: memory,
#           handles and threads, and each event held against what OpenCode said
#   kill    killed -Kills times while it writes: every answered write must be found again, and every file whole
#   crowd   -Clients requests at once, short then long
#           CN_SQUEEZE=3-8 leaves the server one processor between those minutes (an EXE outside R:\cn-blood, whose guard sets them)
#   -Small  500 sessions and one checkout, to try the script itself
param(
    [Parameter(Mandatory)][ValidateSet('scale', 'endure', 'kill', 'crowd')] [string] $Mode,
    [Parameter(Mandatory)] [string] $Blood, [Parameter(Mandatory)] [string] $Rust, [string] $Out = 'R:\cn-tmp\heavy-server-out',
    [int] $Rounds = 5, [int] $Minutes = 120, [int] $Kills = 30, [int] $Clients = 250, [switch] $Small, [switch] $Keep
)
$ErrorActionPreference = 'Stop'
New-Item -ItemType Directory $Out -Force | Out-Null
$env:HEAVY_LARGE = $Small ? '' : '1'
$env:CN_SMALL = $Small ? '1' : ''; $env:CN_MODE = $Mode; $env:CN_BLOOD = $Blood; $env:CN_RUST = $Rust; $env:CN_OUT = $Out; $env:CN_TOOLS = $PSScriptRoot
$env:CN_ROUNDS = $Rounds; $env:CN_MINUTES = $Minutes; $env:CN_KILLS = $Kills; $env:CN_CLIENTS = $Clients
$env:CN_NODE = (Get-Command node.exe).Source
# CN_SUFFIX lets two runs of a mode live side by side.
$root = "R:\cn-tmp\heavy-server-$Mode$env:CN_SUFFIX"
if (Test-Path $root) { Remove-Item $root -Recurse -Force }
& (Get-Process -Id $PID).Path -NoProfile -File "$PSScriptRoot\try.ps1" -Keep:$Keep -App "$PSScriptRoot\heavy-server.cmd" -Server $Rust -Root $root -Fill "$PSScriptRoot\heavy-fill.mjs" -Desktop "cn-heavy-server-$Mode$env:CN_SUFFIX"
Get-Content "$Out\$Mode.txt" -Tail 40
if (!(Get-Content "$Out\$Mode.txt" -Tail 1).StartsWith('ALL OK')) { exit 1 }
