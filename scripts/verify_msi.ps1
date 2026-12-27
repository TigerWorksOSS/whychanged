param(
    [Parameter(Mandatory = $true)]
    [string]$MsiPath,

    [Parameter(Mandatory = $true)]
    [string]$Version,

    [Parameter(Mandatory = $true)]
    [ValidateSet('x64', 'arm64')]
    [string]$Architecture
)

$ErrorActionPreference = 'Stop'
$path = (Resolve-Path -LiteralPath $MsiPath).Path
$architectureMap = Get-Content (Join-Path (Split-Path -Parent $PSScriptRoot) 'installer/architectures.json') -Raw | ConvertFrom-Json
$settings = $architectureMap.$Architecture
$expectedTemplate = if ($Architecture -eq 'x64') { 'x64' } else { 'Arm64' }

$installer = New-Object -ComObject WindowsInstaller.Installer
$database = $installer.OpenDatabase($path, 0)
function Get-MsiProperty([string]$name) {
    $view = $database.OpenView("SELECT ``Value`` FROM ``Property`` WHERE ``Property`` = '$name'")
    $view.Execute()
    $record = $view.Fetch()
    if ($null -eq $record) {
        throw "MSI property $name is missing."
    }
    return $record.StringData(1)
}

$productName = Get-MsiProperty 'ProductName'
$productVersion = Get-MsiProperty 'ProductVersion'
$manufacturer = Get-MsiProperty 'Manufacturer'
$productCode = Get-MsiProperty 'ProductCode'
$aboutUrl = Get-MsiProperty 'ARPURLINFOABOUT'
$supportUrl = Get-MsiProperty 'ARPHELPLINK'
$releaseUrl = Get-MsiProperty 'ARPURLUPDATEINFO'
$template = $database.SummaryInformation(0).Property(7)
$packageCode = $database.SummaryInformation(0).Property(9)

$mediaView = $database.OpenView('SELECT `Cabinet` FROM `Media`')
$mediaView.Execute()
$mediaCount = 0
while ($null -ne ($mediaRecord = $mediaView.Fetch())) {
    $mediaCount++
    if (-not $mediaRecord.StringData(1).StartsWith('#')) {
        throw 'MSI payload cabinet is not embedded in the package.'
    }
}
if ($mediaCount -eq 0) { throw 'MSI package has no embedded payload cabinet.' }

if ($productName -ne 'WhyChanged' -or $productVersion -ne $Version -or $manufacturer -ne 'TigerWorksOSS') {
    throw 'MSI product name, version, or publisher metadata is incorrect.'
}
if ($productCode -notmatch '^\{[0-9A-Fa-f-]{36}\}$' -or $packageCode -notmatch '^\{[0-9A-Fa-f-]{36}\}$' -or $productCode -eq $packageCode) {
    throw 'MSI ProductCode or PackageCode metadata is invalid.'
}
if (($template -split ';')[0] -ne $expectedTemplate) {
    throw 'MSI architecture metadata does not match the requested architecture.'
}
if ($aboutUrl -ne 'https://whychanged.vercel.app' -or
    $supportUrl -ne 'https://github.com/TigerWorksOSS/whychanged/issues' -or
    $releaseUrl -ne 'https://github.com/TigerWorksOSS/whychanged/releases/latest') {
    throw 'MSI project, support, or release URLs are incorrect.'
}

$upgradeView = $database.OpenView('SELECT DISTINCT `UpgradeCode` FROM `Upgrade`')
$upgradeView.Execute()
$upgradeRecord = $upgradeView.Fetch()
if ($null -eq $upgradeRecord -or $upgradeRecord.StringData(1) -ne "{$($settings.upgradeCode.ToUpperInvariant())}") {
    throw 'MSI UpgradeCode does not match the stable architecture-specific code.'
}
Write-Output "Verified WhyChanged $Version ($Architecture MSI, ProductCode $productCode)."
