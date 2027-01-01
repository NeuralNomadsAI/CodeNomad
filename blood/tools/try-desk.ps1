# Runs the trial of an open conversation. try.ps1 starts it, in its profile, where try.json says the rest.
while (!($trial = Get-Content try.json -Raw -ErrorAction SilentlyContinue | ConvertFrom-Json)) { Start-Sleep -Milliseconds 100 }
$env:CN_DESK_URL = $trial.url; $env:CN_TRIAL_PASSWORD = $trial.password; $env:CN_TRIAL_REPOSITORY = $trial.repository
# Blood itself is the user's.
$env:USERPROFILE = (Get-CimInstance Win32_UserProfile | Where-Object SID -eq ([Security.Principal.WindowsIdentity]::GetCurrent().User.Value)).LocalPath
$env:LOCALAPPDATA = "$env:USERPROFILE\AppData\Local"; $env:APPDATA = "$env:USERPROFILE\AppData\Roaming"
$env:BLOOD_NO_VERDICT_CACHE = '1'; $env:BLOOD_TEST_TIMEOUT_MS = '240000'
& "$PSScriptRoot\bl.ps1" test 'cn.client.recovery.a real conversation is shown, answered, and whole again after a loss' --engine native
