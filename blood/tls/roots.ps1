# Writes `roots.c` from Mozilla's roots as published by curl: https://curl.se/docs/caextract.html
# Usage: pwsh -NoProfile -File roots.ps1 <cacert.pem>, after checking the file against its published SHA-256.
param([Parameter(Mandatory)][string]$Pem)
$hash = (Get-FileHash $Pem).Hash.ToLower()
$date = (Select-String -Path $Pem -Pattern 'as of: (.*)$').Matches[0].Groups[1].Value
$inside = $false
$lines = foreach ($line in Get-Content $Pem) {
    if ($line -like '-----BEGIN*') { $inside = $true; "    // $name" }
    if ($inside) { "    `"$line\n`"" }
    if ($line -like '-----END*') { $inside = $false }
    if ($line -match '^[^=#]') { $name = $line }
}
$head = "// Mozilla's root certificates as of $date, written by ``roots.ps1`` from curl's cacert.pem,",
    "// SHA-256 $hash.",
    '// Mozilla Public License 2.0: https://mozilla.org/MPL/2.0/',
    '#include <stddef.h>', '#include <stdint.h>', '#include <string.h>', '', 'static const char ROOTS[] ='
$tail = '    ;', '', '// The length, also when `cap` is too small and nothing is written.',
    'uint64_t cn_tls_mozilla(uint8_t *out, size_t cap) {',
    '    if (cap >= sizeof ROOTS - 1) memcpy(out, ROOTS, sizeof ROOTS - 1);', '    return sizeof ROOTS - 1;', '}', ''
[IO.File]::WriteAllText("$PSScriptRoot\roots.c", ($head + $lines + $tail) -join "`n")