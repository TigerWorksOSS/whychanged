use std::{
    fs,
    process::Command,
    time::{Duration, Instant},
};

use whychanged::{
    comparison, privacy, project, snapshot,
    storage::{NewExecution, Storage},
};

fn main() {
    let bin = std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join(format!("whychanged{}", std::env::consts::EXE_SUFFIX));
    let root = std::env::current_dir().unwrap();
    let project = project::discover(&root).unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let data = scratch.path().join("data");
    fs::create_dir_all(&data).unwrap();

    report(
        "CLI startup (--version)",
        sample(30, || {
            let output = Command::new(&bin).arg("--version").output().unwrap();
            assert!(output.status.success());
        }),
    );

    let open_started = Instant::now();
    let mut storage = Storage::open(&data).unwrap();
    println!(
        "SQLite first open + migration: {:?}",
        open_started.elapsed()
    );
    let key = *storage.key();
    report(
        "SQLite open",
        sample(30, || {
            std::hint::black_box(Storage::open(&data).unwrap());
        }),
    );
    report(
        "snapshot capture",
        sample(12, || {
            std::hint::black_box(snapshot::capture(&project, &key));
        }),
    );

    let cwd_key = privacy::cwd_fingerprint(&key, &project.relative_cwd);
    let state = snapshot::capture(&project, &key);
    let now = snapshot::now_epoch_seconds();
    report(
        "SQLite write + latest lookup",
        sample(40, || {
            let command = format!("measure-{}", now + i64::from(std::process::id()));
            storage
                .save_execution(
                    &project,
                    NewExecution {
                        command_key: &command,
                        command_label: "measure",
                        cwd_key: &cwd_key,
                        state: &state,
                        duration_ms: 0,
                        exit_code: Some(0),
                        started_at: snapshot::now_epoch_seconds(),
                    },
                )
                .unwrap();
            std::hint::black_box(storage.latest(&project.id, Some(&cwd_key)).unwrap());
        }),
    );

    let mut changed = state.clone();
    changed
        .environment
        .insert("PATH".into(), "measurement-change".into());
    changed
        .files
        .insert("Cargo.lock".into(), "measurement-change".into());
    report(
        "snapshot comparison",
        sample(12, || {
            for _ in 0..20_000 {
                std::hint::black_box(comparison::compare(&state, &changed));
            }
        })
        .into_iter()
        .map(|elapsed| elapsed / 20_000)
        .collect(),
    );

    drop(storage);
    let env_data = data.clone();
    #[cfg(unix)]
    let (child, child_args): (&str, &[&str]) = ("true", &[]);
    #[cfg(windows)]
    let (child, child_args): (&str, &[&str]) = ("cmd", &["/C", "exit", "0"]);
    report(
        "tracked command (success)",
        sample(12, || {
            let status = Command::new(&bin)
                .args(["run", "--", child])
                .args(child_args)
                .current_dir(&root)
                .env("WHICHANGED_DATA_DIR", &env_data)
                .status()
                .unwrap();
            assert!(status.success());
        }),
    );
    report(
        "direct child command (success)",
        sample(12, || {
            assert!(
                Command::new(child)
                    .args(child_args)
                    .status()
                    .unwrap()
                    .success()
            );
        }),
    );

    #[cfg(unix)]
    {
        let script = scratch.path().join("tracked.sh");
        fs::write(&script, "#!/bin/sh\nexit 0\n").unwrap();
        let args = ["run", "--", "sh", script.to_str().unwrap()];
        let baseline = Command::new(&bin)
            .args(args)
            .current_dir(&root)
            .env("WHICHANGED_DATA_DIR", &data)
            .output()
            .unwrap();
        assert!(baseline.status.success());
        fs::write(&script, "#!/bin/sh\nexit 1\n").unwrap();
        let failed = Command::new(&bin)
            .args(args)
            .current_dir(&root)
            .env("WHICHANGED_DATA_DIR", &data)
            .output()
            .unwrap();
        assert_eq!(failed.status.code(), Some(1));
        report(
            "diff command (storage + compare)",
            sample(12, || {
                let output = Command::new(&bin)
                    .args(["diff", "--json"])
                    .current_dir(&root)
                    .env("WHICHANGED_DATA_DIR", &data)
                    .output()
                    .unwrap();
                assert!(output.status.success());
            }),
        );
    }

    println!(
        "release executable size: {} bytes",
        fs::metadata(&bin).unwrap().len()
    );
}

fn sample(count: usize, mut operation: impl FnMut()) -> Vec<Duration> {
    let mut values = Vec::with_capacity(count);
    for _ in 0..count {
        let start = Instant::now();
        operation();
        values.push(start.elapsed());
    }
    values
}

fn report(label: &str, mut values: Vec<Duration>) {
    values.sort_unstable();
    let median = values[values.len() / 2];
    let p95 = values[(values.len() - 1) * 95 / 100];
    println!(
        "{label}: median {median:?}, p95 {p95:?} ({} samples)",
        values.len()
    );
}
