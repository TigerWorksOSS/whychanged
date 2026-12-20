# Local performance measurements

Measurements were taken on a native macOS ARM64 host, with `rustc 1.100.1` and `cargo 1.100.1`, using the optimized release build (`lto = "thin"`, one codegen unit, stripped). The process samples ran in a warmed local session; these are observations from one machine, not CI timings or cross-platform claims.

| Operation | Samples | Median | P95 |
| --- | ---: | ---: | ---: |
| Process startup (`--version`) | 30 | 3.37 ms | 4.56 ms |
| Warm SQLite open | 30 | 217 µs | 351 µs |
| Snapshot capture | 12 | 50.81 ms | 62.50 ms |
| SQLite write + latest lookup | 40 | 124 µs | 159 µs |
| Snapshot comparison | 12 | 2.10 µs | 2.48 µs |
| Tracked no-op command (`true`) | 12 | 53.00 ms | 55.94 ms |
| Direct no-op child (`true`) | 12 | 1.71 ms | 1.98 ms |
| `diff --json` including startup and storage | 12 | 4.09 ms | 4.28 ms |

The first SQLite open, including key and schema creation, was 16.57 ms in one observation. The optimized executable was 2,735,024 bytes. The snapshot measurement used this Cargo/Git project and includes bounded runtime probes, Git status collection, file checks, and environment fingerprinting. It did not probe Node.js, Python, Go, or Java. Comparison timing averages 20,000 direct comparisons per sample. The tracked-command result includes WhyChanged startup, snapshot collection, SQLite access, and the child launch; the direct child figure is a separate baseline sample, so their difference is indicative only. Repeated local runs varied, especially for subprocess-heavy operations, so these figures are a point-in-time baseline rather than a performance guarantee.

Reproduce measurements from the repository root:

```sh
cargo build --locked --release
cargo run --locked --release --example local_measure
```

The example uses a temporary database and removes it on exit. It does not modify project files or the default WhyChanged data directory. Results vary with runtime tools selected by the project, filesystem state, OS scheduling, and warm or cold caches. CI has not run yet, so no CI duration is reported.
