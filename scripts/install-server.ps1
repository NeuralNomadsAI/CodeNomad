<#
.SYNOPSIS
  Install standalone CodeNomad Rust server (`codenomad-rs.exe` + `public/` + `plugins/`) on Windows x64.
.EXAMPLE
  irm https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.ps1 | iex
#>
param(
  [ValidateSet('stable', 'preview', 'alpha')]
  [string]$Channel = $(if ($env:CODENOMAD_UPDATE_FEED) { $env:CODENOMAD_UPDATE_FEED } else { 'stable' }),
  [string]$InstallDir = $(if ($env:CODENOMAD_SERVER_DIR) { $env:CODENOMAD_SERVER_DIR } else { Join-Path $env:LOCALAPPDATA 'Programs\CodeNomad Server' }),
  [string]$Repo = $(if ($env:CODENOMAD_GITHUB_REPO) { $env:CODENOMAD_GITHUB_REPO } else { 'NeuralNomadsAI/CodeNomad' })
)

$ErrorActionPreference = 'Stop'
$Target = 'windows-x86_64-server'
$Headers = @{ Accept = 'application/vnd.github+json'; 'User-Agent' = 'codenomad-server-installer' }

$Releases = Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/releases?per_page=100" -Headers $Headers
$Eligible = @($Releases | Where-Object {
  -not $_.draft -and ($_.assets | Where-Object { $_.name -eq 'latest-rune.json' })
})
if ($Channel -eq 'stable') {
  $Eligible = @($Eligible | Where-Object { -not $_.prerelease -and $_.tag_name -notmatch '(?i)-alpha([.-]|$)' })
} elseif ($Channel -eq 'preview') {
  $Eligible = @($Eligible | Where-Object { $_.tag_name -notmatch '(?i)-alpha([.-]|$)' })
}
$Picked = $Eligible | Sort-Object -Property published_at -Descending | Select-Object -First 1
if (-not $Picked) {
  throw "No matching release with latest-rune.json found for channel '$Channel'."
}

$Tag = $Picked.tag_name
$Manifest = Invoke-RestMethod -Uri "https://github.com/$Repo/releases/download/$Tag/latest-rune.json" -Headers $Headers
$Entry = $Manifest.platforms.$Target
if (-not $Entry) {
  throw "Release $($Manifest.version) does not publish standalone target '$Target'."
}
if (-not ($Entry.url -like 'https://*')) {
  throw "Refusing non-HTTPS download URL: $($Entry.url)"
}

$TempRoot = Join-Path ([System.IO.Path]::GetTempPath()) ("cn-srv-install-" + [System.Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Force -Path $TempRoot | Out-Null
try {
  $Archive = Join-Path $TempRoot 'server.zip'
  Write-Host "Downloading codenomad-rs $($Manifest.version) ($Target) from $Tag..."
  Invoke-WebRequest -Uri $Entry.url -OutFile $Archive -UseBasicParsing

  if ($Entry.sha256) {
    $Actual = (Get-FileHash -LiteralPath $Archive -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($Actual -ne $Entry.sha256.ToLowerInvariant()) {
      throw "SHA-256 mismatch: expected $($Entry.sha256), got $Actual"
    }
  }

  $Stage = Join-Path $TempRoot 'stage'
  Expand-Archive -LiteralPath $Archive -DestinationPath $Stage -Force
  if (-not (Test-Path -LiteralPath (Join-Path $Stage 'codenomad-rs.exe') -PathType Leaf) -or
      -not (Test-Path -LiteralPath (Join-Path $Stage 'public\index.html') -PathType Leaf) -or
      -not (Test-Path -LiteralPath (Join-Path $Stage 'plugins') -PathType Container)) {
    throw 'Archive is incomplete (missing codenomad-rs.exe, public\index.html, or plugins\).'
  }

  $Parent = Split-Path -Parent $InstallDir
  if ($Parent) { New-Item -ItemType Directory -Force -Path $Parent | Out-Null }
  $OldDir = "$InstallDir.old.$PID"
  if (Test-Path -LiteralPath $InstallDir) {
    Move-Item -LiteralPath $InstallDir -Destination $OldDir -Force
  }
  try {
    Move-Item -LiteralPath $Stage -Destination $InstallDir -Force
  } catch {
    if (Test-Path -LiteralPath $OldDir) { Move-Item -LiteralPath $OldDir -Destination $InstallDir -Force }
    throw
  }
  if (Test-Path -LiteralPath $OldDir) { Remove-Item -LiteralPath $OldDir -Recurse -Force -ErrorAction SilentlyContinue }

  $UserPath = [Environment]::GetEnvironmentVariable('Path', 'User')
  $Parts = @($UserPath -split ';' | Where-Object { $_ })
  if ($Parts -notcontains $InstallDir) {
    [Environment]::SetEnvironmentVariable('Path', (($Parts + $InstallDir) -join ';'), 'User')
    Write-Host "Added $InstallDir to your user PATH (reopen your terminal to pick it up)."
  }

  Write-Host "Installed codenomad-rs $($Manifest.version) to $InstallDir"
  Write-Host "Start:   codenomad-rs serve --generate-token"
  Write-Host "Upgrade: codenomad-rs --upgrade"
} finally {
  Remove-Item -LiteralPath $TempRoot -Recurse -Force -ErrorAction SilentlyContinue
}
