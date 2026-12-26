# Keeps the widget running: registers a Windows scheduled task that starts it
# when you sign in, and starts it again within 5 minutes whenever it is not
# running (closed, crashed, or ended with the program that launched it).
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\keep-running.ps1
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\keep-running.ps1 -Remove
#
# Why a scheduled task and not Start-Process: a widget started from inside
# another program lives and dies with it, and one started from inside a
# packaged (Store-style) app, such as the Claude desktop app, also gets that
# app's private copy of %APPDATA% and so its own settings.json and
# publish.json. The task scheduler starts it as an ordinary program of yours.
param([switch]$Remove)
$ErrorActionPreference = 'Stop'
$name = 'desktop-dashboard keep running'

if ($Remove) {
  Unregister-ScheduledTask -TaskName $name -Confirm:$false -ErrorAction SilentlyContinue
  Write-Host "Removed the task '$name'. A running widget stays open."
  return
}

$exe = Join-Path (Split-Path $PSScriptRoot) 'src-tauri\target\release\desktop-dashboard.exe'
if (-not (Test-Path $exe)) { throw "There is no release build at $exe. Run 'npm run tauri build' first." }

# Starts the widget only when this build of it is not running, however the
# running one was started. Encoded so that no quoting is lost on the way.
$check = "if (-not (Get-Process desktop-dashboard -ErrorAction SilentlyContinue | Where-Object Path -eq '$($exe -replace "'", "''")')) { Start-Process '$($exe -replace "'", "''")' }"
$encoded = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($check))
# conhost --headless: the check opens no console window, not even for a moment.
$action = New-ScheduledTaskAction -Execute 'conhost.exe' -Argument "--headless powershell.exe -NoProfile -NonInteractive -EncodedCommand $encoded"

$me = [Security.Principal.WindowsIdentity]::GetCurrent().Name
$atLogon = New-ScheduledTaskTrigger -AtLogOn -User $me
$every = New-ScheduledTaskTrigger -Once -At (Get-Date) -RepetitionInterval (New-TimeSpan -Minutes 5)
$settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -StartWhenAvailable `
  -MultipleInstances IgnoreNew -ExecutionTimeLimit (New-TimeSpan -Minutes 2)
# Interactive: the widget is a window, so it runs only while you are signed in.
$principal = New-ScheduledTaskPrincipal -UserId $me -LogonType Interactive -RunLevel Limited

Register-ScheduledTask -TaskName $name -Action $action -Trigger $atLogon, $every -Settings $settings -Principal $principal -Force `
  -Description 'Starts the desktop dashboard widget at sign-in and whenever it is not running (desktop-dashboard\scripts\keep-running.ps1).' | Out-Null
Write-Host "Registered the task '$name': the widget starts at sign-in and within 5 minutes of stopping."
