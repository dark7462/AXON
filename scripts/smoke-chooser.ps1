using namespace System.Windows.Automation
#Requires -Version 7.3
# Use only the native dialogs belonging to this smoke process.
$ErrorActionPreference = 'Stop'
Add-Type -Namespace AxonSmoke -Name Picker -MemberDefinition @"
[System.Runtime.InteropServices.DllImport("user32.dll", SetLastError=true)]
public static extern bool PostMessageW(System.IntPtr hwnd, uint msg, System.IntPtr w, System.IntPtr l);
[System.Runtime.InteropServices.DllImport("user32.dll", CharSet=System.Runtime.InteropServices.CharSet.Unicode, SetLastError=true)]
public static extern System.IntPtr SendMessageTimeout(System.IntPtr hwnd, uint msg, System.IntPtr w, string text, uint flags, uint timeout, out System.IntPtr result);
"@
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes
cargo build --locked --features ui-smoke
if ($LASTEXITCODE) { throw 'Smoke build failed' }
$work = New-Item -ItemType Directory -Path (Join-Path ([IO.Path]::GetTempPath()) ("axon-picker-" + [guid]::NewGuid()))
$dir = New-Item -ItemType Directory -Path "$work/chooser"
$file = Join-Path $dir.FullName 'README.md'
Set-Content -LiteralPath $file -Value '# Chooser check'
$root = [AutomationElement]::RootElement
$launch = [Diagnostics.ProcessStartInfo]::new((Resolve-Path 'target/debug/axon.exe').Path)
$launch.UseShellExecute = $false
$launch.RedirectStandardError = $true
$launch.ArgumentList.Add($work.FullName)
$launch.Environment['AXON_HOME'] = "$work/settings"
$launch.Environment['AXON_PROJECT_TEST'] = '1'
$launch.Environment['AXON_CHOOSER_DIR'] = $dir.FullName
$app = [Diagnostics.Process]::Start($launch)
$errors = $app.StandardError.ReadToEndAsync()
try {
    $owned = [PropertyCondition]::new([AutomationElement]::ProcessIdProperty, $app.Id)
    $dialog = [PropertyCondition]::new([AutomationElement]::ClassNameProperty, '#32770')
    $query = [AndCondition]::new($owned, $dialog)
    foreach ($target in $dir.FullName, $file) {
        $timer = [Diagnostics.Stopwatch]::StartNew()
        do {
            if ($app.HasExited -or $timer.Elapsed.TotalSeconds -gt 10) {throw 'Picker unavailable'}
            Start-Sleep -Milliseconds 30
            $win = $root.FindFirst([TreeScope]::Children, $query)
            if (!$win) {
                foreach ($parent in $root.FindAll([TreeScope]::Children, $owned)) {
                    $win = $parent.FindFirst([TreeScope]::Children, $query)
                    if ($win) { break }
                }
            }
            if ($win) {
                $controls = $win.FindAll([TreeScope]::Descendants,[Condition]::TrueCondition)
                $label = if ($target -eq $file) {'Open File'} else {'Open Folder'}
                $ok = $controls | Where-Object {
                    $_.Current.AutomationId -eq '1' -and $_.Current.Name -eq $label
                } | Select-Object -First 1
                $edit = $controls | Where-Object {
                    $_.Current.ProcessId -eq $app.Id -and $_.Current.AutomationId -in '1148','1152' -and
                    $_.Current.ClassName -eq 'Edit' -and $_.Current.IsEnabled -and !$_.Current.IsOffscreen
                } | Select-Object -First 1
            }
        } until ($win -and $ok -and $edit)
        $value = $null
        if ($edit.TryGetCurrentPattern([ValuePattern]::Pattern, [ref]$value) -and !$value.Current.IsReadOnly) {
            $value.SetValue($target)
        } else {
            # Some shell dialogs expose a native Edit without UIA ValuePattern.
            # Send WM_SETTEXT to that control only, with a bounded wait.
            $handle = $edit.Current.NativeWindowHandle
            $result = [IntPtr]::Zero
            if (!$handle -or [AxonSmoke.Picker]::SendMessageTimeout(
                $handle, 0xC, 0, $target, 2, 2000, [ref]$result) -eq [IntPtr]::Zero -or !$result.ToInt64()) {
                throw "Could not set the $label path"
            }
        }
        while (!$ok.Current.IsEnabled -and $timer.Elapsed.TotalSeconds -lt 10) {
            Start-Sleep -Milliseconds 30
        }
        # BM_CLICK targets this dialog button without global keystrokes.
        if (!$ok.Current.IsEnabled -or !$ok.Current.NativeWindowHandle -or
            ![AxonSmoke.Picker]::PostMessageW($ok.Current.NativeWindowHandle, 0xF5, 0, 0)) {
            throw 'Could not click the dialog confirmation button'
        }
        $win = $ok = $null
    }
    if (!$app.WaitForExit(10000) -or $app.ExitCode -ne 0 -or !$errors.Result.Contains('AXON CHOOSER PASS')) { throw 'Chooser failed' }
} finally {
    if (!$app.HasExited) { $app.Kill(); $app.WaitForExit() }
    $errors.Result
}
