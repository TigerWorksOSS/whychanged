param(
    [string]$SourcePath = (Join-Path $env:RUNNER_TEMP 'whychanged-wix-source')
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$pin = Get-Content (Join-Path $root 'installer/wix-source.json') -Raw | ConvertFrom-Json
if (-not (Test-Path -LiteralPath (Join-Path $SourcePath '.git'))) {
    if (Test-Path -LiteralPath $SourcePath) {
        Remove-Item -LiteralPath $SourcePath -Recurse -Force
    }
    New-Item -ItemType Directory -Force -Path $SourcePath | Out-Null
    & git init --quiet $SourcePath
    if ($LASTEXITCODE -ne 0) {
        throw 'Could not initialize the pinned WiX source checkout.'
    }
    & git -C $SourcePath remote add origin "https://github.com/$($pin.repository).git"
    if ($LASTEXITCODE -ne 0) {
        throw 'Could not configure the pinned WiX source repository.'
    }
    & git -C $SourcePath fetch --depth 1 origin "+refs/tags/$($pin.tag):refs/tags/$($pin.tag)"
    if ($LASTEXITCODE -ne 0) {
        throw 'Could not fetch the pinned WiX source tag.'
    }
    & git -C $SourcePath checkout --quiet --detach $pin.commit
    if ($LASTEXITCODE -ne 0) {
        throw 'Could not check out the pinned WiX source commit.'
    }
}
$source = (Resolve-Path -LiteralPath $SourcePath).Path
$revision = (& git -C $source rev-parse HEAD).Trim()
if ($LASTEXITCODE -ne 0 -or $revision -ne $pin.commit) {
    throw "WiX source checkout does not match pinned commit $($pin.commit)."
}

$dotnet = (Get-Command dotnet -ErrorAction Stop).Source
$dotnetRoot = Split-Path -Parent $dotnet
$sdkDirectory = Join-Path $dotnetRoot "sdk/$($pin.buildSdk)"
$sdkResolverDirectory = Join-Path $sdkDirectory 'Sdks'
if (-not (Test-Path -LiteralPath (Join-Path $sdkDirectory 'dotnet.dll') -PathType Leaf) -or
    -not (Test-Path -LiteralPath $sdkResolverDirectory -PathType Container)) {
    throw "Pinned .NET SDK $($pin.buildSdk) is missing from the active dotnet installation."
}

# WiX's source template omits an SDK version, so MSBuild otherwise selects the
# runner's newest installed SDK. Pin the generated global.json to the SDK
# installed above; SDK 9.0.317 includes the Source Link security fix and works
# with the runner's MSBuild 17.14.
$globalJsonTemplate = Join-Path $source 'src/internal/SetBuildNumber/global.json.pp'
if (-not (Test-Path -LiteralPath $globalJsonTemplate -PathType Leaf)) {
    throw 'The pinned WiX source tree is missing its global.json template.'
}
$templateText = [System.IO.File]::ReadAllText($globalJsonTemplate)
$pinnedTemplateText = [regex]::Replace(
    $templateText,
    '"sdk"\s*:\s*\{',
    "`"sdk`": {`n    `"version`": `"$($pin.buildSdk)`",",
    1
)
if ($pinnedTemplateText -eq $templateText) {
    throw 'Could not pin the SDK version in the WiX global.json template.'
}
[System.IO.File]::WriteAllText(
    $globalJsonTemplate,
    $pinnedTemplateText,
    [System.Text.UTF8Encoding]::new($false)
)

# The pinned WiX source uses SourceLink 8.0.0, which restores a vulnerable
# Microsoft.Build.Tasks.Git 8.0.0 dependency. Use the fixed SourceLink release
# whose net472 task assets are compatible with the runner's Visual Studio MSBuild.
$packageVersionsTemplate = Join-Path $source 'src/internal/SetBuildNumber/Directory.Packages.props.pp'
if (-not (Test-Path -LiteralPath $packageVersionsTemplate -PathType Leaf)) {
    throw 'The pinned WiX source tree is missing its package versions template.'
}
$packageVersionsText = [System.IO.File]::ReadAllText($packageVersionsTemplate)
$sourceLinkSourceLine = '<PackageVersion Include="Microsoft.SourceLink.GitHub" Version="8.0.0" />'
$sourceLinkPinnedLine = '<PackageVersion Include="Microsoft.SourceLink.GitHub" Version="' + $pin.sourceLinkVersion + '" />'
if (-not $packageVersionsText.Contains($sourceLinkSourceLine)) {
    throw 'Could not pin the SourceLink package version in the WiX source template.'
}
$pinnedPackageVersionsText = $packageVersionsText.Replace($sourceLinkSourceLine, $sourceLinkPinnedLine)
if (-not $pinnedPackageVersionsText.Contains($sourceLinkPinnedLine) -or
    $pinnedPackageVersionsText.Contains($sourceLinkSourceLine)) {
    throw 'The WiX source template did not retain the expected SourceLink package version.'
}

# The source's NuGet client packages also predate the security fix. Keep their
# versions aligned and use the patched release rather than suppressing NuGet audit.
foreach ($packageId in @('NuGet.Credentials', 'NuGet.Protocol', 'NuGet.Versioning')) {
    $sourceLine = '<PackageVersion Include="' + $packageId + '" Version="6.12.1" />'
    $pinnedLine = '<PackageVersion Include="' + $packageId + '" Version="' + $pin.nugetClientVersion + '" />'
    if (-not $pinnedPackageVersionsText.Contains($sourceLine)) {
        throw "Could not find pinned $packageId version in the WiX source template."
    }
    $pinnedPackageVersionsText = $pinnedPackageVersionsText.Replace($sourceLine, $pinnedLine)
}
[System.IO.File]::WriteAllText(
    $packageVersionsTemplate,
    $pinnedPackageVersionsText,
    [System.Text.UTF8Encoding]::new($false)
)

# WiX 6.0.2 still builds its CLI for net6.0. The pinned .NET 9 SDK reports
# NETSDK1138 for that legacy target, and WiX treats every warning as an error.
# Keep that one SDK lifecycle notice non-fatal while retaining the source
# build's warnings-as-errors behavior for all other diagnostics.
$wixBuildScript = Join-Path $source 'src/wix/wix.cmd'
if (-not (Test-Path -LiteralPath $wixBuildScript -PathType Leaf)) {
    throw 'The pinned WiX source tree is missing its CLI build script.'
}
$wixBuildScriptText = [System.IO.File]::ReadAllText($wixBuildScript)
$strictWarningSwitch = '-warnaserror'
$warningOverride = '-warnaserror -warnNotAsError:NETSDK1138'
$strictWarningCount = [regex]::Matches($wixBuildScriptText, [regex]::Escape($strictWarningSwitch)).Count
if ($strictWarningCount -eq 0) {
    throw 'Could not find WiX CLI warnings-as-errors switches to scope the SDK warning override.'
}
$wixBuildScriptText = $wixBuildScriptText.Replace($strictWarningSwitch, $warningOverride)
[System.IO.File]::WriteAllText(
    $wixBuildScript,
    $wixBuildScriptText,
    [System.Text.UTF8Encoding]::new($false)
)

$buildCommand = Join-Path $source 'devbuild.cmd'
if (-not (Test-Path -LiteralPath $buildCommand -PathType Leaf)) {
    throw 'The pinned WiX source tree is missing its build entry point.'
}

Push-Location $source
try {
    & $buildCommand release
    if ($LASTEXITCODE -ne 0) {
        throw "The pinned WiX $($pin.version) source build failed."
    }
} finally {
    Pop-Location
}

$publishDirectory = Join-Path $source 'build/wix/Release/publish/wix'
$wixAssembly = Join-Path $publishDirectory 'wix.dll'
$uiExtension = Join-Path $source 'build/UI.wixext/Release/netstandard2.0/WixToolset.UI.wixext.dll'
if (-not (Test-Path -LiteralPath $wixAssembly -PathType Leaf) -or
    -not (Test-Path -LiteralPath $uiExtension -PathType Leaf)) {
    throw 'The source build did not produce the WiX CLI and UI extension.'
}

$toolchainDirectory = Join-Path $env:RUNNER_TEMP 'whychanged-source-built-wix'
if (Test-Path -LiteralPath $toolchainDirectory) {
    Remove-Item -LiteralPath $toolchainDirectory -Recurse -Force
}
New-Item -ItemType Directory -Force -Path $toolchainDirectory | Out-Null
Copy-Item -Path (Join-Path $publishDirectory '*') -Destination $toolchainDirectory -Recurse -Force
Copy-Item -LiteralPath $uiExtension -Destination $toolchainDirectory -Force
[System.IO.File]::WriteAllText(
    (Join-Path $toolchainDirectory 'wix-source-revision.txt'),
    "$($pin.version) $revision`n"
)

$wixDll = Join-Path $toolchainDirectory 'wix.dll'
$uiExtension = Join-Path $toolchainDirectory 'WixToolset.UI.wixext.dll'
$versionOutput = & $dotnet $wixDll --version
if ($LASTEXITCODE -ne 0 -or ($versionOutput | Out-String) -notmatch [regex]::Escape($pin.version)) {
    throw 'The source-built WiX CLI did not report the pinned version.'
}
if (-not (Test-Path -LiteralPath $uiExtension -PathType Leaf)) {
    throw 'The source-built WiX UI extension was not staged.'
}

Write-Output "Built WiX $($pin.version) from pinned source commit $revision under the source license."
Write-Output "Staged CLI at $wixDll and UI extension at $uiExtension."
