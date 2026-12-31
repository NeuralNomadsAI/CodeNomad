# Builds out\codenomad.exe (application) and out\codenomad-rs.exe (server). Needs `blood` and `clang` on PATH.
# Publishes nothing: a Blood build is never offered to users of the Rust application.
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot)
# Blood targets AVX2 machines by default.
if (!$env:BLOOD_CPU) { $env:BLOOD_CPU = 'x86-64-v2' }
New-Item -ItemType Directory out -Force | Out-Null
foreach ($target in @('cn.app.main.main', 'codenomad'), @('cn.server.main', 'codenomad-rs')) {
    blood --no-color build $target[0] -o "out\$($target[1]).exe"
    if ($LASTEXITCODE) { exit $LASTEXITCODE }
}
