#Requires -Version 7.3
param([switch] $PassThru)
# Run from the repository root after setup-windows.ps1 and the tests.
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
if ((rustc -vV) -notcontains 'host: x86_64-pc-windows-msvc') {
    throw 'This package targets x64 Windows MSVC.'
}
$harper = 'target/tools/harper-ls.exe'
if ((Get-FileHash -LiteralPath $harper).Hash -ne 'B4AA68943DE8C0B8FCB71D62C2D45960753EFC23E83DC6C612E6A6784F2CED3D') {
    throw 'Expected the verified server from scripts/setup-windows.ps1.'
}
$target = (cargo metadata --locked --no-deps --format-version 1 | ConvertFrom-Json).target_directory
$dist = [IO.Directory]::CreateDirectory((Join-Path $target 'dist'))
$work = New-Item -ItemType Directory -Path (Join-Path $dist.FullName ([guid]::NewGuid()))
$stage = Join-Path $work.FullName 'axon-windows-x86_64'
foreach ($folder in 'bin', 'lib/axon', 'share/axon/examples', 'share/licenses/axon') {
    [IO.Directory]::CreateDirectory("$stage/$folder") | Out-Null
}
Copy-Item -LiteralPath $harper -Destination "$stage/lib/axon"
Copy-Item -LiteralPath 'python/pyproject.toml' -Destination "$stage/share/axon"
Copy-Item -LiteralPath "$PSScriptRoot/setup-runtime.ps1" -Destination $stage
Copy-Item -LiteralPath "$PSScriptRoot/Setup AXON.cmd" -Destination $stage
Copy-Item -LiteralPath @('LICENSE', 'README.md', 'GUIDE.md', 'PROGRESS.md', 'ROADMAP.md') -Destination $stage
foreach ($file in 'fonts/OFL.txt', 'fonts/AUTHORS.txt', 'licenses/Harper-APACHE.txt',
                   'licenses/Alacritty-APACHE.txt', 'licenses/Symbols-MIT.txt') {
    Copy-Item -LiteralPath "assets/$file" -Destination "$stage/share/licenses/axon"
}

# Only ship the tracked examples from HEAD, even in a modified checkout.
$previous = $env:AXON_EXAMPLES_DIR
try {
    git -c 'core.autocrlf=false' archive '--format=zip' -o "$work/examples.zip" HEAD '--' examples
    [IO.Compression.ZipFile]::ExtractToDirectory("$work/examples.zip", $work.FullName)
    $env:AXON_EXAMPLES_DIR = "$work/examples"
    # include_bytes! in commands.rs also embeds examples at compile time.
    Copy-Item -LiteralPath @('Cargo.toml', 'Cargo.lock', 'build.rs', 'axon.rc', 'src', 'crates', 'assets') -Destination $work.FullName -Recurse
    [IO.Directory]::CreateDirectory("$work/python") | Out-Null
    Copy-Item -Path 'python/*.py' -Destination "$work/python"
    # Give this build a distinct Cargo fingerprint and omit the staging path from diagnostics.
    cargo rustc --locked --release --bin axon --manifest-path "$work/Cargo.toml" --target-dir $target -- "--remap-path-prefix=$work=."
    Copy-Item -LiteralPath "$target/release/axon.exe" -Destination "$stage/bin"
    foreach ($name in 'batchnorm', 'bigram', 'classical_ml', 'cnn', 'makemore', 'mlp', 'plots', 'transformer') {
        Copy-Item -LiteralPath "$env:AXON_EXAMPLES_DIR/$name.ipynb" -Destination "$stage/share/axon/examples"
    }
} finally {
    $env:AXON_EXAMPLES_DIR = $previous
}
$archive = "$stage.zip"
[IO.Compression.ZipFile]::CreateFromDirectory($stage, $archive, 'Optimal', $true)
if ($PassThru) { return $stage }
Get-FileHash -LiteralPath $archive | Format-List -Property @('Path', 'Hash')
