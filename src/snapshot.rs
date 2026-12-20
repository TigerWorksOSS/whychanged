use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

use crate::{privacy, project::Project};

const MAX_CONFIG_BYTES: u64 = 4 * 1024 * 1024;
const PROBE_TIMEOUT: Duration = Duration::from_millis(1200);
const CONFIG_FILES: &[&str] = &[
    "Cargo.toml",
    "Cargo.lock",
    "package.json",
    "package-lock.json",
    "pnpm-lock.yaml",
    "yarn.lock",
    "pyproject.toml",
    "uv.lock",
    "requirements.txt",
    "go.mod",
    "go.sum",
    "rust-toolchain.toml",
    "rust-toolchain",
    ".nvmrc",
    ".node-version",
    ".python-version",
    ".tool-versions",
    "pom.xml",
    "build.gradle",
    "build.gradle.kts",
    "gradle.lockfile",
];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Runtime {
    pub version: String,
    pub executable: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GitState {
    pub commit: Option<String>,
    pub branch: Option<String>,
    pub clean: bool,
    pub working_tree_fingerprint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SnapshotState {
    pub os: String,
    pub architecture: String,
    pub project_root: String,
    pub working_directory: String,
    pub runtimes: BTreeMap<String, Runtime>,
    pub environment: BTreeMap<String, String>,
    pub files: BTreeMap<String, String>,
    pub git: Option<GitState>,
}

pub fn capture(project: &Project, key: &[u8; 32]) -> SnapshotState {
    let files = file_fingerprints(&project.root, key);
    let relevant = relevant_runtimes(&project.root, &files);
    let environment = privacy::selected_env_fingerprints(key);
    let (runtimes, git) = std::thread::scope(|scope| {
        let runtime_probes = scope.spawn(|| probe_runtimes(&relevant));
        let git_probe = scope.spawn(|| git_state(&project.root, key));
        (
            runtime_probes.join().unwrap_or_default(),
            git_probe.join().ok().flatten(),
        )
    });
    SnapshotState {
        os: std::env::consts::OS.to_owned(),
        architecture: std::env::consts::ARCH.to_owned(),
        project_root: project.root.to_string_lossy().into_owned(),
        working_directory: project.relative_cwd.to_string_lossy().into_owned(),
        runtimes,
        environment,
        files,
        git,
    }
}

pub fn now_epoch_seconds() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

fn file_fingerprints(root: &Path, key: &[u8; 32]) -> BTreeMap<String, String> {
    let mut result = BTreeMap::new();
    for name in CONFIG_FILES {
        let path = root.join(name);
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !metadata.file_type().is_file() || metadata.len() > MAX_CONFIG_BYTES {
            continue;
        }
        let Ok(file) = open_without_following_symlink(&path) else {
            continue;
        };
        let mut bytes = Vec::with_capacity(metadata.len() as usize);
        if file
            .take(MAX_CONFIG_BYTES + 1)
            .read_to_end(&mut bytes)
            .is_err()
            || bytes.len() as u64 > MAX_CONFIG_BYTES
        {
            continue;
        }
        let mut hasher = blake3::Hasher::new_keyed(key);
        hasher.update(&bytes);
        result.insert((*name).to_owned(), hasher.finalize().to_hex().to_string());
    }
    result
}

fn relevant_runtimes(root: &Path, files: &BTreeMap<String, String>) -> Vec<&'static str> {
    let has = |names: &[&str]| names.iter().any(|name| files.contains_key(*name));
    let mut relevant = Vec::new();
    if root.join(".git").exists() {
        relevant.push("git");
    }
    if has(&["Cargo.toml", "rust-toolchain.toml", "rust-toolchain"]) {
        relevant.extend(["rustc", "cargo"]);
    }
    if has(&[
        "package.json",
        "package-lock.json",
        "pnpm-lock.yaml",
        "yarn.lock",
        ".nvmrc",
        ".node-version",
    ]) {
        relevant.extend(["node", "npm"]);
        if has(&["pnpm-lock.yaml"]) {
            relevant.push("pnpm");
        }
        if has(&["yarn.lock"]) {
            relevant.push("yarn");
        }
    }
    if has(&[
        "pyproject.toml",
        "uv.lock",
        "requirements.txt",
        ".python-version",
    ]) {
        relevant.extend(["python3", "python"]);
    }
    if has(&["go.mod", "go.sum"]) {
        relevant.push("go");
    }
    if has(&[
        "pom.xml",
        "build.gradle",
        "build.gradle.kts",
        "gradle.lockfile",
    ]) {
        relevant.push("java");
    }
    if let Some(configured) = std::env::var_os("WHICHANGED_RUNTIMES") {
        for name in configured.to_string_lossy().split(',').map(str::trim) {
            if let Some(known) = [
                "rustc", "cargo", "node", "npm", "pnpm", "yarn", "python", "python3", "git", "go",
                "java",
            ]
            .iter()
            .find(|known| **known == name)
            {
                relevant.push(*known);
            }
        }
    }
    relevant.sort_unstable();
    relevant.dedup();
    relevant
}

fn probe_runtimes(names: &[&str]) -> BTreeMap<String, Runtime> {
    let mut result = BTreeMap::new();
    for batch in names.chunks(4) {
        let probed = std::thread::scope(|scope| {
            batch
                .iter()
                .map(|name| {
                    let name = *name;
                    scope.spawn(move || probe_runtime(name))
                })
                .collect::<Vec<_>>()
                .into_iter()
                .filter_map(|handle| handle.join().ok().flatten())
                .collect::<Vec<_>>()
        });
        for (name, runtime) in probed {
            result.insert(name, runtime);
        }
    }
    result
}

fn probe_runtime(name: &str) -> Option<(String, Runtime)> {
    let path = find_executable(name)?;
    let output = run_bounded(&path, &["--version"], PROBE_TIMEOUT)?;
    let version = String::from_utf8_lossy(&output)
        .lines()
        .next()
        .unwrap_or_default()
        .trim()
        .to_owned();
    if version.is_empty() {
        None
    } else {
        Some((
            name.to_owned(),
            Runtime {
                version,
                executable: path.to_string_lossy().into_owned(),
            },
        ))
    }
}

fn find_executable(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    #[cfg(windows)]
    let suffixes: Vec<String> = std::env::var("PATHEXT")
        .unwrap_or_else(|_| ".EXE;.CMD;.BAT".into())
        .split(';')
        .map(str::to_owned)
        .collect();
    #[cfg(not(windows))]
    let suffixes = vec![String::new()];
    for directory in std::env::split_paths(&path) {
        for suffix in &suffixes {
            let candidate = directory.join(format!("{name}{suffix}"));
            if candidate.is_file() {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    if candidate.metadata().ok()?.permissions().mode() & 0o111 == 0 {
                        continue;
                    }
                }
                return Some(candidate);
            }
        }
    }
    None
}

fn run_bounded(program: &Path, args: &[&str], timeout: Duration) -> Option<Vec<u8>> {
    run_bounded_with_git_lock_mode(program, args, timeout, false)
}

fn run_git_bounded(program: &Path, args: &[&str], timeout: Duration) -> Option<Vec<u8>> {
    run_bounded_with_git_lock_mode(program, args, timeout, true)
}

fn run_bounded_with_git_lock_mode(
    program: &Path,
    args: &[&str],
    timeout: Duration,
    disable_git_optional_locks: bool,
) -> Option<Vec<u8>> {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if disable_git_optional_locks {
        command.env("GIT_OPTIONAL_LOCKS", "0");
    }
    let mut child = command.spawn().ok()?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if started.elapsed() < timeout => thread::sleep(Duration::from_millis(2)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let output = child.wait_with_output().ok()?;
    if !output.status.success() {
        return None;
    }
    let mut combined = output.stdout;
    combined.extend(output.stderr);
    Some(combined)
}

fn open_without_following_symlink(path: &Path) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    options.open(path)
}

fn git_state(root: &Path, key: &[u8; 32]) -> Option<GitState> {
    if !root.join(".git").exists() {
        return None;
    }
    let git = find_executable("git")?;
    let status = run_git_bounded(
        &git,
        &[
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.untrackedCache=false",
            "-C",
            root.to_str()?,
            "status",
            "--porcelain=v2",
            "--branch",
            "--untracked-files=normal",
        ],
        PROBE_TIMEOUT,
    )?;
    let output = String::from_utf8_lossy(&status);
    let commit = output
        .lines()
        .find_map(|line| line.strip_prefix("# branch.oid "))
        .filter(|value| *value != "(initial)")
        .map(str::to_owned);
    let branch = output
        .lines()
        .find_map(|line| line.strip_prefix("# branch.head "))
        .map(str::to_owned)
        .filter(|value| *value != "(unknown)");
    let working_tree = output
        .lines()
        .filter(|line| !line.starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n");
    let mut hasher = blake3::Hasher::new_keyed(key);
    hasher.update(working_tree.as_bytes());
    Some(GitState {
        commit,
        branch,
        clean: working_tree.is_empty(),
        working_tree_fingerprint: hasher.finalize().to_hex().to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project;

    #[test]
    fn only_targeted_regular_small_files_are_fingerprinted() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("Cargo.toml"), "[package]\nname='a'\n").unwrap();
        std::fs::write(dir.path().join(".env"), "TOKEN=not-to-read\n").unwrap();
        let link = dir.path().join("Cargo.lock");
        #[cfg(unix)]
        std::os::unix::fs::symlink(".env", &link).unwrap();
        let files = file_fingerprints(dir.path(), &[2u8; 32]);
        assert_eq!(
            files.keys().map(String::as_str).collect::<Vec<_>>(),
            ["Cargo.toml"]
        );
        assert!(!files.values().any(|value| value.contains("not-to-read")));
    }

    #[test]
    fn runtime_probes_are_selected_from_project_markers() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("package.json"), "{}").unwrap();
        let files = file_fingerprints(dir.path(), &[3u8; 32]);
        let names = relevant_runtimes(dir.path(), &files);
        assert!(names.contains(&"node"));
        assert!(names.contains(&"npm"));
        assert!(!names.contains(&"cargo"));
        assert!(!names.contains(&"git"));
    }

    #[test]
    fn missing_runtime_executable_is_skipped() {
        assert!(probe_runtimes(&["whychanged-test-runtime-missing"]).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn runtime_probe_timeout_kills_a_stuck_process() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("stuck-runtime");
        fs::write(&program, "#!/bin/sh\nwhile :; do :; done\n").unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        let started = Instant::now();
        assert!(run_bounded(&program, &[], Duration::from_millis(100)).is_none());
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn capture_includes_project_relative_directory() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("Cargo.toml"), "[package]\n").unwrap();
        std::fs::create_dir(dir.path().join("src")).unwrap();
        project::initialize(dir.path()).unwrap();
        let project = project::discover(&dir.path().join("src")).unwrap();
        let state = capture(&project, &[4u8; 32]);
        assert_eq!(state.working_directory, "src");
        assert!(state.files.contains_key("Cargo.toml"));
    }

    #[test]
    fn git_metadata_detects_commit_branch_and_working_tree_state() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("tracked.txt"), "before\n").unwrap();
        let template = dir.path().join("template");
        let global_config = dir.path().join("global-config");
        std::fs::create_dir(&template).unwrap();
        std::fs::write(&global_config, "").unwrap();
        let git = |args: &[&str]| {
            let output = Command::new("git")
                .args(["-C", root.to_str().unwrap()])
                .args(args)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", &global_config)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        let template_arg = format!("--template={}", template.display());
        git(&["init", "-q", &template_arg]);
        git(&["config", "user.name", "WhyChanged Test"]);
        git(&["config", "user.email", "whychanged-test@example.invalid"]);
        git(&["add", "tracked.txt"]);
        git(&["-c", "commit.gpgsign=false", "commit", "-qm", "fixture"]);

        let clean = git_state(&root, &[5u8; 32]).unwrap();
        assert!(clean.commit.is_some());
        assert!(clean.branch.is_some());
        assert!(clean.clean);

        std::fs::write(root.join("tracked.txt"), "after\n").unwrap();
        let index_path = root.join(".git/index");
        let index_modified = std::fs::metadata(&index_path).unwrap().modified().unwrap();
        let dirty = git_state(&root, &[5u8; 32]).unwrap();
        assert!(!dirty.clean);
        assert_eq!(
            std::fs::metadata(index_path).unwrap().modified().unwrap(),
            index_modified
        );
        assert_ne!(
            clean.working_tree_fingerprint,
            dirty.working_tree_fingerprint
        );
    }
}
