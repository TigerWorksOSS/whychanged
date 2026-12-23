# WinGet distribution

The package ID is `TigerWorksOSS.WhyChanged`. The version directories mirror
the layout in [microsoft/winget-pkgs](https://github.com/microsoft/winget-pkgs).
The manifest points to the official Windows x64 release ZIP and declares
`whychanged.exe` as a portable executable.

For each new stable release:

1. Download the Windows x64 ZIP and its matching `.sha256` asset. Compare
   `Get-FileHash <zip> -Algorithm SHA256` with the published checksum.
2. Copy the previous manifest directory to the new version, without the
   leading `v`. Update all three `PackageVersion` values, the installer URL and
   SHA-256, and the versioned license URL. Confirm the executable path in the ZIP.
3. Run `winget validate --manifest <version-directory>` on Windows. The
   **WinGet packaging** workflow also validates the manifests, checks the
   release checksum, and launches the extracted executable on Windows.
4. Test the first install in Windows Sandbox using Microsoft's
   [submission instructions](https://learn.microsoft.com/en-us/windows/package-manager/package/winget-validation).
   For updates, install the previous published version and test upgrading to
   the candidate manifest. Check `whychanged --version` in a fresh terminal and
   verify that uninstall removes the command.
5. Submit the new version directory under
   `manifests/t/TigerWorksOSS/WhyChanged/` in
   [microsoft/winget-pkgs](https://github.com/microsoft/winget-pkgs). Once the
   package is indexed, verify it with
   `winget show --id TigerWorksOSS.WhyChanged --exact --source winget`.
