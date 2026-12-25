# Local performance measurements

Measurements were taken on a native macOS ARM64 host, with `rustc 1.100.1` and `cargo 1.100.1`, using the optimized release build (`lto = "thin"`, one codegen unit, stripped). The process samples ran in a warmed local session; these are observations from one machine, not CI timings or cross-platform claims.

| Operation | Samples | Median | P95 |
| --- | ---: | ---: | ---: |
| Process startup (`--version`) | 30 | 2.23 ms | 5.12 ms |
| Warm SQLite open | 30 | 168 µs | 186 µs |
| Snapshot capture | 12 | 36.13 ms | 36.90 ms |
| SQLite write + latest lookup | 40 | 101 µs | 128 µs |
| Snapshot comparison | 12 | 1.74 µs | 1.76 µs |
| Tracked no-op command (`true`) | 12 | 42.59 ms | 67.03 ms |
| Direct no-op child (`true`) | 12 | 1.35 ms | 1.57 ms |
| `diff --json` including startup and storage | 12 | 2.75 ms | 2.96 ms |

The first SQLite open, including key and schema creation, was 7.93 ms in one observation. The optimized executable was 2,785,568 bytes. The snapshot measurement used this Cargo/Git project and includes runtime probes, Git config inspection, file checks, and environment fingerprinting. Git working-tree collection was skipped by the filter safety gate during this run. It did not probe Node.js, Python, Go, or Java. Comparison timing averages 20,000 direct comparisons per sample. The tracked-command result includes WhyChanged startup, snapshot collection, SQLite access, and the child launch; the direct child figure is a separate baseline sample, so their difference is indicative only. Repeated local runs varied, especially for subprocess-heavy operations, so these figures are a point-in-time baseline rather than a performance guarantee. Against the previously reported medians (3.37 ms startup, 50.81 ms capture, 53 ms tracked no-op, 2.10 µs comparison), the observed medians are lower. Snapshot collection was not like-for-like because the earlier run did not apply the Git filter safety gate, and subprocess measurements varied between runs.

Reproduce measurements from the repository root:

```sh
cargo build --locked --release
WHICHANGED_KEY_BACKEND=file cargo run --locked --release --example local_measure
```

The example uses a temporary database and removes it on exit. It does not modify project files or the default WhyChanged data directory. Results vary with runtime tools selected by the project, filesystem state, OS scheduling, and warm or cold caches. CI has not run yet, so no CI duration is reported.
# Automatic Zsh tracking measurement

Measured on macOS ARM64 with the local debug build, a temporary non-Git project, and isolated `WHICHANGED_DATA_DIR`. The tracked sample ran 25 begin/finalize pairs for `cargo test --no-run`; each pair launched the helper twice and captured the normal WhyChanged snapshot. Median was 16.25 ms and P95 was 17.42 ms. Twenty isolated `zsh -f -i` launches reading the emitted integration code measured median 6.12 ms and P95 6.78 ms.

Using 100 batches of 100 direct hook calls in isolated interactive Zsh sessions, the ignored `echo` fast path in an enabled project measured 0.00756 ms median / 0.00809 ms P95 per hook. An allowlisted `cargo` command in an uninitialized project measured 0.02142 ms / 0.02275 ms; the hook checked ancestor markers but launched no helper. These figures are in-process hook dispatch measurements and exclude command execution. The tracked begin/finalize samples use a debug helper build; all measurements are fixtures, not guarantees, and include neither representative application runtime nor release-build comparisons.

## Automatic Fish tracking measurement

Measured on macOS ARM64 with Fish 4.9.3, `rustc 1.100.1`, `cargo 1.100.1`, and the local debug build. The project was a temporary non-Git folder with an isolated `WHICHANGED_DATA_DIR`. Twenty-five `shell begin --fish` / `shell finish` pairs for `cargo test --no-run`, including normal snapshot collection and two helper launches, measured 16.63 ms median and 18.46 ms P95.

Using 100 batches of 100 direct calls to the installed preexec handler, Fish's built-in `time` measured an ignored `echo` fast path at 0.0803 ms median and 0.0893 ms P95 per call. This path returns before checking the project marker or starting a helper. Twenty paired `fish -i` launches measured 9.82 ms median / 11.00 ms P95 without integration and 13.15 ms / 14.63 ms with `whychanged shell init fish | source` in a temporary `config.fish`. The paired incremental startup cost was 3.40 ms median and 4.88 ms P95. These are point-in-time local observations, not guarantees; startup includes launching the CLI that emits the hook code, and the hook-call measurement excludes command execution.
