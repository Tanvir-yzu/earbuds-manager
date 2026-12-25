# Builds a per-user Windows x64 self-extracting installer with the built-in
# IExpress tool (no administrator rights or external tooling required).
#
# Usage: git-bash / PowerShell from the repository root:
#   powershell -NoProfile -ExecutionPolicy Bypass -File packaging\build-installer.ps1

param(
    [string]$Configuration = "release"
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$exe = Join-Path $root "target\$Configuration\earbuds-manager.exe"
if (-not (Test-Path $exe)) {
    throw "Release binary not found at $exe. Run 'cargo build --release --locked' first."
}

$dist = Join-Path $root "dist"
New-Item -ItemType Directory -Force -Path $dist | Out-Null
$work = Join-Path $dist "installer-work"
if (Test-Path $work) { Remove-Item -Recurse -Force $work }
New-Item -ItemType Directory -Force -Path $work | Out-Null

Copy-Item -Path $exe -Destination (Join-Path $work "earbuds-manager.exe") -Force
Copy-Item -Path (Join-Path $PSScriptRoot "install.ps1") -Destination $work -Force
Copy-Item -Path (Join-Path $PSScriptRoot "uninstall.ps1") -Destination $work -Force
Copy-Item -Path (Join-Path $PSScriptRoot "install.cmd") -Destination $work -Force

$target = Join-Path $dist "earbuds-manager-setup-x64.exe"
if (Test-Path $target) { Remove-Item -Force $target }

$sed = @"
[Version]
Class=IEXPRESS
SEDVersion=3
[Options]
PackagePurpose=InstallApp
ShowInstallProgramWindow=1
HideExtractAnimation=0
UseLongFileName=1
InsideCompressed=0
CAB_FixedSize=0
CAB_ResvCodeSigning=0
RebootMode=N
InstallPrompt=%InstallPrompt%
DisplayLicense=%DisplayLicense%
FinishMessage=%FinishMessage%
TargetName=%TargetName%
FriendlyName=%FriendlyName%
AppLaunched=%AppLaunched%
PostInstallCmd=%PostInstallCmd%
AdminQuietInstCmd=%AdminQuietInstCmd%
UserQuietInstCmd=%UserQuietInstCmd%
SourceFiles=SourceFiles
[Strings]
InstallPrompt=Install Earbuds Manager for the current user?
DisplayLicense=
FinishMessage=Earbuds Manager has been installed.
TargetName=$target
FriendlyName=Earbuds Manager Setup
AppLaunched=install.cmd
PostInstallCmd=<None>
AdminQuietInstCmd=install.cmd
UserQuietInstCmd=install.cmd
FILE0=earbuds-manager.exe
FILE1=install.ps1
FILE2=uninstall.ps1
FILE3=install.cmd
[SourceFiles]
SourceFiles0=$work\
[SourceFiles0]
%FILE0%=
%FILE1%=
%FILE2%=
%FILE3%=
"@

$sedPath = Join-Path $work "setup.sed"
Set-Content -Path $sedPath -Value $sed -Encoding ASCII

$iexpress = Join-Path $env:SystemRoot "System32\iexpress.exe"
$process = Start-Process -FilePath $iexpress -ArgumentList @("/N", "/Q", $sedPath) -Wait -PassThru -WindowStyle Hidden
if ($process.ExitCode -ne 0) {
    throw "iexpress exited with code $($process.ExitCode)"
}
if (-not (Test-Path $target)) {
    throw "Installer was not created at $target"
}

Write-Host "Installer created: $target ($((Get-Item $target).Length) bytes)"
