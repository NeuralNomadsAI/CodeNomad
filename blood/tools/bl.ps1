# Runs blood with this machine's toolchain and a cache per worktree, leaving 16 GB of RAM to the user.
# Usage: pwsh -NoProfile -File blood\tools\bl.ps1 check .   (from any folder of the worktree)
$env:PATH = "$env:LOCALAPPDATA\Programs\Blood\bin;$env:LOCALAPPDATA\Programs\LLVM\bin;$env:PATH"
$env:BLOOD_CC = "$env:LOCALAPPDATA\Programs\LLVM\bin\clang.exe"
$env:BLOOD_CPU = 'x86-64-v2'
$root = Split-Path $PSScriptRoot
$env:BLOOD_CACHE_DIR = 'R:\cn-blood\cache\' + (Split-Path (Split-Path $root) -Leaf)
Set-Location $root
# Children inherit it: the user's own programs come first.
(Get-Process -Id $PID).PriorityClass = 'BelowNormal'
while ((Get-CimInstance Win32_OperatingSystem).FreePhysicalMemory / 1MB -lt 17) { Start-Sleep -Seconds (Get-Random -Minimum 2 -Maximum 8) }
& blood @args
exit $LASTEXITCODE