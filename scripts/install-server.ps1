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

$InstallDir = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($InstallDir)
foreach ($Desktop in 'codenomad-rune', 'codenomad-rune.exe') {
  if (Test-Path -LiteralPath (Join-Path $InstallDir $Desktop)) {
    throw "Refusing to overwrite a CodeNomad desktop installation in $InstallDir."
  }
}

$Number = '(0|[1-9][0-9]{0,19})'
$StableVersion = "^$Number\.$Number\.$Number" + '(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$'
$Picked = $null
for ($Page = 1; $Page -le 20; $Page++) {
  $Batch = Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/releases?per_page=100&page=$Page" -Headers $Headers
  $Eligible = foreach ($Release in $Batch) {
    if ($Release.draft -or -not $Release.published_at -or $Release.assets.name -cnotcontains 'latest-rune.json') { continue }
    $Version = $Release.tag_name -creplace '^(?:rune-)?[vV]', ''
    if ($Version -cnotmatch '^[0-9][0-9A-Za-z.+-]*\z') { continue }
    $Candidate = [pscustomobject]@{
      Tag = $Release.tag_name
      Version = $Version
      Published = [DateTimeOffset]$Release.published_at
      Major = 0; Minor = 0; Patch = 0
    }
    if ($Channel -eq 'stable') {
      if ($Release.prerelease -or $Version -notmatch $StableVersion) { continue }
      $Candidate.Major = $Matches[1] -as [uint64]
      $Candidate.Minor = $Matches[2] -as [uint64]
      $Candidate.Patch = $Matches[3] -as [uint64]
      if ($null -in @($Candidate.Major, $Candidate.Minor, $Candidate.Patch)) { continue }
    } elseif ($Channel -eq 'preview' -and $Version -match '-alpha([.+-]|$)') { continue }
    $Candidate
  }
  $Picked = @($Picked; $Eligible) | Sort-Object Major, Minor, Patch, Published -Descending | Select-Object -First 1
  if ($Batch.Count -lt 100 -or ($Channel -ne 'stable' -and $Picked)) { break }
}
if (-not $Picked) {
  throw "No matching release with latest-rune.json found for channel '$Channel'."
}

$Tag = $Picked.Tag
$Manifest = Invoke-RestMethod -Uri "https://github.com/$Repo/releases/download/$Tag/latest-rune.json" -Headers $Headers
if ($Manifest.version -isnot [string] -or $Manifest.version -cne $Picked.Version) {
  throw "Manifest version does not match release $Tag."
}
$Entry = $Manifest.platforms.$Target
if (-not $Entry) {
  throw "Release $($Manifest.version) does not publish standalone target '$Target'."
}
if (-not ($Entry.url -like 'https://*')) {
  throw "Refusing non-HTTPS download URL: $($Entry.url)"
}

$TempRoot = Join-Path $InstallDir (".cn-stage." + [System.Guid]::NewGuid().ToString('N'))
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
  $Required = 'codenomad-rs.exe', 'public\index.html', 'plugins\codenomad\plugin.mjs'
  $Entries = 'codenomad-rs.exe', 'public', 'plugins'
  foreach ($Name in $Required) {
    if (-not (Test-Path -LiteralPath (Join-Path $Stage $Name) -PathType Leaf)) {
      throw "Archive is incomplete (missing $Name)."
    }
  }
  if (Test-Path -LiteralPath (Join-Path $Stage 'public\boot.js')) {
    $App = Get-Item -LiteralPath (Join-Path $Stage 'public\app.js') -Force -ErrorAction SilentlyContinue
    if (-not $App -or $App.PSIsContainer -or -not $App.Length) {
      throw 'Archive is incomplete (missing public\app.js).'
    }
  }
  $Existing = @(foreach ($Name in $Entries) {
    Get-Item -LiteralPath (Join-Path $InstallDir $Name) -Force -ErrorAction SilentlyContinue
  })
  if ($Existing.Count) {
    $Missing = $Required | Where-Object { -not (Test-Path -LiteralPath (Join-Path $InstallDir $_) -PathType Leaf) }
    if ($Missing -or ($Existing | Where-Object { $_.Attributes -band [IO.FileAttributes]::ReparsePoint })) {
      throw "Refusing to overwrite an unrecognized installation in $InstallDir."
    }
  }

  # Only swap the server payload. Keep the backup if rollback itself fails.
  $Backup = Join-Path $InstallDir (".cn-backup." + [System.Guid]::NewGuid().ToString('N'))
  New-Item -ItemType Directory -Path $Backup | Out-Null
  $Moves = [Collections.Stack]::new()
  try {
    foreach ($Name in $Entries) {
      $Dest = Join-Path $InstallDir $Name
      $Old = Join-Path $Backup $Name
      $New = Join-Path $Stage $Name
      if (Test-Path -LiteralPath $Dest) {
        Move-Item -LiteralPath $Dest -Destination $Old
        $Moves.Push(@($Old, $Dest))
      }
      Move-Item -LiteralPath $New -Destination $Dest
      $Moves.Push(@($Dest, $New))
    }
  } catch {
    foreach ($Move in $Moves) { Move-Item -LiteralPath $Move[0] -Destination $Move[1] }
    Remove-Item -LiteralPath $Backup
    throw
  }
  Remove-Item -LiteralPath $Backup -Recurse -Force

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
