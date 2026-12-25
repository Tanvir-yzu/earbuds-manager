param(
    [string]$TargetDir = (Join-Path $env:LOCALAPPDATA "Earbuds Manager")
)

$ErrorActionPreference = "SilentlyContinue"

$startMenu = Join-Path ([Environment]::GetFolderPath("Programs")) "Earbuds Manager.lnk"
if (Test-Path $startMenu) { Remove-Item -Path $startMenu -Force }

$uninstallKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\EarbudsManager"
if (Test-Path $uninstallKey) { Remove-Item -Path $uninstallKey -Recurse -Force }

if (Test-Path $TargetDir) {
    Remove-Item -Path $TargetDir -Recurse -Force
}

Write-Host "Earbuds Manager uninstalled."
