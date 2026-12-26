# Has Windows start the widget when you sign in: registers a scheduled task
# that opens it once at sign-in. Nothing watches it afterwards.
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\start-at-sign-in.ps1
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\start-at-sign-in.ps1 -Remove
#
# Why a scheduled task and not Start-Process: a widget started from inside
# another program lives and dies with it, and one started from inside a
# packaged (Store-style) app, such as the Claude desktop app, also gets that
# app's private copy of %APPDATA% and so its own settings.json and
# publish.json. The task scheduler starts it as an ordinary program of yours.
# `npm run update` opens a new build through the same task for that reason.
param([switch]$Remove)
$ErrorActionPreference = 'Stop'
$name = 'desktop-dashboard at sign-in'
# The task of an earlier version of this script, which also ran every 5 minutes.
Unregister-ScheduledTask -TaskName 'desktop-dashboard keep running' -Confirm:$false -ErrorAction SilentlyContinue

if ($Remove) {
  Unregister-ScheduledTask -TaskName $name -Confirm:$false -ErrorAction SilentlyContinue
  Write-Host "Removed the task '$name'. A running widget stays open."
  return
}

$exe = Join-Path (Split-Path $PSScriptRoot) 'src-tauri\target\release\desktop-dashboard.exe'
if (-not (Test-Path $exe)) { throw "There is no release build at $exe. Run 'npm run tauri build' first." }

# Starts the widget only when this build of it is not already running, so
# running the task by hand never opens a second one. Encoded so that no
# quoting is lost on the way.
$check = "if (-not (Get-Process desktop-dashboard -ErrorAction SilentlyContinue | Where-Object Path -eq '$($exe -replace "'", "''")')) { Start-Process '$($exe -replace "'", "''")' }"
$encoded = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($check))
# conhost --headless: the task opens no console window, not even for a moment.
$action = New-ScheduledTaskAction -Execute 'conhost.exe' -Argument "--headless powershell.exe -NoProfile -NonInteractive -EncodedCommand $encoded"

$me = [Security.Principal.WindowsIdentity]::GetCurrent().Name
$atLogon = New-ScheduledTaskTrigger -AtLogOn -User $me
$settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries `
  -MultipleInstances IgnoreNew -ExecutionTimeLimit (New-TimeSpan -Minutes 2)
# Interactive: the widget is a window, so it runs only while you are signed in.
$principal = New-ScheduledTaskPrincipal -UserId $me -LogonType Interactive -RunLevel Limited

Register-ScheduledTask -TaskName $name -Action $action -Trigger $atLogon -Settings $settings -Principal $principal -Force `
  -Description 'Starts the desktop dashboard widget at sign-in (desktop-dashboard\scripts\start-at-sign-in.ps1).' | Out-Null
Write-Host "Registered the task '$name': Windows starts the widget when you sign in."
