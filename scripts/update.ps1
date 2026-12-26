# Close the running widget, build the release exe, and open the new one.
# Windows will not overwrite an exe that is running, so the widget must close first.
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot)
$exe = Join-Path (Get-Location) 'src-tauri\target\release\desktop-dashboard.exe'

# The keep-running task (scripts\keep-running.ps1) would open the old exe again
# in the middle of the build, so it waits until the build is over.
$taskName = 'desktop-dashboard keep running'
$task = Get-ScheduledTask -TaskName $taskName -ErrorAction SilentlyContinue
if ($task) { Disable-ScheduledTask -TaskName $taskName | Out-Null }

try {
  # Close only the widget built from this checkout, found by its exe path.
  Get-CimInstance Win32_Process -Filter "Name = 'desktop-dashboard.exe'" |
    Where-Object { $_.ExecutablePath -eq $exe } |
    ForEach-Object {
      $p = Get-Process -Id $_.ProcessId -ErrorAction SilentlyContinue
      if ($p) {
        $p.CloseMainWindow() | Out-Null
        if (-not $p.WaitForExit(5000)) { Stop-Process -Id $p.Id -Force }
      }
    }

  npm run tauri build
  $built = $LASTEXITCODE
} finally {
  if ($task) { Enable-ScheduledTask -TaskName $taskName | Out-Null }
}

# Open the widget even after a failed build: the old exe is still there.
if ($task) {
  # Through the task scheduler, so the widget does not belong to the program
  # that ran this script (see keep-running.ps1 for why that matters).
  Start-ScheduledTask -TaskName $taskName
} else {
  Start-Process $exe
  Write-Host "The widget now runs as a child of this shell. Run scripts\keep-running.ps1 once to have it started by Windows and kept running."
}
exit $built
