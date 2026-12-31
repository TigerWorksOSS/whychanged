# WhyChanged

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/branding/whychanged-logo-dark.svg">
  <img src="assets/branding/whychanged-logo-light.svg" alt="WhyChanged Terminal + Diff logo" width="284" height="64">
</picture>

[Brand assets and usage guide](assets/branding/README.md)

**It worked yesterday. What changed?**

WhyChanged is a local-first command-line tool for debugging failed builds, tests,
and scripts. It compares the environment of a failed command with its last
successful run and shows what changed in your toolchain, project, or shell
environment.

![Terminal demo: a tracked command passes, fails after .node-version changes, and WhyChanged reports the changed file](assets/terminal-demo.gif)

![Terminal demo still showing WhyChanged detecting a changed .node-version file](assets/terminal-demo-preview.png)

**[Website](https://whychanged.vercel.app)** · [Quick start](#quick-start) · [Installation](#installation) · [CLI reference](#cli-reference) · [Contribute](#contributing-and-support) · [Releases](https://github.com/TigerWorksOSS/whychanged/releases)

## Installation

### Windows MSI (recommended)

Download the MSI for your processor from the
[latest WhyChanged release](https://github.com/TigerWorksOSS/whychanged/releases/latest):

- `whychanged-vVERSION-windows-x86_64.msi` for Windows x64.
- `whychanged-vVERSION-windows-aarch64.msi` for Windows ARM64.

Run the MSI and follow the Windows Installer wizard. The default location is
`C:\Program Files\WhyChanged\`. The installer adds WhyChanged to the system
`PATH` by default; use **Custom Setup** to turn that feature off. Open a new
terminal after installation and check it with:

```powershell
whychanged --version
```

To upgrade, download and run the newer MSI for the same architecture. Windows
Installer replaces the previous version and carries over the install folder and
PATH feature choice. To uninstall interactively, use **Settings → Apps →
Installed apps → WhyChanged**.

For silent installation or uninstallation, open PowerShell as an administrator.
Replace `VERSION` and `ARCH` with the release version and matching package
architecture (`x86_64` or `aarch64`):

```powershell
msiexec.exe /i .\whychanged-vVERSION-windows-ARCH.msi /qn /norestart
```

```powershell
$productCode = (Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*' |
  Where-Object DisplayName -eq 'WhyChanged').PSChildName
msiexec.exe /x $productCode /qn /norestart
```

The silent install command can select a custom folder and omit PATH integration:

```powershell
msiexec.exe /i .\whychanged-vVERSION-windows-ARCH.msi /qn /norestart `
  APPLICATIONFOLDER='D:\Tools\WhyChanged' ADDLOCAL=MainFeature
```

The installer stores the executable under Program Files and leaves all user
configuration, update preferences, SQLite history, snapshots, and shell-related
project files in the existing per-user data locations. Uninstall removes the
installer-managed files and its exact PATH entry while preserving user data.
The MSI does not configure shell tracking or launch WhyChanged after setup.

Initial MSI packages are unsigned. Windows SmartScreen may show a publisher
warning; confirm the package came from the official WhyChanged GitHub release
and check its published SHA-256 file. Report installation problems at
[GitHub Issues](https://github.com/TigerWorksOSS/whychanged/issues).
See the [Windows MSI installation guide](docs/windows-installation.md) for
architecture migration, version mapping, data preservation, and release checks.

### Windows portable ZIP

Windows users can also install or update the portable x64 ZIP manually. Scoop
remains available for existing users:

```powershell
scoop bucket add tigerworksoss https://github.com/TigerWorksOSS/scoop-bucket
scoop install tigerworksoss/whychanged
whychanged --version
```

To upgrade an existing Scoop installation:

```powershell
scoop update
scoop update whychanged
```

To uninstall an existing Scoop installation:

```powershell
scoop uninstall whychanged
```

Scoop preserves local run history during upgrades and uninstallation.

### Homebrew, manual archives, and Cargo

On macOS or Linux with Homebrew:

```sh
brew install TigerWorksOSS/tap/whychanged
whychanged --version
```

The tap installs a prebuilt binary for Apple Silicon or Intel macOS, or ARM64 or
x86-64 Linux with glibc 2.39 or newer. For manual installation, download the
matching archive and its SHA-256 file, extract the executable, and place it on
your `PATH`. Windows x86-64 retains a ZIP archive alongside the recommended
MSI. Windows batch-file argument handling remains outside the verified usage
described here.
See the [latest release](https://github.com/TigerWorksOSS/whychanged/releases/latest)
and [artifact list](docs/releasing.md).

On Windows, macOS, or Linux, you can also install from crates.io. This
builds locally and requires Rust 1.89 or newer and a C compiler (MSVC
Build Tools for the Windows MSVC toolchain).

```sh
cargo install whychanged --locked
whychanged --version
```

To build from the latest repository source:

```sh
git clone https://github.com/TigerWorksOSS/whychanged.git
cd whychanged
cargo install --path . --locked
```

## Update checks

Automatic update checks are enabled by default, including for existing
installations. After an interactive tracked run, WhyChanged can check GitHub in
the background with a three-second timeout. It reuses successful results for
24 hours. If GitHub is unreachable, WhyChanged silently retries on a later run,
starting after 15 minutes and backing off up to 24 hours. Set
`WHICHANGED_OFFLINE=1` to skip automatic checks when you know you are offline.

```sh
whychanged update status   # Show the setting without contacting GitHub
whychanged update disable  # Turn off automatic update requests and notices
whychanged update enable   # Turn automatic checks back on
whychanged update check    # Check now, even with automatic checks disabled
```

The setting and cache are stored in the user data directory (or the directory
selected by `WHICHANGED_DATA_DIR`), under `updates/`. WhyChanged prints at most
one automatic notice per release to an interactive terminal's stderr. It
suppresses notices in CI and when input or output is redirected. Manual checks
report the result each time and respect GitHub's rate limits.

Update checks request the official repository's latest stable release over
HTTPS. GitHub receives ordinary request metadata such as your IP address.
WhyChanged sends no credentials, telemetry, or project data. MSI installations
are directed to download and run the matching architecture's newer MSI. Other
installations retain their existing upgrade guidance, including
`brew upgrade whychanged`, `cargo install whychanged --locked`, or replacing a
standalone executable with the matching verified release archive. WhyChanged
never downloads, opens a browser, or installs an update automatically.

## Quick start

In your project directory, run `whychanged init`, then wrap a command while it
still works, for example `whychanged run -- cargo test`. When it fails later,
repeat the same invocation from the same directory to compare it with that
successful baseline.

To see the comparison immediately, try this in a POSIX shell. The sample
version check needs no Node.js installation. The subshell keeps the project
and its history isolated from your usual workspace.

```sh
(
  demo=$(mktemp -d) || exit 1
  export WHICHANGED_DATA_DIR="$demo/data"
  export WHICHANGED_KEY_BACKEND=file
  mkdir "$demo/project" && cd "$demo/project" || exit 1
  whychanged init || exit 1

  printf '22\n' > .node-version
  whychanged run -- sh -c 'grep -qx 22 .node-version' || exit 1

  printf '24\n' > .node-version
  whychanged run -- sh -c 'grep -qx 22 .node-version' || { test "$?" -eq 1 || exit 1; }

  whychanged status
  whychanged diff
  whychanged timeline
  printf 'Demo files: %s\n' "$demo"
)
```

The second run intentionally exits with status 1 and prints a comparison.
`diff` prints it again. This excerpt is from v0.1.1:

```text
Environment changes
  .node-version            changed

1 change detected.
These changes may be relevant to the failure.
```

## Why use WhyChanged?

A test can fail with the same commit checked out because a different executable
is on `PATH`, a virtual environment changed, or a local file was edited.
WhyChanged ties those observations to an actual successful run, so you have a
baseline even when the commit stayed the same. The report gives you leads to
investigate.

| Question | Git | WhyChanged |
| --- | --- | --- |
| What changed in the source? | Shows file status, patches, and commit history. | Reports changes in selected project files and available working-tree metadata. |
| What changed since this command last passed? | Provides repository state and history. | Compares matching runs, including relevant runtime versions and selected environment settings. |
| What about a directory outside Git? | Repository history requires a Git repository. | Initializes local run history with `.whychanged/project`. |

Use Git for version control and WhyChanged alongside it for command
diagnostics. WhyChanged takes snapshots at tracked runs. Continuous file
watchers answer which filesystem events happened between runs.

### Where it helps

- **A Rust test started failing.** Wrap `cargo test` to check for changes in
  `Cargo.lock`, the Rust toolchain, and the checkout.
- **A frontend build broke after switching Node versions.** Wrap
  `npm run build` and look for changes in Node, package-manager versions,
  and recognized lockfiles.
- **A Python script works in one terminal but fails in another.** Track the
  same invocation in the same directory and compare Python's executable and
  selected virtual-environment settings.

## What gets recorded

- **Run history in local SQLite.** Inspect exit status, timestamps, and
  environment snapshots. History defaults to 1,000 runs per project,
  50,000 total, and 365 days.
- **Targeted project snapshots.** Common root-level manifests, lockfiles,
  and tool-version files are fingerprinted. Probes cover relevant tools
  from Rust, Node.js, Python, Go, Java, and Git.
- **Git context when available.** Checkouts and worktrees have separate
  histories. Bounded working-tree snapshots can detect changes to dirty
  tracked files and untracked files. Git filters can cause this check to
  be skipped, and dirty submodule contents are excluded.
- **Normal command execution.** The explicit wrapper passes arguments
  directly, leaves terminal output visible, and returns the child's exit
  status. If tracking fails, it still launches the command.

Use `whychanged diff` to see which PATH entries were added, removed, or
reordered between runs. Runtime changes include the previous and current
executable paths and the PATH entries that resolved them, even when both
executables report the same version. Use `whychanged show <run-id>` to see
the recorded entries and `whychanged doctor` to check current runtime
resolution for an initialized project. Use `whychanged compare <before-id>
<after-id>` to compare any two retained runs. These commands support `--json`.
Entry positions start at 1. Comparisons keep duplicate occurrences in order
and distinguish relative reordering from positions shifting after an insertion
or removal. Snapshots keep up to 32 entries, with 256 characters per displayed
entry. For a changed PATH, diff reports incomplete coverage if an entry list was
capped or an older snapshot has no entries. An empty entry is displayed
as `.`, and the executable location includes the working directory.

WhyChanged needs no account or telemetry service. File contents, environment
values other than bounded PATH metadata, command arguments, and command
output stay out of its stored history. Paths, Git refs, versions, and other
metadata can still be sensitive. Sanitize diagnostics before sharing them. See
[security and privacy details](SECURITY.md).

New installations use the system credential store for the fingerprint key.
For unattended environments with no usable store, set
`WHICHANGED_KEY_BACKEND=file` before the first capture in a private
`WHICHANGED_DATA_DIR`. Existing file-backed histories can migrate with
`whychanged migrate-key`. Configure retention with
`WHICHANGED_MAX_EXECUTIONS`, `WHICHANGED_MAX_TOTAL_EXECUTIONS`, and
`WHICHANGED_RETENTION_DAYS`. Use `WHICHANGED_RUNTIMES` for a comma-separated
list of additional supported probes. Ruby, Bundler, .NET, PHP, and Composer
are selected by project markers or by setting
`WHICHANGED_RUNTIMES=ruby,bundle,dotnet,php,composer`. Projects can also
enable [PHP diagnostics](docs/architecture.md#project-specific-php-diagnostics)
for the PHP version, loaded modules, and INI configuration summary. See
[runtime probe details](docs/architecture.md#runtime-probes) and
[local performance measurements](docs/performance.md).

Run `whychanged retention` (or `whychanged retention --json`) to see the
effective limits and count stored executions eligible for cleanup without
deleting history. The counts apply the age limit across all projects, then
the count limit for the current project, then the total count limit across
all projects. Outside a project, the preview applies only the global limits.
The report includes the last cleanup that removed executions, if recorded.
Actual cleanup runs when a new execution is saved.

### Project-specific snapshot inputs

Create `.whychanged/snapshot.json` at the project root to add files and
environment variables to the default snapshot inputs. This applies to explicit
runs and automatic shell tracking, including runs started in subdirectories.

```json
{
  "files": ["Makefile", "config/build.toml"],
  "environment": ["BUILD_PROFILE", "FEATURE_FLAGS"]
}
```

Both lists are optional. Use literal project-relative paths with `/` separators
and environment variable names such as `BUILD_PROFILE`. WhyChanged skips invalid
entries, missing inputs, symlinks, and files larger than 4 MiB. Environment
variable names containing common secret markers such as `TOKEN` or `PASSWORD`
are also skipped. The snapshots retain the input names and keyed fingerprints.
Adding or removing an input can appear in comparisons with earlier snapshots.

The JSON file must be a regular file no larger than 16 KiB, with at most 32 file
entries and 64 environment entries. If it is unreadable, malformed, contains
unknown fields, or exceeds these limits, WhyChanged uses the default inputs.

## Automatic shell tracking

Optional hooks are available in interactive **Zsh** and **Fish**. Run the
matching line in your shell or add it to your startup file yourself.

```zsh
eval "$(whychanged shell init zsh)"
```

```fish
whychanged shell init fish | source
```

Run `whychanged init` and `whychanged enable` in each project you want to
track. Hooks record simple allowlisted commands such as `cargo test` or
`npm run build`. They skip pipelines, compound commands, and multiline
input. Fish also skips shell expansions and commands shadowed by functions.
Use the explicit wrapper for commands you want to track directly from any
shell. Run `whychanged disable` to turn off the project's hooks.

Run `whychanged-doctor` from the same interactive shell to check hook
registration. The standalone `whychanged doctor` cannot inspect its parent
shell.

Put one executable basename per line in
`.whychanged/commands` to replace the default allowlist. Blank lines and
lines beginning with `#` are ignored. An empty file disables automatic
eligibility, and removing the file restores the defaults. Review the list
with `whychanged status`. To diagnose a skipped command, pipe a
sanitized example to `whychanged shell check` (add `--fish` for Fish).
This checks syntax and project settings without running or recording it.

## Browse history in the terminal

On first launch, `whychanged tui` asks you to confirm that you understand the
TUI is in beta. Use the arrow keys or Tab and Enter to choose Continue or Exit;
Escape exits. Acceptance is stored in `tui-preferences.json` in the WhyChanged data directory.
Existing `tui-beta` acknowledgements are honored.

Run `whychanged tui` in an interactive terminal. The browser opens the most
recently active project. It reads up to 10,000 recent run summaries per project
and loads snapshots on demand. If history is empty, run
`whychanged run -- cargo test` in an initialized Rust project in another
terminal, then press `r` to refresh. Refresh keeps the current project selected.
If you recorded the run in another project, press `p`, select that project
with the arrow keys and press Enter.

The browser works without the fingerprint key and does not run commands, probe
runtimes or check for updates. The Projects screen can toggle automatic
tracking, remove local project setup while keeping history, or forget a
project. Deinit and forget display the canonical project root and require
typing `deinit` or `forget`; Escape cancels without changing project data.
Forgetting uses the same storage cleanup as `whychanged forget`. SQLite may
create its usual `-shm` and `-wal` sidecars when browsing history. If you use
`WHICHANGED_DATA_DIR`, set it as you would for the CLI.

| Keys | Action |
| --- | --- |
| `p`, then arrows and Enter | Select a recorded project |
| `e` | Toggle automatic tracking for the selected project |
| `d` | Deinit selected project; type `deinit` to confirm and preserve history |
| `x` | Forget selected project; type `forget` to confirm and remove its history |
| `1`, `2`, `3` or Tab | Switch between overview, history and duration timeline |
| ↑ / ↓ or `k` / `j` | Select a run or scroll details |
| `/` then Enter, `f` | Search command labels or run IDs, toggle failures only |
| Enter | Inspect the selected snapshot |
| `c` | Compare with the earlier successful run matching the command and directory |
| `b` | Pin or clear a manual baseline, then select another run and press `c` |
| `t` | Preview and choose Default, Light, Nord, Dracula or Monochrome; Enter saves and Esc cancels |
| `r` | Reload history |
| `l` | Choose the TUI language or follow the system language |
| `?`, Esc, `q` | Show help, go back or clear filters, quit |

Comparisons stack on narrow terminals. Environment changes appear by variable
name without values or fingerprint strings. Paths, runtime versions and branch
names may be sensitive. Set `NO_COLOR` for monochrome output. For scripts and
CI use `whychanged timeline --json` or `whychanged compare ID ID --json`.
The TUI requires terminal input and output and exits with status 2 if redirected.
If preferences cannot be saved, choose retry, continue for the current session, or exit.

The TUI follows your system language by default. Press `l` (or uppercase `L`), choose a
language with the arrows, and press Enter. Your selection is saved under the
WhyChanged data directory in `tui-preferences.json`. Existing `tui-language` preferences are migrated. Choose **System default** to
restore automatic detection. Messages missing from the selected language
appear in English until a community translation is approved and bundled. See the
[localization guide](docs/localization.md) to contribute.

## CLI reference

Run `whychanged --help` or add `--help` to a subcommand for its options.
On color-capable terminals, teal marks headings and information, green marks
success, yellow marks warnings, and red marks errors. Set `NO_COLOR` (even to
an empty value) for plain text. Redirected streams and `--json` output are
always unstyled.

| Command | Purpose |
| --- | --- |
| `whychanged update <check\|enable\|disable\|status>` | Manage user-level update checks. |
| `whychanged init` | Initialize the current project. |
| `whychanged deinit` | Remove local project setup while preserving stored history. |
| `whychanged forget [--yes]` | Remove this project's setup and stored history. |
| `whychanged run -- <command> [args...]` | Run and record a command. |
| `whychanged status` | Check tracking and the latest run in this directory. |
| `whychanged diff` | Compare the latest failed run with an earlier successful run. |
| `whychanged compare <BEFORE_ID> <AFTER_ID>` | Compare two retained runs across projects or worktrees. |
| `whychanged tui` | Browse recorded history and manage tracked projects interactively (beta). |
| `whychanged timeline` | List recent runs across the current project. |
| `whychanged show <RUN_ID>` | Inspect a retained run and its snapshot. |
| `whychanged annotate <RUN_ID> "<NOTE>"` | Add or replace a local note on a retained run. |
| `whychanged doctor` | Check local storage, project setup, and relevant runtimes. |
| `whychanged enable` / `whychanged disable` | Set per-project automatic tracking. |
| `whychanged shell init <zsh-or-fish>` | Print interactive shell setup code. |

`diff` defaults to the latest earlier success for the same command and
working directory in the current project. To choose another retained
success, take its ID from `timeline` and pass it to `diff --baseline`.
A missing baseline is reported without an error exit.

Run `whychanged deinit` to remove the project's automatic tracking flag and
recognized `.whychanged` setup files (`project`, `automatic`, `commands`,
`snapshot.json`, and `runtime-probes.json`). Unknown files are left untouched.
The global project registration, recorded runs, and their snapshots remain
available. In a Git project, `.git` continues to identify the root, so explicit
`whychanged run` and history commands still work. A non-Git project becomes
uninitialized; `whychanged init` recreates its marker and reuses its existing
history. `deinit` is safe to repeat when setup files are already missing.

`whychanged forget` removes this project's recognized local setup, registration,
executions, and snapshots no longer referenced by an execution. It displays the
canonical project root and requires typing `forget`. Unattended use requires
`--yes` from the exact project root. With `--yes`, the command targets the
current directory and never searches its parents. Cancellation leaves local files and history unchanged. Other projects,
global preferences, and credential storage are preserved. Automatic tracking
stops until you enable it again. In-flight captures from before the deletion
cannot restore forgotten history. An explicit run in a Git project can start
new history.

If local cleanup fails, history deletion is rolled back and some local files
may already be gone. If the database commit fails after local cleanup, check
the history and retry from the same project root. Check that the displayed
root matches before confirming. SQLite cannot restore deleted files. Logical
deletion does not guarantee secure physical erasure from storage media.

To compare a run from one project or worktree with a run from another, use
`whychanged timeline` in each to find the run IDs, then run, for example,
`whychanged compare 12 35` from any directory. Both IDs must be retained
in the same local history database. The report shows the recorded project
root and project-relative working directory for each run. An unavailable
ID is reported as a CLI error.

`status`, `diff`, `compare`, `timeline`, `show`, and `doctor` support `--json`.
When snapshots match, the automatic failure report, `diff`, and `compare`
say “No recorded changes were found between these runs. Untracked inputs or
external factors may still have changed.”

The JSON for `diff` and `compare` includes a `comparison` object.
Its `outcome` is `no_recorded_changes` or `recorded_changes`, and its
`input_coverage` is `recorded_inputs_only`. For `diff`, `comparison` is
`null` when no comparison was performed, such as when a failed run has no
successful baseline. The existing run, change, and Git coverage fields
are available alongside this summary.

To reproduce a failure caused by a file outside the project, run
`sh tests/no-recorded-changes.sh "$PWD/target/debug/whychanged"` after building.
The fixture requires Python 3.
`timeline` also supports filters such as
`--command cargo --result failure --changed` and inclusive UTC date bounds
with `--since` and `--until`. It defaults to 20 entries and caps the limit
at 100. Filtered JSON contains `filters` and `items`. Unfiltered JSON is
an array.

Use a run ID from `timeline` to attach a note, for example
`whychanged annotate 42 "Upgraded the database dependency"`. Repeat the
command with new text to edit it, or run `whychanged annotate 42 --remove`
to clear it. Notes are stored in the local database for as long as the run
is retained. They appear in `timeline` and `show`, including their JSON output.

The wrapper returns `128 + signal` for a child killed by a signal on Unix
and 127 when the child cannot be started. CLI or setup errors use 2.
Standalone `doctor` returns 1 when local storage is unavailable.

## Contributing and support

See [CONTRIBUTING.md](CONTRIBUTING.md) for setup. Build with
`cargo build --locked` and run the routine CI checks with:

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

- Report bugs or suggest features through the
  [issue forms](https://github.com/TigerWorksOSS/whychanged/issues/new/choose).
- Browse [open issues](https://github.com/TigerWorksOSS/whychanged/issues)
  and check the [good first issue label](https://github.com/TigerWorksOSS/whychanged/labels/good%20first%20issue)
  for work maintainers have marked as suitable for newcomers.
- Ask usage questions in [GitHub Discussions Q&A](https://github.com/TigerWorksOSS/whychanged/discussions/categories/q-a)
  and share broader ideas or feedback in [Talks](https://github.com/TigerWorksOSS/whychanged/discussions/categories/talks).
- Read the [Code of Conduct](CODE_OF_CONDUCT.md) before participating.
- See [support guidance](SUPPORT.md) for what to include in a report and
  [SECURITY.md](SECURITY.md) for private vulnerability reporting.
- Follow [releases](https://github.com/TigerWorksOSS/whychanged/releases)
  and the [changelog](CHANGELOG.md) for updates.

WhyChanged is available under the [MIT License](LICENSE). If it helps you
debug a tricky local failure, consider starring the repository.
