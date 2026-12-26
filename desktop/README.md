# WhyChanged Desktop

A local viewer for WhyChanged CLI history on macOS, Windows and Linux. The CLI remains independently installable. Desktop builds have their own Cargo and npm lockfiles.

## Start locally

Install a current stable Rust toolchain, Node 24.15 or later in the 24.x line, and the [Tauri 2 prerequisites](https://v2.tauri.app/start/prerequisites/) for your OS. From this directory run:

```sh
npm ci
npm run tauri dev
```

For a packaged build, run `npm run tauri build -- --bundles app -- --locked` on macOS. Substitute `nsis` on Windows or `deb` on Debian or Ubuntu. Local builds are for testing and review. No signing or publishing credentials are required.

Open the project menu to select a project already registered by the CLI. Refresh after recording commands. The dashboard shortcut opens the most recent failure with an earlier successful match in the displayed history. History searches executable labels and run IDs. Select a command or duration bar for recorded diagnostics. Use Timeline to compare neighbors or Compare to pick two runs within the selected project.

## Data boundaries

The app resolves the CLI data directory, including `WHICHANGED_DATA_DIR` inherited at startup. Settings shows the database path. Launch the executable from a terminal with that variable set to inspect a different CLI history. The only saved UI preference is the theme.

The reader accepts schema 5 and never initializes or migrates storage. It queries SQLite in read-only mode and compares stored snapshots using the CLI library. It does not request the fingerprint key, invoke runtime probes, execute commands, check for updates or send data to a server. Development mode uses a local Vite server. Packaged assets are embedded.

Only variable names and change indicators reach the UI. Paths, executable labels, Git metadata, diagnostic results and runtime versions can still be sensitive. Check screenshots before sharing. A change in a tracked file does not identify the packages or lines that changed. Unrecorded inputs and omitted probes cannot be reconstructed.

To bound resource use the viewer loads up to 10,000 recent run summaries per selected project, shows lists in groups of 50 and reads at most two snapshots on demand (16 MiB per payload). The CLI default retention is 1,000 runs per project. Manual comparisons can cross command identities and directories. The automatic baseline matches both using the stored keys.

## Verification

```sh
npm test
npm run build
cd src-tauri
cargo fmt -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

For a manual smoke test, use an isolated CLI data directory and disposable project. Check an empty history, record a passing and failing run of the same command with a changed tracked input, and refresh. Compare the two IDs with the CLI's JSON comparison. Check keyboard navigation, theme switching, resizing, and recovery after an unavailable database. Never use real private history for screenshots.
