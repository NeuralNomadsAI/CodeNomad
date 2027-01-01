@rem Tries cn.client.recovery.Desk against a private server and OpenCode:
@rem   pwsh -NoProfile -File blood\tools\try.ps1 -App <this file>
@pwsh -NoProfile -File "%~dp0try-desk.ps1" > desk.log 2>&1
