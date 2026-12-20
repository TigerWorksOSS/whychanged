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
cargo run --locked --release --example local_measure
```

The example uses a temporary database and removes it on exit. It does not modify project files or the default WhyChanged data directory. Results vary with runtime tools selected by the project, filesystem state, OS scheduling, and warm or cold caches. CI has not run yet, so no CI duration is reported.
