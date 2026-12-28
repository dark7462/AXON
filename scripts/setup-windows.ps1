#Requires -Version 7.3
# Run from the AXON root with uv.
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
if (!$IsWindows -or [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture -ne 'X64') {
    throw 'The pinned Harper release requires x64 Windows.'
}

$python = '.venv/Scripts/python.exe'
if (!(Test-Path -LiteralPath .venv)) {
    uv venv --python 3.13 .venv
}
if (!(Test-Path -LiteralPath .venv/pyvenv.cfg) -or !(Test-Path -LiteralPath $python)) {
    throw 'Expected a Windows virtual environment in .venv.'
}
uv pip install --python $python -r python/pyproject.toml --extra test
uv pip install --python $python --no-deps --group python/pyproject.toml:pyrefly
uv pip install --python $python 'torch>=2.5' --index-url https://download.pytorch.org/whl/cpu

$tools = [IO.Directory]::CreateDirectory((Join-Path $PWD 'target/tools'))
$server = Join-Path $tools.FullName 'harper-ls.exe'
if (Test-Path -LiteralPath $server) {
    if ((Get-FileHash -LiteralPath $server).Hash -ne 'B4AA68943DE8C0B8FCB71D62C2D45960753EFC23E83DC6C612E6A6784F2CED3D') {
        throw "Unexpected Harper executable at $server. Refusing to overwrite it."
    }
    return
}
$archive = Join-Path $tools.FullName 'harper-ls-3.4.0-x64.zip'
if (!(Test-Path -LiteralPath $archive)) {
    Invoke-WebRequest 'https://github.com/Automattic/harper/releases/download/v3.4.0/harper-ls-x86_64-pc-windows-msvc.zip' -OutFile $archive
}
if ((Get-FileHash -LiteralPath $archive).Hash -ne '07b1eed553827cc98483b7fc15da018ee76bd357b977ab04f3c07d9de820ede9') {
    throw "Harper checksum mismatch at $archive"
}
$zip = [IO.Compression.ZipFile]::OpenRead($archive)
try {
    [IO.Compression.ZipFileExtensions]::ExtractToFile($zip.GetEntry('harper-ls.exe'), $server)
} finally {
    $zip.Dispose()
}
