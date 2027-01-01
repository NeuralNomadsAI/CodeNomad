# Writes `roots.blood` from Mozilla's roots as published by curl: https://curl.se/docs/caextract.html
# Usage: pwsh -NoProfile -File roots.ps1 <cacert.pem>, after checking the file against its published SHA-256.
param([Parameter(Mandatory)][string]$Pem)
$hash = (Get-FileHash $Pem).Hash.ToLower()
$date = (Select-String -Path $Pem -Pattern 'as of: (.*)$').Matches[0].Groups[1].Value
$inside = $false
$lines = foreach ($line in Get-Content $Pem) {
    if ($line -like '-----BEGIN*') { $inside = $true }
    if ($inside) { $line }
    if ($line -like '-----END*') { $inside = $false }
}
$head = "/// Mozilla's root certificates as of $date, written by ``roots.ps1`` from curl's cacert.pem,",
    "/// SHA-256 $hash.",
    '/// Mozilla Public License 2.0: https://mozilla.org/MPL/2.0/', 'namespace cn.tls', '', 'priv const MOZILLA_ROOTS: str = r"'
[IO.File]::WriteAllText("$PSScriptRoot\roots.blood", (($head -join "`n") + ($lines -join "`n") + "`n`"`n"))