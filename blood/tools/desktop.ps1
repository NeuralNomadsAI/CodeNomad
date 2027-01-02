# Runs Blood on app/desktop, the program that holds the window and its server.
# Usage: pwsh -NoProfile -File blood\tools\desktop.ps1 build cn.desktop.main -o <exe>   (or: check app\desktop)
# It depends on `cn.app` and `cn.server`, so it must be a member; only for the time of the command, since their own programs
# cannot be built meanwhile.
$ErrorActionPreference = 'Stop'
$file = "$(Split-Path $PSScriptRoot)\workspace.blood"
$before = [IO.File]::ReadAllText($file)
$with = $before.Replace('members: ["*", ', 'members: ["*", "app/desktop", ')
if ($with -eq $before -or $before.Contains('"app/desktop"')) { throw "Unexpected members in $file" }
$code = 1
try {
    [IO.File]::WriteAllText($file, $with)
    if (Get-Command blood -ErrorAction SilentlyContinue) { Push-Location (Split-Path $PSScriptRoot); blood --no-color @args; $code = $LASTEXITCODE; Pop-Location }
    else { & (Get-Process -Id $PID).Path -NoProfile -File "$PSScriptRoot\bl.ps1" --no-color @args; $code = $LASTEXITCODE }
} finally { [IO.File]::WriteAllText($file, $before) }
exit $code
