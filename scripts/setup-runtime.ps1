# Run after extracting the Windows archive to its final directory.
#Requires -Version 7.3
param([switch] $Guided)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$runtime = Join-Path $PSScriptRoot 'share/axon'
$venv = Join-Path $runtime 'venv'
$python = Join-Path $venv 'Scripts/python.exe'
$project = Join-Path $runtime 'pyproject.toml'
if ($Guided) {
    foreach ($file in $project, "$PSScriptRoot/bin/axon.exe", "$PSScriptRoot/lib/axon/harper-ls.exe") {
        if (!(Test-Path -LiteralPath $file -PathType Leaf)) {
            throw "Missing $file. Extract the entire AXON ZIP first."
        }
    }
    Get-Command uv.exe -CommandType Application -ErrorAction Stop | Out-Null
    Write-Host "uv may download Python 3.13 and will install or update packages including CPU PyTorch and Pyrefly in $venv."
    if ((Read-Host 'Type INSTALL to continue or press Enter to cancel') -ne 'INSTALL') {
        Write-Host 'Cancelled before installing packages.'
        return
    }
}
if (!(Test-Path -LiteralPath $venv)) {
    uv venv --no-project --python 3.13 $venv
}
if (!(Test-Path -LiteralPath "$venv/pyvenv.cfg") -or !(Test-Path -LiteralPath $python)) {
    throw "Expected an isolated Windows environment at $venv."
}
uv pip install --python $python -r $project
uv pip install --python $python --no-deps --group "${project}:pyrefly"
uv pip install --python $python 'torch>=2.5' --index-url https://download.pytorch.org/whl/cpu
if ($Guided) {
    Write-Host 'Setup complete. Open bin\axon.exe and select Get started.'
}
