# Builds and runs the gallery, or the benchmark in a release build; the pictures land in OUT: gallery.ps1 [-Bench] [-Out FOLDER]
# The gallery is not a member of the application's workspace: it builds from a copy, in a workspace of its own.
param([switch]$Bench, [string]$Out = 'R:\cn-blood\richtext-gallery')
$src = "$Out\src"
$blood = Split-Path (Split-Path $PSScriptRoot)
robocopy "$blood\richtext" "$src\richtext" *.blood /S /PURGE /XD gallery /XF *_tests.blood | Out-Null
robocopy $PSScriptRoot "$src\gallery" *.blood /PURGE | Out-Null
robocopy "$blood\tools" "$src\tools" bl.ps1 fork-env.ps1 quiet.ps1 trim.ps1 | Out-Null
# The copy has no lock yet: lock it on the fork commit the application's pins.
. "$blood\tools\fork-env.ps1"
"Workspace {`n    toolchain: `"$bloodVersion`"`n    members: [`"*`"]`n}`n" | Set-Content "$src\workspace.blood"
$bl = "$src\tools\bl.ps1"
$entry, $kind = if ($Bench) { 'cn.richtext.gallery.bench.main', '--release' } else { 'cn.richtext.gallery.main', '--dev' }
$exe = "$Out\$(if ($Bench) { 'bench' } else { 'gallery' }).exe"
pwsh -NoProfile -File $bl pkg lock
if ($LASTEXITCODE) { exit $LASTEXITCODE }
pwsh -NoProfile -File $bl build $entry $kind -o $exe
if ($LASTEXITCODE) { exit $LASTEXITCODE }
Push-Location $Out
& $exe
Pop-Location
