# TUI localization

`locales/en.json` is the canonical English catalog. The TUI embeds approved
community translations from `locales/reviewed/` at build time. Missing messages
fall back to English. The language picker can list a locale before its first
approved export.

## Contribute translations

Community contributors submit translations in [Crowdin](https://crowdin.com/project/whychanged). Keep placeholders such
as `{path}`, `{count}`, and `{command}` verbatim. You can reorder them for your
language. Keep keyboard shortcuts, command examples, IDs, and technical names.

Translators propose wording. Maintainers assign the Proofreader role to trusted
reviewers for their languages. Proofreaders review suggestions before approving
them. GitHub receives approved entries only.

Run `python3 scripts/check-locales.py` to validate keys, placeholders, and
shortcuts. The report counts bundled keys. Crowdin is the source for live
translation and approval progress.

## Add a language

Add it to the Crowdin target list while preserving existing targets. Crowdin
can export additional locales without a Rust change. Optionally add the native
display name to `locales/languages.json` and use BCP 47 tags such as `pt-BR`.
Unregistered locales appear by tag. The registry accepts `"direction": "rtl"`
for future locales. Check bidirectional layout, shaping, and cursor behavior in
target terminals before rolling out an RTL locale.

## Connect Crowdin and GitHub

Use a public, file-based WhyChanged project on Crowdin's Free plan or an
approved open-source plan. Set English as its source and enable Thai,
Simplified Chinese, Traditional Chinese, Japanese, Korean, Spanish, French,
German, Brazilian Portuguese, Russian, Vietnamese, Indonesian, Turkish, and
Polish. Keep any additional existing targets. Crowdin's `es-ES` target maps to
the app's `es` catalog.

Allow community members to join as translators. Assign the Proofreader role to
trusted accounts per language and enable **Export only approved translations**
and **Skip untranslated strings** in the project settings. Keep automatic
pre-translation and approval disabled. Existing approved translations stay in
Crowdin and continue to export.

Set these repository variables and secrets in GitHub Actions settings.

| Kind | Name | Value |
| --- | --- | --- |
| Variable | `CROWDIN_PROJECT_ID` | WhyChanged's numeric Crowdin project ID |
| Secret | `CROWDIN_PERSONAL_TOKEN` | Crowdin token with source upload and translation export access |
| Variable | `CROWDIN_SYNC_APP_CLIENT_ID` | Client ID for a GitHub App installed on this repository |
| Secret | `CROWDIN_SYNC_APP_PRIVATE_KEY` | Private key for the GitHub App |
| Variable | `CROWDIN_SYNC_ENABLED` | `true` to enable sync |

Grant the GitHub App write access to repository contents and pull requests.
Its installation token lets the translation PR trigger the same CI as other
PRs. **Crowdin synchronization** runs hourly at minute 17 UTC, after English
source changes, and on manual dispatch from `main`. Each run uses one export
for all languages and validates it before publishing.

The workflow opens or updates one signed-off PR from `crowdin/tui-translations`
and skips unchanged catalogs. Review the PR before merging. Make manual
repository changes on a separate branch. The workflow stops if it encounters
maintainer commits on the synchronization branch or an export that conflicts with
changes to reviewed catalogs on `main` since the pending snapshot was generated.
If approvals are withdrawn and the pending changes disappear, the workflow closes
its PR. It reopens that PR if the same approved export returns.

When removing an English key or changing its placeholders, update or remove
affected approved catalog entries in the same change. The next Crowdin sync
refreshes the exports.

[English TUI screenshot](localization-screenshots/en.png)
