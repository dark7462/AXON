@echo off
setlocal
cd /d "%~dp0" || exit /b 1
echo AXON setup requires PowerShell 7.3 or later and uv on PATH.
echo Keep the extracted folder here after setup.
pwsh.exe -NoProfile -File "%~dp0setup-runtime.ps1" -Guided
if errorlevel 1 (
    echo Setup failed. Check the message above and the Windows section in README.md.
    pause
    exit /b 1
)
pause
