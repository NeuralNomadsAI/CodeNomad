# Download and verify the pinned OpenCode CLI binary on Windows and expose its
# embedded Bun (BUN_BE_BUN=1) via `bun.cmd` / `bunx.cmd` shims. Requires no Node.js or npm.
[CmdletBinding()]
param(
  [switch]$AddToPath,
  [switch]$PrintBin
)

$ErrorActionPreference = 'Stop'
$repoRoot = Split-Path -Parent $PSScriptRoot
$manifest = Join-Path $repoRoot '.opencode-bun'

$rawArch = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }
$arch = switch ($rawArch) {
  'AMD64' { 'x64' }
  'ARM64' { 'arm64' }
  default { throw "Unsupported Windows architecture: $rawArch" }
}
$target = "windows-$arch"

$version = $null; $tarballUrl = $null; $integrity = $null
foreach ($line in Get-Content -LiteralPath $manifest) {
  $trimmed = $line.Trim()
  if (-not $trimmed -or $trimmed.StartsWith('#')) { continue }
  $parts = $trimmed -split '\s+'
  if ($parts[0] -eq 'version') { $version = $parts[1] }
  elseif ($parts[0] -eq $target) { $tarballUrl = $parts[1]; $integrity = $parts[2] }
}
if (-not $version -or -not $tarballUrl -or -not $integrity) {
  throw "Missing .opencode-bun entry for target $target"
}

$cacheRoot = if ($env:CODENOMAD_OPENCODE_BUN_CACHE) { $env:CODENOMAD_OPENCODE_BUN_CACHE }
  elseif ($env:RUNNER_TOOL_CACHE) { Join-Path $env:RUNNER_TOOL_CACHE 'codenomad-opencode-bun' }
  elseif ($env:XDG_CACHE_HOME) { Join-Path $env:XDG_CACHE_HOME 'codenomad\opencode-bun' }
  elseif ($env:LOCALAPPDATA) { Join-Path $env:LOCALAPPDATA 'codenomad\opencode-bun' }
  else { Join-Path $HOME '.cache\codenomad\opencode-bun' }

$installDir = Join-Path $cacheRoot "$version\$target"
$binPath = Join-Path $installDir 'opencode.exe'
$stampPath = Join-Path $installDir '.integrity'
New-Item -ItemType Directory -Force -Path $installDir | Out-Null

function Write-AtomicFile([string]$dest, [string]$content, [Text.Encoding]$encoding) {
  $tmp = "$dest.tmp.$PID"
  [IO.File]::WriteAllText($tmp, $content, $encoding)
  Move-Item -Force -LiteralPath $tmp -Destination $dest
}

$valid = (Test-Path -LiteralPath $binPath) -and (Test-Path -LiteralPath $stampPath) -and (([string](Get-Content -LiteralPath $stampPath -Raw)).Trim() -eq $integrity)
if (-not $valid) {
  $tmpDir = Join-Path $installDir ".tmp.$PID"
  New-Item -ItemType Directory -Force -Path $tmpDir | Out-Null
  try {
    $tgz = Join-Path $tmpDir 'pkg.tgz'
    $lastError = $null
    for ($attempt = 1; $attempt -le 3; $attempt++) {
      try {
        Invoke-WebRequest -UseBasicParsing -Uri $tarballUrl -OutFile $tgz
        $lastError = $null
        break
      } catch {
        $lastError = $_
        if ($attempt -lt 3) { Start-Sleep -Seconds 2 }
      }
    }
    if ($lastError) { throw $lastError }
    $sha = [Security.Cryptography.SHA512]::Create()
    try {
      $stream = [IO.File]::OpenRead($tgz)
      try { $actual = 'sha512-' + [Convert]::ToBase64String($sha.ComputeHash($stream)) }
      finally { $stream.Dispose() }
    } finally { $sha.Dispose() }
    if ($actual -ne $integrity) {
      throw "Integrity mismatch for $tarballUrl (expected $integrity, got $actual)"
    }
    & tar.exe -xzf $tgz -C $tmpDir 'package/bin/opencode.exe'
    if ($LASTEXITCODE -ne 0) { throw "tar extraction failed with exit code $LASTEXITCODE" }
    Move-Item -Force -LiteralPath (Join-Path $tmpDir 'package\bin\opencode.exe') -Destination $binPath
    Write-AtomicFile $stampPath $integrity ([Text.UTF8Encoding]::new($false))
  } finally {
    Remove-Item -Recurse -Force -ErrorAction SilentlyContinue -LiteralPath $tmpDir
  }
}

$ascii = [Text.Encoding]::ASCII
if (-not (Test-Path -LiteralPath (Join-Path $installDir 'bun.cmd'))) {
  Write-AtomicFile (Join-Path $installDir 'bun.cmd') "@echo off`r`nsetlocal`r`nset `"BUN_BE_BUN=1`"`r`n`"%~dp0opencode.exe`" %*`r`n" $ascii
}
if (-not (Test-Path -LiteralPath (Join-Path $installDir 'bunx.cmd'))) {
  Write-AtomicFile (Join-Path $installDir 'bunx.cmd') "@echo off`r`nsetlocal`r`nset `"BUN_BE_BUN=1`"`r`n`"%~dp0opencode.exe`" x %*`r`n" $ascii
}
if (-not (Test-Path -LiteralPath (Join-Path $installDir 'bun'))) {
  Write-AtomicFile (Join-Path $installDir 'bun') "#!/bin/sh`ndir=`$(CDPATH= cd -- `"`$(dirname -- `"`$0`")`" && pwd)`nexec env BUN_BE_BUN=1 `"`$dir/opencode.exe`" `"`$@`"`n" $ascii
}
if (-not (Test-Path -LiteralPath (Join-Path $installDir 'bunx'))) {
  Write-AtomicFile (Join-Path $installDir 'bunx') "#!/bin/sh`ndir=`$(CDPATH= cd -- `"`$(dirname -- `"`$0`")`" && pwd)`nexec env BUN_BE_BUN=1 `"`$dir/opencode.exe`" x `"`$@`"`n" $ascii
}

if ($AddToPath) {
  $env:PATH = "$installDir;$env:PATH"
}

if ($PrintBin) { Write-Output $binPath } else { Write-Output $installDir }
