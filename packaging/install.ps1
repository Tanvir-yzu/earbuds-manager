param(
    [string]$TargetDir = (Join-Path $env:LOCALAPPDATA "Earbuds Manager"),
    [switch]$NoLaunch,
    [switch]$NoShortcuts
)

$ErrorActionPreference = "Stop"
$appVersion = "0.4.0"
$sourceDir = $PSScriptRoot
$exeSource = Join-Path $sourceDir "earbuds-manager.exe"
$uninstallSource = Join-Path $sourceDir "uninstall.ps1"

if (-not (Test-Path $exeSource)) {
    throw "earbuds-manager.exe was not found next to the installer script."
}

New-Item -ItemType Directory -Force -Path $TargetDir | Out-Null
$exeTarget = Join-Path $TargetDir "earbuds-manager.exe"
Copy-Item -Path $exeSource -Destination $exeTarget -Force
Copy-Item -Path $uninstallSource -Destination (Join-Path $TargetDir "uninstall.ps1") -Force

if (-not $NoShortcuts) {
    $shell = New-Object -ComObject WScript.Shell
    $startMenu = Join-Path ([Environment]::GetFolderPath("Programs")) "Earbuds Manager.lnk"
    $shortcut = $shell.CreateShortcut($startMenu)
    $shortcut.TargetPath = $exeTarget
    $shortcut.WorkingDirectory = $TargetDir
    $shortcut.Description = "Earbuds Manager"
    $shortcut.Save()
}

$uninstallKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\EarbudsManager"
New-Item -Path $uninstallKey -Force | Out-Null
$uninstallScript = Join-Path $TargetDir "uninstall.ps1"
Set-ItemProperty -Path $uninstallKey -Name "DisplayName" -Value "Earbuds Manager"
Set-ItemProperty -Path $uninstallKey -Name "DisplayVersion" -Value $appVersion
Set-ItemProperty -Path $uninstallKey -Name "Publisher" -Value "Earbuds Manager"
Set-ItemProperty -Path $uninstallKey -Name "InstallLocation" -Value $TargetDir
Set-ItemProperty -Path $uninstallKey -Name "DisplayIcon" -Value $exeTarget
Set-ItemProperty -Path $uninstallKey -Name "UninstallString" -Value ('powershell.exe -NoProfile -ExecutionPolicy Bypass -File "' + $uninstallScript + '"')
Set-ItemProperty -Path $uninstallKey -Name "NoModify" -Value 1 -Type DWord
Set-ItemProperty -Path $uninstallKey -Name "NoRepair" -Value 1 -Type DWord

Write-Host "Earbuds Manager $appVersion installed to $TargetDir"

if (-not $NoLaunch) {
    # Launch through the shell so the installer process does not wait for the app.
    $shellApp = New-Object -ComObject Shell.Application
    $shellApp.ShellExecute($exeTarget, "", $TargetDir, "open", 1)
    [void][System.Runtime.InteropServices.Marshal]::ReleaseComObject($shellApp)
}
