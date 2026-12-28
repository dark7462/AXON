#Requires -Version 7.3
# Run from the repository root. No software is installed by this build.
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$stage = & "$PSScriptRoot/bundle-windows.ps1" -PassThru
& (Join-Path $PSScriptRoot 'windows' 'pack.ps1') -Stage $stage
