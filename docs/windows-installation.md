# Windows MSI installation

The GitHub Release MSI is the recommended Windows installation for WhyChanged.
Download the `windows-x86_64` package for x64 Windows or `windows-aarch64` for
Windows ARM64 from the [latest release](https://github.com/TigerWorksOSS/whychanged/releases/latest).
The x64 portable ZIP remains available.

Run the MSI and follow the Windows Installer wizard. The default directory is
`C:\Program Files\WhyChanged\`. The default feature set installs the executable,
registers WhyChanged in Installed Apps, and adds the install directory to the
system PATH. The custom setup screen lets users choose a different folder and
turn PATH integration off. PATH changes apply to terminals opened after setup.
No desktop shortcut is created and the application does not launch after setup.

The MSI never installs or configures automatic shell tracking. Shell hooks and
project tracking remain opt-in through WhyChanged's existing CLI commands.

## Upgrade, repair, and uninstall

To upgrade, download the newer MSI for the same architecture and run it. Windows
Installer performs a major upgrade, migrates the installed feature choices,
preserves a custom installation folder, and blocks downgrades. Same-version MSI
rebuilds are treated as upgrades so they cannot create side-by-side copies.
Windows Installer's Restart Manager handles files that are in use, and the
upgrade transaction is scheduled so a failed upgrade can roll back to the old
product.

Repair and reinstall use standard Windows Installer maintenance. Uninstall from
Settings → Apps → Installed apps. For silent installation or uninstallation,
open PowerShell as an administrator.

To uninstall silently, find the ProductCode and run `msiexec`:

```powershell
$productCode = (Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*' |
  Where-Object DisplayName -eq 'WhyChanged').PSChildName
msiexec.exe /x $productCode /qn /norestart
```

For silent installation, replace `VERSION` with the release version and `ARCH`
with `x86_64` for Windows x64 or `aarch64` for Windows ARM64.

```powershell
msiexec.exe /i .\whychanged-vVERSION-windows-ARCH.msi /qn /norestart
```

Choose a custom folder and disable PATH integration with the MSI feature
properties:

```powershell
msiexec.exe /i .\whychanged-vVERSION-windows-ARCH.msi /qn /norestart `
  APPLICATIONFOLDER='D:\Tools\WhyChanged' ADDLOCAL=MainFeature
```

Exit code `3010` means Windows Installer completed successfully but requires a
Windows restart to finish pending installer operations. Exit code `0` means no
restart was requested; open a new terminal to load the updated PATH.

## User data and privacy

Application files live under Program Files. Per-user WhyChanged data continues
to use `%APPDATA%\WhyChanged` unless `WHICHANGED_DATA_DIR` is set. Project-level
configuration stays in each project's `.whychanged` directory. The installer
does not include these directories as MSI components, so installation,
upgrade, repair, rollback, and uninstall do not remove or replace user data.
Uninstall removes only installer-managed files, MSI metadata, and the exact
WhyChanged PATH entry. Other PATH entries are left intact.

Automatic update checks retain the existing user setting and cache. If enabled,
an MSI installation's update notice names the installed and available versions
and links to the official MSI for the installed architecture. It never
downloads an update, opens a browser, or launches an installer. Disabling update
checks continues to suppress network requests and notices.

The first MSI builds are unsigned. SmartScreen may show a publisher warning.
Download packages only from the official GitHub release and compare the MSI's
SHA-256 digest with its adjacent checksum file. Code signing can be added to
the release job later using protected signing credentials.

Report MSI or Windows installation issues at
[TigerWorksOSS/whychanged/issues](https://github.com/TigerWorksOSS/whychanged/issues).

## MSI versioning and architecture migration

The authoritative version is the stable three-part version in `Cargo.toml`.
The release tag must be exactly `vMAJOR.MINOR.PATCH`. These three numeric parts
are copied directly to MSI `ProductVersion` only when they fit Windows
Installer's fields: major and minor are at most 255, and patch is at most
65535. Prerelease and build-metadata versions are not published as MSI builds.
Update checks continue to ignore prereleases and compare stable releases using
SemVer precedence.

Every MSI build gets a new ProductCode and PackageCode. Each architecture has
one immutable UpgradeCode and stable component GUIDs, so releases upgrade
versions of that architecture. x64 and ARM64 use separate UpgradeCodes. To
migrate architecture, uninstall the old architecture's MSI, then install the
new one. The MSI blocks a second architecture from being installed alongside
the first. User data is preserved during this migration.

## Release verification

GitHub Actions builds WiX Toolset 6.0.2 from the pinned upstream source commit
`b3f340393117094a75ea8ced77f2357e4aa095e7` under its Microsoft Reciprocal
License (MS-RL). WiX 6.0.2's published maintenance-fee agreement applies to
the project's precompiled binary releases; it explicitly allows independently
compiled binaries from source without that agreement. CI fetches and compiles
the source, and does not download or use a WiX binary release, accept an EULA,
or publish WiX. WiX 6 receives upstream security fixes through 2027-02-05, so
the pin must be reassessed before that support window ends. Review the exact
[WiX 6.0.2 source license](https://github.com/wixtoolset/wix/blob/v6.0.2/LICENSE.TXT),
[versioned maintenance-fee agreement](https://github.com/wixtoolset/wix/blob/v6.0.2/OSMFEULA.txt),
and [upstream lifecycle](https://docs.firegiant.com/wix/) before changing this
pin.

GitHub Actions runs the x64 lifecycle on a Windows x64 runner and ARM64
lifecycle on a native Windows ARM64 runner. The tests cover silent default and
custom installs, PATH selection, Installed Apps metadata, CLI version, a
controlled 0.1.1-to-current major upgrade while a WhyChanged command is
running, an intentionally failed upgrade that proves rollback, downgrade
rejection, repair, reinstallation, uninstall, and synthetic
profile/database/snapshot preservation. Windows tests also verify the MSI
architecture-specific update link and that disabled update checks stay local.
MSI metadata and SHA-256 files are validated before release publication.
Interactive appearance and wizard flow still need manual review on Windows.

## Pending graphical wizard review

- On a clean Windows x64 system and a native Windows ARM64 system, confirm the
  wizard opens with the official WhyChanged branding, application name, and
  release version.
- Step through Welcome, license, destination and custom setup, Ready, progress,
  and completion; confirm the folder control and feature selection are clear
  and usable.
- Try the default and a custom destination, then install with PATH enabled and
  disabled. Confirm the completed screen returns without launching WhyChanged
  or a terminal.
- Confirm Windows shows the expected administrator elevation prompt for the
  per-machine installation.
- Inspect the wizard at supported display scaling settings and confirm the
  logo, colors, text, and buttons remain readable.
