# Draws the sample application to a picture, without a window. Usage: pwsh -NoProfile -File blood\tools\shot.ps1 OUT.png [WIDTH HEIGHT [SCREEN [LOOK]]]; app/shot_looks.blood names both
$exe = 'R:\cn-blood\out\' + (Split-Path (Split-Path (Split-Path $PSScriptRoot)) -Leaf) + '-shot.exe'
New-Item -ItemType Directory -Force (Split-Path $exe) | Out-Null
$out = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($args[0])
pwsh -NoProfile -File "$PSScriptRoot\bl.ps1" build cn.app.shot.main --dev -o $exe
if ($LASTEXITCODE) { exit 1 }
$w = if ($args[1]) { $args[1] } else { 1280 }; $h = if ($args[2]) { $args[2] } else { 800 }
$p = Start-Process $exe -ArgumentList (@("`"$out`"", $w, $h) + @($args[3..4] | Where-Object { $_ })) -WindowStyle Hidden -Wait -PassThru
if ($p.ExitCode) { "No picture (code $($p.ExitCode))"; exit 1 }
$out
