using namespace System.Windows.Automation
#Requires -Version 7.3
# Use only the native dialogs belonging to this smoke process.
$ErrorActionPreference = 'Stop'
Add-Type -Namespace AxonSmoke -Name Picker -MemberDefinition @"
[System.Runtime.InteropServices.DllImport("user32.dll", SetLastError=true)]
public static extern bool PostMessageW(System.IntPtr hwnd, uint msg, System.IntPtr w, System.IntPtr l);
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
                $ok = $controls | Where-Object {$_.Current.AutomationId -eq '1' -and $_.Current.Name -eq $label}
            }
        } until ($win -and $ok)
        $edit = $controls | Where-Object {$_.Current.AutomationId -in '1148','1152' -and $_.Current.ClassName -eq 'Edit'}
        $edit.GetCurrentPattern([ValuePattern]::Pattern).SetValue($target)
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
