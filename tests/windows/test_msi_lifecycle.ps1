param(
    [Parameter(Mandatory = $true)]
    [ValidateSet('x64', 'arm64')]
    [string]$Architecture,

    [Parameter(Mandatory = $true)]
    [string]$CurrentMsi,

    [Parameter(Mandatory = $true)]
    [string]$PreviousMsi,

    [Parameter(Mandatory = $true)]
    [string]$FailedUpgradeMsi,

    [Parameter(Mandatory = $true)]
    [string]$SameVersionMsi,

    [Parameter(Mandatory = $true)]
    [string]$CurrentVersion,

    [Parameter(Mandatory = $true)]
    [string]$PreviousVersion
)

$ErrorActionPreference = 'Stop'
$currentMsiPath = (Resolve-Path -LiteralPath $CurrentMsi).Path
$previousMsiPath = (Resolve-Path -LiteralPath $PreviousMsi).Path
$failedUpgradeMsiPath = (Resolve-Path -LiteralPath $FailedUpgradeMsi).Path
$sameVersionMsiPath = (Resolve-Path -LiteralPath $SameVersionMsi).Path
$testRoot = Join-Path $env:RUNNER_TEMP "whychanged-msi-$Architecture"
New-Item -ItemType Directory -Force -Path $testRoot | Out-Null
$userDataRoot = Join-Path $testRoot 'user-data'
$dataDirectory = Join-Path $userDataRoot 'AppData\Roaming\WhyChanged'
$projectDirectory = Join-Path $userDataRoot 'Project'
$originalDataDir = $env:WHICHANGED_DATA_DIR
$originalKeyBackend = $env:WHICHANGED_KEY_BACKEND
$env:WHICHANGED_DATA_DIR = $dataDirectory
$env:WHICHANGED_KEY_BACKEND = 'file'
$uninstallKey = 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*'
$environmentKey = 'HKLM:\SYSTEM\CurrentControlSet\Control\Session Manager\Environment'
$metadataKey = 'HKLM:\SOFTWARE\TigerWorksOSS\WhyChanged\Installer'

function Assert-Condition([bool]$condition, [string]$message) {
    if (-not $condition) {
        throw $message
    }
}

function Invoke-Msi([string[]]$arguments, [string]$logName, [bool]$expectSuccess = $true) {
    $logPath = Join-Path $testRoot $logName
    $processInfo = [System.Diagnostics.ProcessStartInfo]::new()
    $processInfo.FileName = Join-Path $env:SystemRoot 'System32\msiexec.exe'
    $processInfo.UseShellExecute = $false
    $processInfo.CreateNoWindow = $true
    $installerArguments = @($arguments) + @('/l*v', $logPath)
    # msiexec parses property assignments itself: quote the value, not the
    # entire PROPERTY=value token, when the installation directory has spaces.
    $escapedArguments = foreach ($argument in $installerArguments) {
        if ($argument.Contains('"')) { throw 'MSI test arguments must not contain embedded quotes.' }
        if ($argument -match '^([A-Z][A-Z0-9_]*)=(.*)$') {
            $propertyName = $Matches[1]
            $propertyValue = $Matches[2]
            if ($propertyValue -match '\s') { $propertyName + '="' + $propertyValue + '"' } else { $argument }
        } elseif ($argument -match '\s') { '"' + $argument + '"' } else { $argument }
    }
    $processInfo.Arguments = $escapedArguments -join ' '
    $installerProcess = [System.Diagnostics.Process]::Start($processInfo)
    try {
        if (-not $installerProcess.WaitForExit(180000)) {
            $installerProcess.Kill()
            if (Test-Path -LiteralPath $logPath) {
                $actionPattern = 'Action (?:start|ended) \d{1,2}:\d{2}:\d{2}: [A-Za-z0-9_]+\.'
                Get-Content -LiteralPath $logPath | Select-String -Pattern $actionPattern -AllMatches | ForEach-Object {
                    $_.Matches | ForEach-Object { Write-Output $_.Value }
                } | Select-Object -Last 30 | Write-Host
            } else { Write-Host 'Windows Installer did not create its log.' }
            throw "Windows Installer timed out during $logName; inspect its MSI log."
        }
        $exitCode = $installerProcess.ExitCode
    } finally {
        $installerProcess.Dispose()
    }
    Write-Host "Windows Installer $logName exit code: $exitCode"
    if ($expectSuccess -and $exitCode -notin @(0, 3010)) {
        throw "Windows Installer failed during $logName (exit code $exitCode)."
    }
    if (-not $expectSuccess -and $exitCode -in @(0, 3010)) {
        throw "Windows Installer unexpectedly succeeded during $logName."
    }
    return $exitCode
}

function Get-MsiActionStartLine([string]$logPath, [string]$actionName) {
    $pattern = "^Action start \d{1,2}:\d{2}:\d{2}: $([regex]::Escape($actionName))\.$"
    $actionStart = Select-String -LiteralPath $logPath -Pattern $pattern | Select-Object -First 1
    Assert-Condition ($null -ne $actionStart) "Windows Installer did not execute the expected $actionName action."
    return $actionStart.LineNumber
}

function Invoke-App([string]$executable, [string[]]$arguments, [int]$expectedExit = 0) {
    $output = & $executable @arguments 2>&1
    $exitCode = $LASTEXITCODE
    if ($exitCode -ne $expectedExit) {
        throw "whychanged command returned exit code $exitCode instead of $expectedExit."
    }
    return ($output | Out-String)
}

function Get-InstalledProducts {
    return @(Get-ItemProperty -Path $uninstallKey -ErrorAction SilentlyContinue |
        Where-Object { $_.DisplayName -eq 'WhyChanged' })
}

function Get-SystemPathEntries {
    $value = (Get-ItemProperty -LiteralPath $environmentKey -Name Path).Path
    return @($value -split ';' | Where-Object { -not [string]::IsNullOrWhiteSpace($_) })
}

function Normalize-PathEntry([string]$value) {
    return $value.Trim().Trim('"').TrimEnd('\').ToUpperInvariant()
}

function Get-PathEntryCount([string]$directory) {
    $expected = Normalize-PathEntry $directory
    return @((Get-SystemPathEntries) | Where-Object { (Normalize-PathEntry $_) -ieq $expected }).Count
}

function Assert-PathEntryCount([string]$directory, [int]$expected) {
    $actual = Get-PathEntryCount $directory
    Assert-Condition ($actual -eq $expected) "Expected $expected PATH entries for the WhyChanged installation; found $actual."
}

function Get-DataFingerprint([switch]$ExcludeDatabase) {
    if (-not (Test-Path -LiteralPath $userDataRoot -PathType Container)) {
        return ''
    }
    $files = Get-ChildItem -LiteralPath $userDataRoot -File -Recurse -Force | Sort-Object FullName
    if ($ExcludeDatabase) {
        $files = $files | Where-Object {
            $_.Name -notin @('whychanged.sqlite3', 'whychanged.sqlite3-wal', 'whychanged.sqlite3-shm')
        }
    }
    $lines = foreach ($file in $files) {
        $relative = $file.FullName.Substring($userDataRoot.Length).TrimStart('\')
        $hash = (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash
        "$relative`t$hash"
    }
    return [string]::Join("`n", $lines)
}

function Get-SuccessfulExecutionContents([string]$executable, [string]$workingDirectory) {
    Push-Location -LiteralPath $workingDirectory
    try {
        $timeline = Invoke-App $executable @('timeline', '--json')
    } finally {
        Pop-Location
    }
    $timelineObject = ConvertFrom-Json -InputObject $timeline -NoEnumerate
    $records = @{}
    foreach ($item in $timelineObject) {
        $storedExecution = $item.execution
        if ($null -eq $storedExecution.execution.exit_code -or $storedExecution.execution.exit_code -ne 0) { continue }
        $executionId = [string]$storedExecution.execution.id
        Assert-Condition (-not [string]::IsNullOrWhiteSpace($executionId)) 'A successful timeline record has no execution ID.'
        $records[$executionId] = ConvertTo-Json -InputObject $storedExecution -Depth 100 -Compress
    }
    return $records
}

function Assert-SuccessfulExecutionsPreserved($expectedRecords, [string]$executable, [string]$workingDirectory) {
    $actualRecords = Get-SuccessfulExecutionContents $executable $workingDirectory
    foreach ($executionId in $expectedRecords.Keys) {
        Assert-Condition ($actualRecords.ContainsKey($executionId)) 'An execution seeded before upgrade is missing afterward.'
        Assert-Condition ($actualRecords[$executionId] -ceq $expectedRecords[$executionId]) 'An execution or snapshot seeded before upgrade changed.'
    }
}

function Assert-One-Product([string]$expectedVersion) {
    $products = Get-InstalledProducts
    Assert-Condition ($products.Count -eq 1) "Expected one Installed Apps entry; found $($products.Count)."
    $product = $products[0]
    Assert-Condition ($product.DisplayVersion -eq $expectedVersion) 'Installed Apps reports the wrong application version.'
    Assert-Condition ($product.Publisher -eq 'TigerWorksOSS') 'Installed Apps reports the wrong publisher.'
    Assert-Condition ($product.URLInfoAbout -eq 'https://whychanged.vercel.app') 'Installed Apps reports the wrong project URL.'
    Assert-Condition ($product.HelpLink -eq 'https://github.com/TigerWorksOSS/whychanged/issues') 'Installed Apps reports the wrong support URL.'
    return $product
}

function Assert-Version([string]$executable, [string]$expectedVersion) {
    $output = Invoke-App $executable @('--version')
    Assert-Condition ($output.Trim() -ceq "whychanged $expectedVersion") "The installed executable reports the wrong version: $($output.Trim()); expected $expectedVersion."
}

try {
    # Administrative installation extracts MSI cabinet contents so privacy checks
    # inspect the compressed executable and all other shipped files.
    $adminImage = Join-Path $testRoot 'admin-image'
    Invoke-Msi @('/a', $currentMsiPath, '/qn', '/norestart', "TARGETDIR=$adminImage") 'administrative-image.log' | Out-Null
    $payloadFiles = @(Get-ChildItem -LiteralPath $adminImage -File -Recurse -Force)
    $payloadExecutables = @($payloadFiles | Where-Object { $_.Name -eq 'whychanged.exe' })
    Assert-Condition ($payloadExecutables.Count -eq 1) 'The MSI administrative image did not contain one WhyChanged executable.'
    Assert-Version $payloadExecutables[0].FullName $CurrentVersion
    foreach ($fixture in @(
        @{ Name = 'same-version'; Msi = $sameVersionMsiPath; Version = $CurrentVersion },
        @{ Name = 'previous'; Msi = $previousMsiPath; Version = $PreviousVersion }
    )) {
        $fixtureImage = Join-Path $testRoot ("admin-image-" + $fixture.Name)
        Invoke-Msi @('/a', $fixture.Msi, '/qn', '/norestart', "TARGETDIR=$fixtureImage") ("admin-image-" + $fixture.Name + '.log') | Out-Null
        $fixtureExecutables = @(Get-ChildItem -LiteralPath $fixtureImage -File -Recurse | Where-Object { $_.Name -eq 'whychanged.exe' })
        Assert-Condition ($fixtureExecutables.Count -eq 1) 'The fixture MSI administrative image did not contain one WhyChanged executable.'
        Assert-Version $fixtureExecutables[0].FullName $fixture.Version
    }
    $privacyVerifier = Join-Path $PSScriptRoot '..\..\scripts\verify_msi_payload.py'
    $payloadPaths = @($payloadFiles | ForEach-Object { $_.FullName })
    & python3 $privacyVerifier @payloadPaths
    if ($LASTEXITCODE -ne 0) { throw 'The extracted MSI payload privacy check failed.' }

    $programFiles = [Environment]::GetFolderPath('ProgramFiles')
    $defaultDirectory = Join-Path $programFiles 'WhyChanged'
    $baselinePathEntries = Get-SystemPathEntries

    # Silent fresh install to the default directory, with PATH integration explicitly disabled.
    Invoke-Msi @('/i', $currentMsiPath, '/qn', '/norestart', 'ADDLOCAL=MainFeature') 'fresh-default-no-path.log' | Out-Null
    Assert-Version (Join-Path $defaultDirectory 'whychanged.exe') $CurrentVersion
    Assert-One-Product $CurrentVersion | Out-Null
    Assert-PathEntryCount $defaultDirectory 0
    $defaultMetadata = Get-ItemProperty -LiteralPath $metadataKey
    Assert-Condition ($defaultMetadata.InstallMethod -eq 'msi') 'The MSI installation marker is missing.'
    $expectedArtifactArchitecture = if ($Architecture -eq 'x64') { 'x86_64' } else { 'aarch64' }
    Assert-Condition ($defaultMetadata.Architecture -eq $expectedArtifactArchitecture) 'The MSI architecture marker is incorrect.'

    $productCode = (Assert-One-Product $CurrentVersion).PSChildName
    Invoke-Msi @('/x', $productCode, '/qn', '/norestart') 'fresh-default-uninstall.log' | Out-Null
    Assert-Condition (-not (Test-Path -LiteralPath (Join-Path $defaultDirectory 'whychanged.exe'))) 'Uninstall left the installer-managed executable behind.'
    Assert-Condition ((Get-InstalledProducts).Count -eq 0) 'Uninstall left an Installed Apps entry behind.'
    Assert-Condition (-not (Test-Path -LiteralPath $metadataKey)) 'Uninstall left the MSI installation marker behind.'

    # A custom fresh install can enable PATH without creating shortcuts or launching the CLI.
    $freshCustomDirectory = Join-Path $testRoot 'Fresh Custom Folder\WhyChanged'
    Invoke-Msi @('/i', $currentMsiPath, '/qn', '/norestart', "APPLICATIONFOLDER=$freshCustomDirectory") 'fresh-custom-install.log' | Out-Null
    Assert-Version (Join-Path $freshCustomDirectory 'whychanged.exe') $CurrentVersion
    Assert-One-Product $CurrentVersion | Out-Null
    Assert-PathEntryCount $freshCustomDirectory 1
    # Resolve the CLI as a fresh process would, using the registered machine PATH.
    $originalPath = $env:Path
    try {
        $env:Path = [Environment]::GetEnvironmentVariable('Path', 'Machine')
        $discovered = Get-Command -Name 'whychanged.exe' -CommandType Application
        Assert-Condition ($discovered.Path -ieq (Join-Path $freshCustomDirectory 'whychanged.exe')) 'PATH did not resolve the installed WhyChanged executable.'
        Assert-Version 'whychanged.exe' $CurrentVersion
    } finally {
        $env:Path = $originalPath
    }
    Invoke-Msi @('/x', (Assert-One-Product $CurrentVersion).PSChildName, '/qn', '/norestart') 'fresh-custom-uninstall.log' | Out-Null
    Assert-PathEntryCount $freshCustomDirectory 0

    # A user who disabled PATH keeps that feature choice through a major upgrade.
    $disabledPathDirectory = Join-Path $testRoot 'Disabled PATH Migration\WhyChanged'
    Invoke-Msi @('/i', $previousMsiPath, '/qn', '/norestart', "APPLICATIONFOLDER=$disabledPathDirectory", 'ADDLOCAL=MainFeature') 'upgrade-no-path-base-install.log' | Out-Null
    Assert-Version (Join-Path $disabledPathDirectory 'whychanged.exe') $PreviousVersion
    Assert-PathEntryCount $disabledPathDirectory 0
    Invoke-Msi @('/i', $currentMsiPath, '/qn', '/norestart') 'upgrade-no-path-migration.log' | Out-Null
    Assert-Version (Join-Path $disabledPathDirectory 'whychanged.exe') $CurrentVersion
    Assert-One-Product $CurrentVersion | Out-Null
    Assert-PathEntryCount $disabledPathDirectory 0
    Invoke-Msi @('/x', (Assert-One-Product $CurrentVersion).PSChildName, '/qn', '/norestart') 'upgrade-no-path-uninstall.log' | Out-Null

    # Install the controlled older package in a custom directory with the default PATH feature enabled.
    $customDirectory = Join-Path $testRoot 'Custom Folder\WhyChanged'
    Invoke-Msi @('/i', $previousMsiPath, '/qn', '/norestart', "APPLICATIONFOLDER=$customDirectory") 'upgrade-base-install.log' | Out-Null
    Assert-Version (Join-Path $customDirectory 'whychanged.exe') $PreviousVersion
    Assert-One-Product $PreviousVersion | Out-Null
    Assert-PathEntryCount $customDirectory 1
    Assert-Condition ((Normalize-PathEntry (Get-ItemProperty -LiteralPath $metadataKey).InstallLocation) -eq (Normalize-PathEntry $customDirectory)) 'The custom install directory was not registered.'

    # Seed a real SQLite history entry and synthetic settings/configuration in an isolated profile.
    New-Item -ItemType Directory -Force -Path $projectDirectory | Out-Null
    Push-Location $projectDirectory
    try {
        Invoke-App (Join-Path $customDirectory 'whychanged.exe') @('init') | Out-Null
        Invoke-App (Join-Path $customDirectory 'whychanged.exe') @('run', '--', 'cmd.exe', '/d', '/c', 'exit 0') | Out-Null
    } finally {
        Pop-Location
    }
    New-Item -ItemType Directory -Force -Path (Join-Path $dataDirectory 'updates') | Out-Null
    [System.IO.File]::WriteAllText((Join-Path $dataDirectory 'updates\enabled'), 'false')
    [System.IO.File]::WriteAllText((Join-Path $dataDirectory 'tui-language'), 'en')
    New-Item -ItemType Directory -Force -Path (Join-Path $projectDirectory '.whychanged') | Out-Null
    [System.IO.File]::WriteAllText((Join-Path $projectDirectory '.whychanged\commands'), "cmd.exe`n")
    $databasePath = Join-Path $dataDirectory 'whychanged.sqlite3'
    Assert-Condition ((Test-Path -LiteralPath $databasePath -PathType Leaf) -and (Get-Item $databasePath).Length -gt 0) 'The tracking database fixture was not created.'
    $beforeUpgrade = Get-DataFingerprint
    Assert-Condition (-not [string]::IsNullOrWhiteSpace($beforeUpgrade)) 'The user-data preservation fixture is empty.'
    $beforeRunningUpgrade = Get-DataFingerprint -ExcludeDatabase
    $seededExecutions = Get-SuccessfulExecutionContents (Join-Path $customDirectory 'whychanged.exe') $projectDirectory
    Assert-Condition ($seededExecutions.Count -gt 0) 'The tracking history fixture contains no successful execution.'

    # Fail immediately after removing the previous product inside the MSI transaction.
    # Windows Installer must roll the old product and its files back into place.
    $failedUpgradeLogPath = Join-Path $testRoot 'failed-upgrade-rollback.log'
    Invoke-Msi @('/i', $failedUpgradeMsiPath, '/qn', '/norestart') 'failed-upgrade-rollback.log' $false | Out-Null
    $removeExistingProductsLine = Get-MsiActionStartLine $failedUpgradeLogPath 'RemoveExistingProducts'
    $controlledFailureLine = Get-MsiActionStartLine $failedUpgradeLogPath 'FailUpgradeForLifecycleTest'
    Assert-Condition ($removeExistingProductsLine -lt $controlledFailureLine) 'The controlled upgrade failure did not run after RemoveExistingProducts.'
    Assert-Version (Join-Path $customDirectory 'whychanged.exe') $PreviousVersion
    Assert-One-Product $PreviousVersion | Out-Null
    Assert-PathEntryCount $customDirectory 1
    Assert-Condition ((Get-DataFingerprint) -ceq $beforeUpgrade) 'The failed upgrade rollback changed user data.'

    # Native Windows Installer Restart Manager handles a running CLI during a silent upgrade.
    $processInfo = [System.Diagnostics.ProcessStartInfo]::new()
    $processInfo.FileName = Join-Path $customDirectory 'whychanged.exe'
    $processInfo.WorkingDirectory = $projectDirectory
    $processInfo.UseShellExecute = $false
    $processInfo.CreateNoWindow = $true
    $processInfo.RedirectStandardOutput = $true
    $processInfo.RedirectStandardError = $true
    $processInfo.Environment['WHICHANGED_DATA_DIR'] = $dataDirectory
    $processInfo.Environment['WHICHANGED_KEY_BACKEND'] = 'file'
    foreach ($argument in @('run', '--', 'powershell.exe', '-NoProfile', '-NonInteractive', '-Command', 'Start-Sleep -Seconds 120')) {
        [void]$processInfo.ArgumentList.Add($argument)
    }
    $runningWhyChanged = [System.Diagnostics.Process]::Start($processInfo)
    $fixtureWatch = [System.Diagnostics.Stopwatch]::StartNew()
    $fixtureStdout = $runningWhyChanged.StandardOutput.ReadToEndAsync()
    $fixtureStderr = $runningWhyChanged.StandardError.ReadToEndAsync()
    Start-Sleep -Milliseconds 300
    Assert-Condition (-not $runningWhyChanged.HasExited) 'The WhyChanged process fixture did not stay running for the upgrade test.'

    # Major upgrade must retain the non-default directory and migrate the PATH feature state.
    Assert-Condition (-not $runningWhyChanged.HasExited) 'The running-process fixture exited before the upgrade began.'
    Invoke-Msi @('/i', $currentMsiPath, '/qn', '/norestart') 'major-upgrade.log' | Out-Null
    $restartEvidence = Select-String -LiteralPath (Join-Path $testRoot 'major-upgrade.log') -Pattern 'RESTART MANAGER:.*(shut down|shutdown)' -Quiet
    Assert-Condition $restartEvidence 'The upgrade log does not show Restart Manager shutdown activity.'
    Assert-Condition ($runningWhyChanged.WaitForExit(30000)) 'Windows Installer did not finish handling the running WhyChanged process.'
    $fixtureWatch.Stop()
    Write-Output "Running fixture: exit=$($runningWhyChanged.ExitCode), elapsed=$($fixtureWatch.Elapsed.TotalSeconds)s, stdout=$($fixtureStdout.Result), stderr=$($fixtureStderr.Result)"
    $runningWhyChanged.Dispose()
    Assert-Condition ((Get-DataFingerprint -ExcludeDatabase) -ceq $beforeRunningUpgrade) 'The running-process upgrade changed user preferences or project configuration.'
    Assert-Version (Join-Path $customDirectory 'whychanged.exe') $CurrentVersion
    Assert-SuccessfulExecutionsPreserved $seededExecutions (Join-Path $customDirectory 'whychanged.exe') $projectDirectory
    $currentProduct = Assert-One-Product $CurrentVersion
    Assert-PathEntryCount $customDirectory 1
    Assert-Condition ((Normalize-PathEntry (Get-ItemProperty -LiteralPath $metadataKey).InstallLocation) -eq (Normalize-PathEntry $customDirectory)) 'The upgrade changed the custom installation directory.'
    $afterMajorUpgradeFingerprint = Get-DataFingerprint

    # A separately built MSI with the same version and a new ProductCode must replace the current product.
    $previousProductCode = $currentProduct.PSChildName
    Invoke-Msi @('/i', $sameVersionMsiPath, '/qn', '/norestart') 'same-version-upgrade.log' | Out-Null
    Assert-Version (Join-Path $customDirectory 'whychanged.exe') $CurrentVersion
    $currentProduct = Assert-One-Product $CurrentVersion
    Assert-Condition ($currentProduct.PSChildName -ne $previousProductCode) 'The same-version upgrade did not replace the previous ProductCode.'
    Assert-PathEntryCount $customDirectory 1
    Assert-Condition ((Normalize-PathEntry (Get-ItemProperty -LiteralPath $metadataKey).InstallLocation) -eq (Normalize-PathEntry $customDirectory)) 'The same-version upgrade changed the custom installation directory.'
    Assert-Condition ((Get-DataFingerprint) -ceq $afterMajorUpgradeFingerprint) 'The same-version upgrade changed user data.'

    Push-Location -LiteralPath $projectDirectory
    try {
        $timeline = Invoke-App (Join-Path $customDirectory 'whychanged.exe') @('timeline', '--json')
    } finally {
        Pop-Location
    }
    $timelineObject = ConvertFrom-Json -InputObject $timeline -NoEnumerate
    $successfulItems = @($timelineObject | Where-Object { $null -ne $_.execution.execution.exit_code -and $_.execution.execution.exit_code -eq 0 })
    Assert-Condition ($successfulItems.Count -ge 1) 'The installed CLI cannot read preserved tracking history.'
    $firstExecution = $successfulItems[0].execution
    Assert-Condition ($null -ne $firstExecution.snapshot.state) 'The installed CLI cannot read preserved snapshot data.'
    Assert-Condition ((Invoke-App (Join-Path $customDirectory 'whychanged.exe') @('update', 'status')) -match 'disabled') 'The update preference was not preserved.'

    # Downgrade is rejected after the newer package is installed.
    Invoke-Msi @('/i', $previousMsiPath, '/qn', '/norestart') 'downgrade-rejected.log' $false | Out-Null
    Assert-Version (Join-Path $customDirectory 'whychanged.exe') $CurrentVersion
    Assert-One-Product $CurrentVersion | Out-Null
    Assert-PathEntryCount $customDirectory 1
    Assert-Condition ((Get-DataFingerprint) -ceq $afterMajorUpgradeFingerprint) 'The rejected downgrade changed user data.'

    # Reinstallation and repair use Windows Installer maintenance and must not add PATH entries or touch data.
    $reinstallProductCode = $currentProduct.PSChildName
    Invoke-Msi @('/i', $sameVersionMsiPath, '/qn', '/norestart', 'REINSTALL=ALL', 'REINSTALLMODE=omus') 'reinstall.log' | Out-Null
    $currentProduct = Assert-One-Product $CurrentVersion
    Assert-Condition ($currentProduct.PSChildName -eq $reinstallProductCode) 'Maintenance reinstallation changed the ProductCode.'
    Assert-PathEntryCount $customDirectory 1
    Remove-Item -LiteralPath (Join-Path $customDirectory 'whychanged.exe') -Force
    Invoke-Msi @('/fa', $currentProduct.PSChildName, '/qn', '/norestart') 'repair.log' | Out-Null
    Assert-Version (Join-Path $customDirectory 'whychanged.exe') $CurrentVersion
    Assert-PathEntryCount $customDirectory 1
    Assert-Condition ((Get-DataFingerprint) -ceq $afterMajorUpgradeFingerprint) 'Repair changed user data.'

    # Silent uninstall removes only MSI-owned application files and its exact PATH segment.
    Invoke-Msi @('/x', $currentProduct.PSChildName, '/qn', '/norestart') 'final-uninstall.log' | Out-Null
    foreach ($installedFile in @('whychanged.exe', 'whychanged.install.json', 'LICENSE', 'README.md')) {
        Assert-Condition (-not (Test-Path -LiteralPath (Join-Path $customDirectory $installedFile))) "Uninstall left the installer-managed $installedFile behind."
    }
    Assert-Condition ((Get-InstalledProducts).Count -eq 0) 'Uninstall left an Installed Apps entry behind.'
    Assert-PathEntryCount $customDirectory 0
    Assert-Condition ((Get-DataFingerprint) -ceq $afterMajorUpgradeFingerprint) 'Uninstall changed user data.'
    $remainingPathEntries = Get-SystemPathEntries
    Assert-Condition ($remainingPathEntries.Count -eq $baselinePathEntries.Count) 'Uninstall changed unrelated system PATH entries.'
    for ($index = 0; $index -lt $baselinePathEntries.Count; $index++) {
        Assert-Condition ($remainingPathEntries[$index] -ieq $baselinePathEntries[$index]) 'Uninstall changed the order or value of an unrelated system PATH entry.'
    }

    Write-Output "Passed $Architecture MSI install, custom directory, PATH, running-process upgrade, same-version replacement, failed-upgrade rollback, downgrade, repair, uninstall, reinstallation, and user-data preservation checks."
} finally {
    if ($null -eq $originalDataDir) { Remove-Item Env:WHICHANGED_DATA_DIR -ErrorAction SilentlyContinue } else { $env:WHICHANGED_DATA_DIR = $originalDataDir }
    if ($null -eq $originalKeyBackend) { Remove-Item Env:WHICHANGED_KEY_BACKEND -ErrorAction SilentlyContinue } else { $env:WHICHANGED_KEY_BACKEND = $originalKeyBackend }
}
