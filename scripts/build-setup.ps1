#Requires -Version 7.3
param([switch] $CheckInstall)
# Run from the repository root. Only -CheckInstall exercises the MSI on a disposable hosted runner.
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$stage = & "$PSScriptRoot/bundle-windows.ps1" -PassThru
& (Join-Path $PSScriptRoot 'windows' 'pack.ps1') -Stage $stage
if ($CheckInstall) { & "$PSScriptRoot/windows/check-install.ps1" -Stage $stage }
