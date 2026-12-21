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
const MAX_PROBE_OUTPUT_BYTES: usize = 4 * 1024 * 1024;
const MAX_GIT_CONTENT_BYTES: u64 = 64 * 1024 * 1024;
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
    if crate::project::has_git_metadata(root) {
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
        .stderr(if disable_git_optional_locks {
            Stdio::null()
        } else {
            Stdio::piped()
        });
    if disable_git_optional_locks {
        command.env("GIT_OPTIONAL_LOCKS", "0");
    }
    let mut child = command.spawn().ok()?;
    let started = Instant::now();
    let Some(stdout) = child.stdout.take() else {
        stop_probe(&mut child);
        return None;
    };
    let stderr = child.stderr.take();
    let (sender, receiver) = std::sync::mpsc::channel();
    let stdout_sender = sender.clone();
    if thread::Builder::new()
        .name("whychanged-probe-stdout".into())
        .spawn(move || {
            let _ = stdout_sender.send((true, read_probe_output(stdout)));
        })
        .is_err()
    {
        stop_probe(&mut child);
        return None;
    }
    let mut readers_remaining = 1;
    if let Some(stderr) = stderr {
        let stderr_sender = sender.clone();
        if thread::Builder::new()
            .name("whychanged-probe-stderr".into())
            .spawn(move || {
                let _ = stderr_sender.send((false, read_probe_output(stderr)));
            })
            .is_err()
        {
            stop_probe(&mut child);
            return None;
        }
        readers_remaining += 1;
    }
    drop(sender);
    let mut stdout_output = None;
    let mut stderr_output = None;
    let mut overflow = false;
    let mut read_error = false;
    let mut status = None;
    loop {
        while let Ok((is_stdout, result)) = receiver.try_recv() {
            readers_remaining -= 1;
            match result {
                Ok((bytes, exceeded_limit)) => {
                    overflow |= exceeded_limit;
                    if is_stdout {
                        stdout_output = Some(bytes);
                    } else {
                        stderr_output = Some(bytes);
                    }
                }
                Err(_) => read_error = true,
            }
        }
        if status.is_none() {
            match child.try_wait() {
                Ok(Some(child_status)) => status = Some(child_status),
                Ok(None) => {}
                Err(_) => {
                    stop_probe(&mut child);
                    return None;
                }
            }
        }
        if status.is_some() && readers_remaining == 0 {
            break;
        }
        if started.elapsed() >= timeout {
            stop_probe(&mut child);
            return None;
        }
        thread::sleep(Duration::from_millis(2));
    }
    if !status?.success() || overflow || read_error {
        return None;
    }
    let mut combined = stdout_output?;
    if let Some(stderr) = stderr_output {
        combined.extend(stderr);
    }
    Some(combined)
}

fn read_probe_output(mut reader: impl Read) -> std::io::Result<(Vec<u8>, bool)> {
    let mut output = Vec::with_capacity(8192);
    let mut buffer = [0u8; 8192];
    let mut exceeded_limit = false;
    loop {
        let count = reader.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        let remaining = MAX_PROBE_OUTPUT_BYTES.saturating_sub(output.len());
        let retained = count.min(remaining);
        output.extend_from_slice(&buffer[..retained]);
        exceeded_limit |= retained < count;
    }
    Ok((output, exceeded_limit))
}

fn stop_probe(child: &mut std::process::Child) {
    let _ = child.kill();
    let _ = child.wait();
}

fn open_without_following_symlink(path: &Path) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    options.open(path)
}

fn git_state(root: &Path, key: &[u8; 32]) -> Option<GitState> {
    if !crate::project::has_git_metadata(root) {
        return None;
    }
    let git = find_executable("git")?;
    let config_keys = run_bounded(
        &git,
        &[
            "-C",
            root.to_str()?,
            "config",
            "--null",
            "--name-only",
            "--list",
        ],
        PROBE_TIMEOUT,
    )?;
    git_state_with_config(root, key, &git, &config_keys)
}

fn git_state_with_config(
    root: &Path,
    key: &[u8; 32],
    git: &Path,
    config_keys: &[u8],
) -> Option<GitState> {
    if has_configured_filter_commands(config_keys) {
        return None;
    }
    let status = run_git_bounded(
        git,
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
            "--ignore-submodules=all",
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
    // Hash tracked dirty file contents as well as status metadata. Porcelain
    // can stay identical across edits to a file that was already modified.
    // --no-ext-diff and the filter config check above avoid invoking user code.
    let mut aggregate_read = 0u64;
    if !working_tree.is_empty() {
        let paths = run_git_bounded(
            git,
            &[
                "-c",
                "core.fsmonitor=false",
                "-c",
                "core.untrackedCache=false",
                "-C",
                root.to_str()?,
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--name-only",
                "-z",
                "--ignore-submodules=all",
                "--",
            ],
            PROBE_TIMEOUT,
        )?;
        for path in paths
            .split(|byte| *byte == 0)
            .filter(|path| !path.is_empty())
        {
            hasher.update(path);
            hasher.update(&[0]);
            #[cfg(unix)]
            let relative = {
                use std::os::unix::ffi::OsStrExt;
                std::ffi::OsStr::from_bytes(path)
            };
            #[cfg(not(unix))]
            let decoded = String::from_utf8_lossy(path);
            #[cfg(not(unix))]
            let relative = std::ffi::OsStr::new(decoded.as_ref());
            let file_path = root.join(relative);
            if file_path.strip_prefix(root).is_err()
                || file_path
                    .components()
                    .any(|c| c == std::path::Component::ParentDir)
            {
                hasher.update(b"invalid-path");
                continue;
            }
            let mut parent = root.to_path_buf();
            let mut unsafe_parent = false;
            if let Some(components) = file_path.strip_prefix(root).ok().and_then(Path::parent) {
                for component in components.components() {
                    parent.push(component);
                    if fs::symlink_metadata(&parent)
                        .map(|m| m.file_type().is_symlink())
                        .unwrap_or(true)
                    {
                        unsafe_parent = true;
                        break;
                    }
                }
            }
            if unsafe_parent {
                hasher.update(b"unsafe-parent");
                continue;
            }
            let Ok(metadata) = fs::symlink_metadata(&file_path) else {
                hasher.update(b"unavailable");
                continue;
            };
            if !metadata.file_type().is_file() {
                hasher.update(b"unreadable-or-large");
                continue;
            }
            let Ok(file) = open_without_following_symlink(&file_path) else {
                hasher.update(b"unavailable");
                continue;
            };
            let Ok(opened_metadata) = file.metadata() else {
                hasher.update(b"unavailable");
                continue;
            };
            if !opened_metadata.file_type().is_file() {
                hasher.update(b"unreadable-or-large");
                continue;
            }
            let mut file = file;
            let mut buffer = [0u8; 64 * 1024];
            let mut total = 0u64;
            let read_limit = MAX_PROBE_OUTPUT_BYTES as u64 * 1024;
            let remaining_aggregate = MAX_GIT_CONTENT_BYTES.saturating_sub(aggregate_read);
            if remaining_aggregate == 0 {
                hasher.update(b"aggregate-content-incomplete");
                break;
            }
            loop {
                let Ok(count) = file.read(&mut buffer) else {
                    hasher.update(b"unavailable");
                    break;
                };
                if count == 0 {
                    break;
                }
                let new_total = total.saturating_add(count as u64);
                if new_total > read_limit || new_total > remaining_aggregate {
                    let retained =
                        read_limit.min(remaining_aggregate).saturating_sub(total) as usize;
                    hasher.update(&buffer[..retained]);
                    total = new_total;
                    hasher.update(b"incomplete-content");
                    hasher.update(&metadata.len().to_le_bytes());
                    if let Ok(modified) = metadata.modified() {
                        if let Ok(since_epoch) = modified.duration_since(UNIX_EPOCH) {
                            hasher.update(&since_epoch.as_secs().to_le_bytes());
                            hasher.update(&since_epoch.subsec_nanos().to_le_bytes());
                        }
                    }
                    break;
                }
                total = new_total;
                aggregate_read = aggregate_read.saturating_add(count as u64);
                hasher.update(&buffer[..count]);
            }
            if total == 0 && metadata.len() != 0 {
                hasher.update(b"unavailable");
            }
        }
    }
    Some(GitState {
        commit,
        branch,
        clean: working_tree.is_empty(),
        working_tree_fingerprint: hasher.finalize().to_hex().to_string(),
    })
}

fn has_configured_filter_commands(config_keys: &[u8]) -> bool {
    config_keys.split(|byte| *byte == 0).any(|key| {
        let prefix = b"filter.";
        if key.len() <= prefix.len() || !key[..prefix.len()].eq_ignore_ascii_case(prefix) {
            return false;
        }
        [b".clean".as_slice(), b".smudge", b".process"]
            .iter()
            .any(|suffix| {
                key.len() > prefix.len() + suffix.len()
                    && key[key.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project;

    fn config_keys(git: &Path, root: &Path, global_config: &Path) -> Vec<u8> {
        let output = Command::new(git)
            .args([
                "-C",
                root.to_str().unwrap(),
                "config",
                "--null",
                "--name-only",
                "--list",
            ])
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", global_config)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        output.stdout
    }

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
    fn git_probe_does_not_treat_stderr_warnings_as_working_tree_changes() {
        let output = run_git_bounded(
            Path::new("/bin/sh"),
            &[
                "-c",
                "printf '# branch.oid abc\\n# branch.head main\\n'; printf 'warning on stderr\\n' >&2",
            ],
            Duration::from_secs(5),
        )
        .unwrap();
        assert_eq!(
            String::from_utf8(output).unwrap(),
            "# branch.oid abc\n# branch.head main\n"
        );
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

    #[cfg(unix)]
    #[test]
    fn probe_drains_output_larger_than_a_pipe_buffer() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("verbose-runtime");
        fs::write(
            &program,
            "#!/bin/sh\ni=0\nwhile [ \"$i\" -lt 12000 ]; do printf '12345678901234567890123456789012\\n'; i=$((i+1)); done\n",
        )
        .unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();

        let output = run_bounded(&program, &[], Duration::from_secs(2)).unwrap();
        assert!(output.len() > 64 * 1024);
    }

    #[cfg(unix)]
    #[test]
    fn probe_timeout_includes_descendants_holding_output_pipes() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("runtime-with-background-child");
        fs::write(&program, "#!/bin/sh\nsleep 1 &\nexit 0\n").unwrap();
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

        let git_program = find_executable("git").unwrap();
        let config_keys = config_keys(&git_program, &root, &global_config);
        let clean = git_state_with_config(&root, &[5u8; 32], &git_program, &config_keys).unwrap();
        assert!(clean.commit.is_some());
        assert!(clean.branch.is_some());
        assert!(clean.clean);

        std::fs::write(root.join("tracked.txt"), "after\n").unwrap();
        let index_path = root.join(".git/index");
        let index_modified = std::fs::metadata(&index_path).unwrap().modified().unwrap();
        let dirty = git_state_with_config(&root, &[5u8; 32], &git_program, &config_keys).unwrap();
        assert!(!dirty.clean);
        assert_eq!(
            std::fs::metadata(index_path).unwrap().modified().unwrap(),
            index_modified
        );
        assert_ne!(
            clean.working_tree_fingerprint,
            dirty.working_tree_fingerprint
        );
        std::fs::write(root.join("tracked.txt"), "after again\n").unwrap();
        let dirtier = git_state_with_config(&root, &[5u8; 32], &git_program, &config_keys).unwrap();
        assert_ne!(
            dirty.working_tree_fingerprint,
            dirtier.working_tree_fingerprint
        );
        std::fs::remove_file(root.join("tracked.txt")).unwrap();
        let deleted = git_state_with_config(&root, &[5u8; 32], &git_program, &config_keys)
            .expect("a deleted tracked file must retain Git state");
        assert!(!deleted.clean);
        assert_ne!(
            dirtier.working_tree_fingerprint,
            deleted.working_tree_fingerprint
        );
    }

    #[cfg(unix)]
    #[test]
    fn unborn_head_and_head_named_file_keep_git_state() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        let global = dir.path().join("global");
        fs::create_dir(&root).unwrap();
        fs::write(&global, "").unwrap();
        Command::new("git")
            .args(["-C", root.to_str().unwrap(), "init", "-q"])
            .status()
            .unwrap();
        fs::write(root.join("HEAD"), "dirty contents\n").unwrap();
        let git = find_executable("git").unwrap();
        let keys = config_keys(&git, &root, &global);
        let state = git_state_with_config(&root, &[8; 32], &git, &keys).unwrap();
        assert!(state.commit.is_none());
        assert!(!state.clean);
    }

    #[cfg(unix)]
    #[test]
    fn oversized_tracked_file_changes_fingerprint_on_second_edit() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        fs::create_dir(&root).unwrap();
        let global = dir.path().join("global");
        fs::write(&global, "").unwrap();
        let git = find_executable("git").unwrap();
        let run = |args: &[&str]| {
            assert!(
                Command::new(&git)
                    .args(["-C", root.to_str().unwrap()])
                    .args(args)
                    .env("GIT_CONFIG_NOSYSTEM", "1")
                    .env("GIT_CONFIG_GLOBAL", &global)
                    .status()
                    .unwrap()
                    .success()
            );
        };
        run(&["init", "-q"]);
        run(&["config", "user.name", "test"]);
        run(&["config", "user.email", "test@example.invalid"]);
        fs::write(
            root.join("big.bin"),
            vec![b'a'; (MAX_CONFIG_BYTES + 8) as usize],
        )
        .unwrap();
        run(&["add", "big.bin"]);
        run(&["-c", "commit.gpgsign=false", "commit", "-qm", "base"]);
        let keys = config_keys(&git, &root, &global);
        fs::write(
            root.join("big.bin"),
            vec![b'b'; (MAX_CONFIG_BYTES + 8) as usize],
        )
        .unwrap();
        let first = git_state_with_config(&root, &[9; 32], &git, &keys).unwrap();
        fs::write(
            root.join("big.bin"),
            vec![b'c'; (MAX_CONFIG_BYTES + 8) as usize],
        )
        .unwrap();
        let second = git_state_with_config(&root, &[9; 32], &git, &keys).unwrap();
        assert_ne!(
            first.working_tree_fingerprint,
            second.working_tree_fingerprint
        );
    }

    #[cfg(unix)]
    #[test]
    fn git_status_is_skipped_when_configured_filters_could_execute_shell_commands() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        let template = dir.path().join("template");
        let global_config = dir.path().join("global-config");
        std::fs::create_dir(&root).unwrap();
        let marker = root.join("filter-ran");
        std::fs::create_dir(&template).unwrap();
        std::fs::write(&global_config, "").unwrap();
        std::fs::write(root.join(".gitattributes"), "*.txt filter=whytest\n").unwrap();
        std::fs::write(root.join("tracked.txt"), "before\n").unwrap();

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
        git(&[
            "config",
            "filter.whytest.clean",
            "echo hit >> filter-ran; cat",
        ]);
        git(&["config", "filter.whytest.smudge", "cat"]);
        git(&["add", ".gitattributes", "tracked.txt"]);
        git(&["-c", "commit.gpgsign=false", "commit", "-qm", "fixture"]);
        std::fs::remove_file(&marker).unwrap();
        std::fs::write(root.join("tracked.txt"), "after!\n").unwrap();

        let git_program = find_executable("git").unwrap();
        let config_keys = config_keys(&git_program, &root, &global_config);
        let state = git_state_with_config(&root, &[6u8; 32], &git_program, &config_keys);
        assert!(state.is_none());
        assert!(!marker.exists());
    }
}
