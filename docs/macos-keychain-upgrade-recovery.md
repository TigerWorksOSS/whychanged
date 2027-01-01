# macOS Keychain upgrade recovery

## Verified behavior

The v0.4.0-to-v0.5.0 upgrade is covered by the native GitHub-hosted macOS regression workflow. It uses a disposable runner Keychain and a synthetic project. The workflow checks whether the prior fingerprint identity and history remain readable, and whether a denied capture remains noninteractive, bounded, diagnostic, and preserves the child process exit status.

## Manual recovery (unverified)

Manual authorization recovery has not been independently tested. Treat these steps as guidance only; they are not a verified WhyChanged recovery procedure.

If macOS reports that a previously trusted app is requesting Keychain access again after an update, first verify that the update was expected and came from the trusted distribution source. Apple explains that an app change can invalidate prior trust and require authorization again. In Keychain Access, locate the specific WhyChanged generic password item in the relevant keychain, inspect its Access Control settings, and grant access only to the verified WhyChanged executable if that is the option presented. Do not enable access for all applications. Follow the system's authorization UI yourself; WhyChanged does not automate it.

If the item remains inaccessible, stop recording and preserve the existing data directory and Keychain item. Do not delete the item or create a replacement key: doing so can break fingerprint continuity and make existing history incomparable. Contact the project maintainer with sanitized diagnostics.

Apple documents per-item access controls and reauthorization after app changes in [Allow apps to access your keychain](https://support.apple.com/guide/mac-help/kychn002/26/mac/26) and [If a Mac app you’ve already trusted asks for keychain access](https://support.apple.com/guide/keychain-access/if-a-trusted-app-asks-for-keychain-access-kyca1331/mac). Apple also notes that some keychain items cannot be exported; do not assume the WhyChanged credential can be exported or restored through Keychain Access.
