param(
    [Parameter(Mandatory = $true)]
    [ValidateSet('x64', 'arm64')]
    [string]$Architecture,

    [Parameter(Mandatory = $true)]
    [string]$BinaryPath,

    [Parameter(Mandatory = $true)]
    [string]$OutputPath,

    [string]$Version,

    [switch]$InjectUpgradeFailure
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$architectureMap = Get-Content (Join-Path $root 'installer/architectures.json') -Raw | ConvertFrom-Json
$settings = $architectureMap.$Architecture
if ($null -eq $settings) {
    throw 'The requested MSI architecture is not configured.'
}

if ([string]::IsNullOrWhiteSpace($Version)) {
    $manifest = Get-Content (Join-Path $root 'Cargo.toml') -Raw
    $match = [regex]::Match($manifest, '(?m)^version\s*=\s*"([0-9]+\.[0-9]+\.[0-9]+)"\s*$')
    if (-not $match.Success) {
        throw 'Cargo.toml does not contain a stable three-part package version.'
    }
    $Version = $match.Groups[1].Value
}

if ($Version -notmatch '^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$') {
    throw 'MSI versions must be stable MAJOR.MINOR.PATCH values without prerelease or build metadata.'
}
$parts = $Version.Split('.') | ForEach-Object { [uint32]$_ }
if ($parts[0] -gt 255 -or $parts[1] -gt 255 -or $parts[2] -gt 65535) {
    throw 'MSI ProductVersion requires major and minor <= 255 and patch <= 65535.'
}

$binary = (Resolve-Path -LiteralPath $BinaryPath).Path
$iconPath = Join-Path $root 'assets/branding/favicon.ico'
$licensePath = Join-Path $root 'LICENSE'
$readmePath = Join-Path $root 'README.md'
$markerPath = Join-Path $root "installer/markers/whychanged-$($settings.artifactArch).install.json"
$wixLicensePath = Join-Path $root 'installer/license.rtf'
$bannerPath = Join-Path $root 'installer/branding/installer-banner.bmp'
$dialogPath = Join-Path $root 'installer/branding/installer-dialog.bmp'
$destination = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputPath)
New-Item -ItemType Directory -Force -Path (Split-Path -Parent $destination) | Out-Null
$wixDll = $env:WHICHANGED_WIX_DLL
$uiExtension = $env:WHICHANGED_WIX_UI_EXTENSION
if ([string]::IsNullOrWhiteSpace($wixDll) -or
    -not (Test-Path -LiteralPath $wixDll -PathType Leaf) -or
    [string]::IsNullOrWhiteSpace($uiExtension) -or
    -not (Test-Path -LiteralPath $uiExtension -PathType Leaf)) {
    throw 'The pinned source-built WiX CLI and UI extension must be staged on the CI runner.'
}

$arguments = @(
    'build',
    '-arch', $Architecture,
    '-ext', $uiExtension,
    (Join-Path $root 'installer/Package.wxs'),
    '-o', $destination,
    '-d', "ProductVersion=$Version",
    '-d', "BinaryPath=$binary",
    '-d', "IconPath=$iconPath",
    '-d', "LicensePath=$licensePath",
    '-d', "ReadmePath=$readmePath",
    '-d', "MarkerPath=$markerPath",
    '-d', "WixLicensePath=$wixLicensePath",
    '-d', "BannerPath=$bannerPath",
    '-d', "DialogPath=$dialogPath",
    '-d', "MsiArchitecture=$($settings.artifactArch)",
    '-d', "UpgradeCode=$($settings.upgradeCode)",
    '-d', "ApplicationComponentGuid=$($settings.applicationComponentGuid)",
    '-d', "MetadataComponentGuid=$($settings.metadataComponentGuid)",
    '-d', "PathComponentGuid=$($settings.pathComponentGuid)",
    '-d', "InjectUpgradeFailure=$($InjectUpgradeFailure.IsPresent.ToString().ToLowerInvariant())"
)
& dotnet $wixDll @arguments
if ($LASTEXITCODE -ne 0) {
    throw 'WiX failed to build the MSI package.'
}
if (-not (Test-Path -LiteralPath $destination -PathType Leaf)) {
    throw 'WiX did not create the requested MSI package.'
}
