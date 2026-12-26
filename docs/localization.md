# TUI localization

`locales/en.json` is the English source catalog. The TUI reads compiled-in
catalogs and keeps working offline. For each message it tries a Crowdin-approved
translation, a locally bundled draft, and then English. The initial drafts in
`locales/draft/` were generated with a local language model and edited for
terminology and rendering. They are unreviewed. `locales/reviewed/` is
reserved for approved exports. The picker marks languages that still use
draft strings with an asterisk.

## Translate a message

Translate in the WhyChanged Crowdin project or submit a pull request editing
a draft JSON catalog. Keep each English key and copy placeholders such as
`{path}`, `{count}`, and `{command}` verbatim. You can reorder placeholders
for your language. Retain the keyboard shortcuts, command examples, IDs, and
technical names. Omit a key when its translation is unavailable. Duplicate
keys, unknown keys, and altered placeholders fail CI.

Run `python3 scripts/check-locales.py` to validate catalogs and see key coverage.
The report counts accepted keys independently of linguistic quality.

## Add a language

Crowdin can export additional target languages without a Rust change. The
build automatically embeds every exported catalog. Add an entry to
`locales/languages.json` for a native display name. A locale with no entry is
displayed by its locale tag. The picker can expose a locale before its
Crowdin export if it has a registry entry. Keep using BCP 47 tags such as
`pt-BR`.

The registry accepts `"direction": "rtl"` for future right-to-left locales.
The renderer uses the direction for alignment and retains the logical order of
interpolated paths and commands. Adding an RTL translation also requires
checking bidirectional layout, shaping, and cursor behavior in target
terminals.

## Connect Crowdin and GitHub

Use the repository's existing WhyChanged file-based project when available.
Set English as its source and add any missing initial targets from
`locales/languages.json` while keeping the current target list. Crowdin's
`es-ES` target exports to the app's `es` catalog. The workflow uploads the
English catalog and exports approved entries only. Community review and
approval happen in Crowdin. Initial drafts are local and the workflow does
not upload or approve them.

Set these repository variables and secrets in GitHub Actions settings.

| Kind | Name | Value |
| --- | --- | --- |
| Variable | `CROWDIN_PROJECT_ID` | WhyChanged's numeric Crowdin project ID |
| Secret | `CROWDIN_PERSONAL_TOKEN` | Crowdin token with source upload and translation export access |
| Variable | `CROWDIN_SYNC_APP_CLIENT_ID` | Client ID for a GitHub App installed on this repository |
| Secret | `CROWDIN_SYNC_APP_PRIVATE_KEY` | Private key for the GitHub App |
| Variable | `CROWDIN_SYNC_ENABLED` | `true` to enable sync |

Grant the GitHub App write access to repository contents and pull requests.
Its installation token allows the automated translation PR to trigger the
same CI as contributor PRs. After the workflow is on `main`, run
**Crowdin synchronization** manually and check the source upload and
approved export. Future runs follow English source changes and run daily.
The workflow opens or updates a signed-off translation PR when the approved
export changes. Review the PR before merging.

When removing an English key or changing its placeholders, update or remove
the affected entries in both local catalog directories in the same change.
The next Crowdin sync refreshes the approved exports.

## Terminal screenshots

These captures show the running TUI in macOS Terminal with synthetic local run
history. The Traditional Chinese capture uses a narrow terminal.

[English](localization-screenshots/en.png) ·
[Thai](localization-screenshots/th.png) ·
[Traditional Chinese](localization-screenshots/zh-TW.png) ·
[French](localization-screenshots/fr.png)
