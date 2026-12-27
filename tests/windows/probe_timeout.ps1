$ErrorActionPreference = 'Stop'
$info = [System.Diagnostics.ProcessStartInfo]::new()
$info.FileName = Join-Path $env:SystemRoot 'System32\cmd.exe'
$info.UseShellExecute = $false
$info.CreateNoWindow = $true
$info.RedirectStandardOutput = $true
$info.RedirectStandardError = $true
foreach ($argument in @('/d', '/c', 'timeout /t 2 /nobreak')) { [void]$info.ArgumentList.Add($argument) }
$watch = [System.Diagnostics.Stopwatch]::StartNew()
$process = [System.Diagnostics.Process]::Start($info)
$stdout = $process.StandardOutput.ReadToEndAsync()
$stderr = $process.StandardError.ReadToEndAsync()
try {
    if (-not $process.WaitForExit(10000)) { $process.Kill(); throw 'timeout fixture probe exceeded ten seconds.' }
    $watch.Stop()
    Write-Output "timeout probe: exit=$($process.ExitCode), elapsed=$($watch.Elapsed.TotalSeconds)s, stdout=$($stdout.Result), stderr=$($stderr.Result)"
} finally { $process.Dispose() }
