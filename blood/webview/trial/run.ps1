# Runs the trial on the hidden desktop: pwsh -NoProfile -File blood\webview\trial\run.ps1 [-Capture]
# The report is in `out\report.txt`; -Capture also saves the window as a person sees it to `out\window.png`.
param([switch] $Capture, [string] $Launcher = 'D:\opencode_bundles-work\hidden-desktop\launch-hidden.ps1')
$out = "$PSScriptRoot\out"; Remove-Item $out -Recurse -Force -ErrorAction Ignore; [void](mkdir $out)
$site = Start-Process node -ArgumentList "`"$PSScriptRoot\serve.mjs`"", "`"$out\port`"" -PassThru -WindowStyle Hidden
try {
    while (!(Test-Path "$out\port")) { Start-Sleep -Milliseconds 100 }
    $env:CN_WEBVIEW_TRIAL = $out.Replace('\', '/'); $env:CN_WEBVIEW_SITE = "http://localhost:$(Get-Content "$out\port")"
    $tool = Resolve-Path "$PSScriptRoot\..\..\tools\bl.ps1"
    $run = & $Launcher -CommandLine "pwsh -NoProfile -Command `"& '$tool' test webview -k 'the real engine' --show-output *> '$out\test.log'`"" | Select-Object -Last 1
    for ($i = 0; $i -lt 1200 -and (Get-Process -Id $run -ErrorAction Ignore); $i++) {
        if ($Capture -and (Test-Path "$out\look")) {
            Remove-Item "$out\look"
            [void](& $Launcher -CommandLine "pwsh -NoProfile -File `"$PSScriptRoot\capture.ps1`" `"$out\window.png`"")
        }
        Start-Sleep -Milliseconds 500
    }
    if (Get-Process -Id $run -ErrorAction Ignore) { Stop-Process -Id $run; 'Stopped: the trial did not end.' }
    Get-Content "$out\report.txt", "$out\test.log"
} finally { Stop-Process -Id $site.Id -ErrorAction Ignore }