use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

use crate::{privacy, project::Project};

const MAX_PATH_ENTRIES: usize = 32;
const MAX_PATH_DISPLAY_CHARS: usize = 256;
const MAX_INPUT_CONFIG_BYTES: u64 = 16 * 1024;
const MAX_ADDITIONAL_FILES: usize = 32;
const MAX_ADDITIONAL_ENVIRONMENT: usize = 64;
const MAX_CONFIG_BYTES: u64 = 4 * 1024 * 1024;
const MAX_PROBE_OUTPUT_BYTES: usize = 4 * 1024 * 1024;
const PROBE_TIMEOUT: Duration = Duration::from_millis(1200);
const DIAGNOSTIC_CONFIG: &str = ".whychanged/runtime-probes.json";
const MAX_DIAGNOSTIC_CONFIG_BYTES: u64 = 4096;
const CONFIG_FILES: &[&str] = &[
    DIAGNOSTIC_CONFIG,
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
    "Gemfile",
    "Gemfile.lock",
    ".ruby-version",
    "global.json",
    "Directory.Build.props",
    "Directory.Build.targets",
    "composer.json",
    "composer.lock",
    ".php-version",
];

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct SnapshotInputs {
    files: Vec<String>,
    environment: Vec<String>,
}

impl SnapshotInputs {
    fn load(root: &Path) -> Self {
        let Some(bytes) = read_project_file(
            root,
            Path::new(".whychanged/snapshot.json"),
            MAX_INPUT_CONFIG_BYTES,
        ) else {
            return Self::default();
        };
        let Ok(mut inputs) = serde_json::from_slice::<Self>(&bytes) else {
            return Self::default();
        };
        if inputs.files.len() > MAX_ADDITIONAL_FILES
            || inputs.environment.len() > MAX_ADDITIONAL_ENVIRONMENT
        {
            return Self::default();
        }
        inputs.files.retain(|name| is_snapshot_file_path(name));
        inputs.environment.retain(|name| {
            name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        });
        inputs
    }
}

fn is_snapshot_file_path(name: &str) -> bool {
    // Use portable paths without Windows stream names or normalized suffixes.
    !name.contains(['\\', ':'])
        && !name.chars().any(char::is_control)
        && name
            .split('/')
            .all(|part| !part.is_empty() && !part.ends_with(['.', ' ']))
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Runtime {
    pub version: String,
    pub executable: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executable_fingerprint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path_entry: Option<PathEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PathEntry {
    pub position: usize,
    pub directory: String,
    pub truncated: bool,
    pub lossy: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PathSnapshot {
    pub entries: Vec<PathEntry>,
    pub truncated: bool,
    // Match duplicates and non-UTF-8 entries using their original bytes.
    pub(crate) fingerprints: Vec<String>,
}

impl PathEntry {
    fn new(index: usize, directory: &Path) -> Self {
        let display = if directory.as_os_str().is_empty() {
            ".".into()
        } else {
            directory.to_string_lossy()
        };
        let (display, truncated) = path_display(&display);
        Self {
            position: index + 1,
            directory: display,
            truncated,
            lossy: directory.to_str().is_none(),
        }
    }
}

pub(crate) fn path_display(value: &str) -> (String, bool) {
    let mut chars = value.chars();
    let mut display: String = chars.by_ref().take(MAX_PATH_DISPLAY_CHARS).collect();
    let truncated = chars.next().is_some();
    if truncated {
        display.push('…');
    }
    (display, truncated)
}

fn capture_path(path: Option<&std::ffi::OsStr>, key: &[u8; 32]) -> PathSnapshot {
    let mut snapshot = PathSnapshot {
        entries: Vec::new(),
        fingerprints: Vec::new(),
        truncated: false,
    };
    if let Some(path) = path {
        for (index, directory) in std::env::split_paths(path).enumerate() {
            if index == MAX_PATH_ENTRIES {
                snapshot.truncated = true;
                break;
            }
            snapshot.fingerprints.push(privacy::fingerprint(
                key,
                directory.as_os_str().as_encoded_bytes(),
            ));
            snapshot.entries.push(PathEntry::new(index, &directory));
        }
    }
    snapshot
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DiagnosticProbe {
    PhpVersion,
    PhpModules,
    PhpIni,
}

impl DiagnosticProbe {
    pub fn name(self) -> &'static str {
        match self {
            Self::PhpVersion => "php-version",
            Self::PhpModules => "php-modules",
            Self::PhpIni => "php-ini",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum DiagnosticResult {
    Unavailable,
    Incomplete,
    Version {
        version: String,
    },
    Modules {
        php: BTreeSet<String>,
        zend: BTreeSet<String>,
    },
    Ini {
        loaded: bool,
        scan_directory: bool,
        scanned_files: usize,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DiagnosticConfig {
    probes: BTreeSet<DiagnosticProbe>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GitState {
    pub commit: Option<String>,
    pub branch: Option<String>,
    pub clean: bool,
    pub working_tree_fingerprint: String,
    #[serde(default)]
    pub working_tree_status_fingerprint: Option<String>,
    #[serde(default)]
    pub working_tree_content_fingerprints: BTreeMap<String, String>,
    #[serde(default)]
    pub working_tree_metadata_fingerprints: BTreeMap<String, String>,
    #[serde(default)]
    pub working_tree_content_complete: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SnapshotState {
    pub os: String,
    pub architecture: String,
    pub project_root: String,
    pub working_directory: String,
    pub runtimes: BTreeMap<String, Runtime>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub runtime_diagnostics: BTreeMap<DiagnosticProbe, DiagnosticResult>,
    pub environment: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathSnapshot>,
    pub files: BTreeMap<String, String>,
    pub git: Option<GitState>,
}

#[cfg(unix)]
#[derive(Clone, Copy)]
struct ProbeChildSignalMask(libc::sigset_t);

#[cfg(not(unix))]
#[derive(Clone, Copy)]
struct ProbeChildSignalMask;

pub fn capture(project: &Project, key: &[u8; 32]) -> SnapshotState {
    capture_with_child_signal_mask(project, key, None)
}

#[cfg(unix)]
pub fn capture_with_probe_signal_mask(
    project: &Project,
    key: &[u8; 32],
    child_signal_mask: libc::sigset_t,
) -> SnapshotState {
    capture_with_child_signal_mask(project, key, Some(ProbeChildSignalMask(child_signal_mask)))
}

fn capture_with_child_signal_mask(
    project: &Project,
    key: &[u8; 32],
    child_signal_mask: Option<ProbeChildSignalMask>,
) -> SnapshotState {
    let inputs = SnapshotInputs::load(&project.root);
    let files = file_fingerprints(&project.root, key, &inputs.files);
    let has_git = crate::project::has_git_metadata(&project.root);
    let relevant = relevant_runtimes_with_git(has_git, &files);
    let environment = privacy::selected_env_fingerprints_with_inputs(key, &inputs.environment);
    let path = capture_path(std::env::var_os("PATH").as_deref(), key);
    let configured = if files.contains_key(DIAGNOSTIC_CONFIG) {
        configured_diagnostics(&project.root)
    } else {
        BTreeSet::new()
    };
    let (runtimes, runtime_diagnostics, git) = thread::scope(|scope| {
        let runtime_mask = child_signal_mask;
        let git_mask = child_signal_mask;
        let runtime_probes =
            scope.spawn(move || probe_runtimes_with_mask(&relevant, key, runtime_mask));
        let diagnostics = (!configured.is_empty()).then(|| {
            scope.spawn(move || {
                thread::scope(|scope| {
                    configured
                        .into_iter()
                        .map(|probe| {
                            (
                                probe,
                                scope.spawn(move || probe_diagnostic(probe, runtime_mask)),
                            )
                        })
                        .collect::<Vec<_>>()
                        .into_iter()
                        .map(|(probe, handle)| {
                            (probe, handle.join().unwrap_or(DiagnosticResult::Incomplete))
                        })
                        .collect()
                })
            })
        });
        let root = project.root.as_path();
        let git_probe =
            has_git.then(|| scope.spawn(move || git_state_with_mask(root, key, git_mask)));
        (
            runtime_probes.join().unwrap_or_default(),
            diagnostics
                .and_then(|handle| handle.join().ok())
                .unwrap_or_default(),
            git_probe.and_then(|handle| handle.join().ok().flatten()),
        )
    });
    SnapshotState {
        os: std::env::consts::OS.to_owned(),
        architecture: std::env::consts::ARCH.to_owned(),
        project_root: project.root.to_string_lossy().into_owned(),
        working_directory: project.relative_cwd.to_string_lossy().into_owned(),
        runtimes,
        runtime_diagnostics,
        environment,
        path: Some(path),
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

fn read_project_file(root: &Path, relative: &Path, limit: u64) -> Option<Vec<u8>> {
    let file = open_project_file_without_following_symlinks(root, relative).ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > limit {
        return None;
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take(limit + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= limit).then_some(bytes)
}

fn fingerprint_open_file(mut file: File, key: &[u8; 32], limit: u64) -> Option<String> {
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > limit {
        return None;
    }
    let mut hasher = blake3::Hasher::new_keyed(key);
    let mut buffer = [0u8; 16 * 1024];
    let mut total = 0u64;
    loop {
        let read = match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return None,
        };
        total = total.saturating_add(read as u64);
        if total > limit {
            return None;
        }
        hasher.update(&buffer[..read]);
    }
    Some(hasher.finalize().to_hex().to_string())
}

fn file_fingerprints(
    root: &Path,
    key: &[u8; 32],
    additional: &[String],
) -> BTreeMap<String, String> {
    let mut result = BTreeMap::new();
    #[cfg(unix)]
    let Ok(root_dir) = open_root_dir(root) else {
        return result;
    };
    #[cfg(windows)]
    let mut directory_names = BTreeMap::new();

    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut fingerprint_one = |name: &str| -> Option<String> {
        let limit = if name == DIAGNOSTIC_CONFIG {
            MAX_DIAGNOSTIC_CONFIG_BYTES
        } else {
            MAX_CONFIG_BYTES
        };
        #[cfg(unix)]
        let file = open_relative_without_following_symlinks(&root_dir, Path::new(name)).ok()?;
        #[cfg(windows)]
        let file = open_windows_project_file(
            root,
            Path::new(name),
            &mut directory_names,
            Instant::now() + PROBE_TIMEOUT,
        )
        .ok()?;
        fingerprint_open_file(file, key, limit)
    };

    for &name in CONFIG_FILES {
        if let Some(digest) = fingerprint_one(name) {
            result.insert(name.to_owned(), digest);
        }
    }
    for name in additional {
        if CONFIG_FILES.contains(&name.as_str()) || result.contains_key(name.as_str()) {
            continue;
        }
        if let Some(digest) = fingerprint_one(name) {
            result.insert(name.clone(), digest);
        }
    }
    result
}

#[cfg(test)]
fn relevant_runtimes(root: &Path, files: &BTreeMap<String, String>) -> Vec<&'static str> {
    relevant_runtimes_with_git(crate::project::has_git_metadata(root), files)
}

fn relevant_runtimes_with_git(
    has_git: bool,
    files: &BTreeMap<String, String>,
) -> Vec<&'static str> {
    let has = |names: &[&str]| names.iter().any(|name| files.contains_key(*name));
    let mut relevant = Vec::new();
    if has_git {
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
    if has(&["Gemfile", "Gemfile.lock", ".ruby-version"]) {
        relevant.extend(["ruby", "bundle"]);
    }
    if has(&[
        "global.json",
        "Directory.Build.props",
        "Directory.Build.targets",
    ]) {
        relevant.push("dotnet");
    }
    if has(&["composer.json", "composer.lock", ".php-version"]) {
        relevant.extend(["php", "composer"]);
    }
    if let Some(configured) = std::env::var_os("WHICHANGED_RUNTIMES") {
        for name in configured.to_string_lossy().split(',').map(str::trim) {
            if let Some(known) = [
                "rustc", "cargo", "node", "npm", "pnpm", "yarn", "python", "python3", "git", "go",
                "java", "ruby", "bundle", "dotnet", "php", "composer",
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

#[cfg(test)]
fn probe_runtimes(names: &[&str]) -> BTreeMap<String, Runtime> {
    probe_runtimes_with_mask(names, &[0; 32], None)
}

fn probe_runtimes_with_mask(
    names: &[&str],
    key: &[u8; 32],
    child_signal_mask: Option<ProbeChildSignalMask>,
) -> BTreeMap<String, Runtime> {
    let mut result = BTreeMap::new();
    for batch in names.chunks(4) {
        let probed = std::thread::scope(|scope| {
            batch
                .iter()
                .map(|name| {
                    let name = *name;
                    let child_mask = child_signal_mask;
                    scope.spawn(move || probe_runtime_with_mask(name, key, child_mask))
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

fn probe_runtime_with_mask(
    name: &str,
    key: &[u8; 32],
    child_signal_mask: Option<ProbeChildSignalMask>,
) -> Option<(String, Runtime)> {
    let (path, index, directory) = resolve_executable(name, false)?;
    let version_args = if name == "go" {
        &["version"][..]
    } else {
        &["--version"][..]
    };
    let output = run_bounded_with_mask(&path, version_args, PROBE_TIMEOUT, child_signal_mask)?;
    let path = std::path::absolute(path).ok()?;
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
                executable_fingerprint: Some(privacy::fingerprint(
                    key,
                    path.as_os_str().as_encoded_bytes(),
                )),
                path_entry: Some(PathEntry::new(index, &directory)),
            },
        ))
    }
}

fn configured_diagnostics(root: &Path) -> BTreeSet<DiagnosticProbe> {
    read_project_file(
        root,
        Path::new(DIAGNOSTIC_CONFIG),
        MAX_DIAGNOSTIC_CONFIG_BYTES,
    )
    .and_then(|bytes| serde_json::from_slice::<DiagnosticConfig>(&bytes).ok())
    .map(|config| config.probes)
    .unwrap_or_default()
}

fn probe_diagnostic(
    probe: DiagnosticProbe,
    mask: Option<ProbeChildSignalMask>,
) -> DiagnosticResult {
    let Some(path) = find_executable_with_policy("php", true) else {
        return DiagnosticResult::Unavailable;
    };
    let arg = match probe {
        DiagnosticProbe::PhpVersion => "--version",
        DiagnosticProbe::PhpModules => "-m",
        DiagnosticProbe::PhpIni => "--ini",
    };
    run_probe_output(&path, &[arg], PROBE_TIMEOUT, Stdio::null(), false, mask)
        .and_then(|(stdout, _)| parse_diagnostic(probe, std::str::from_utf8(&stdout).ok()?))
        .unwrap_or(DiagnosticResult::Incomplete)
}

fn parse_diagnostic(probe: DiagnosticProbe, output: &str) -> Option<DiagnosticResult> {
    match probe {
        DiagnosticProbe::PhpVersion => {
            let mut words = output.lines().next()?.split_ascii_whitespace();
            if words.next()? != "PHP" {
                return None;
            }
            let version = words.next()?;
            let mut components = version.splitn(3, '.');
            let numeric =
                |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
            if version.len() > 64 || !numeric(components.next()?) || !numeric(components.next()?) {
                return None;
            }
            let patch = components.next()?;
            let digits = patch.bytes().take_while(u8::is_ascii_digit).count();
            if digits == 0
                || patch
                    .bytes()
                    .any(|byte| !byte.is_ascii_alphanumeric() && !b".+-~".contains(&byte))
            {
                return None;
            }
            Some(DiagnosticResult::Version {
                version: version.to_owned(),
            })
        }
        DiagnosticProbe::PhpModules => parse_php_modules(output),
        DiagnosticProbe::PhpIni => parse_php_ini(output),
    }
}

fn parse_php_modules(output: &str) -> Option<DiagnosticResult> {
    let mut lines = output.lines().filter(|line| !line.trim().is_empty());
    if lines.next()? != "[PHP Modules]" {
        return None;
    }
    let mut php = BTreeSet::new();
    let mut zend = BTreeSet::new();
    let mut in_zend_section = false;
    for line in lines {
        if line == "[Zend Modules]" && !in_zend_section {
            in_zend_section = true;
            continue;
        }
        if line.len() > 80
            || !line.as_bytes().first()?.is_ascii_alphabetic()
            || line.trim_end() != line
            || !line
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b" _-".contains(&byte))
        {
            return None;
        }
        if in_zend_section {
            zend.insert(line.to_owned());
        } else {
            php.insert(line.to_owned());
        }
        if php.len() + zend.len() > 512 {
            return None;
        }
    }
    in_zend_section.then_some(DiagnosticResult::Modules { php, zend })
}

fn parse_php_ini(output: &str) -> Option<DiagnosticResult> {
    let mut lines = output.trim_end_matches(['\r', '\n']).lines();
    php_ini_field(lines.next()?, "Configuration File (php.ini) Path")?;
    let loaded = php_ini_field(lines.next()?, "Loaded Configuration File")?;
    let scan = php_ini_field(lines.next()?, "Scan for additional .ini files in")?;
    let first_file = php_ini_field(lines.next()?, "Additional .ini files parsed")?;
    let scanned_files = if first_file.is_empty() || first_file == "(none)" {
        if lines.next().is_some() {
            return None;
        }
        0
    } else {
        let mut files = std::iter::once(first_file).chain(lines).peekable();
        let mut count = 0;
        while let Some(file) = files.next() {
            let file = file.trim();
            let path = if files.peek().is_some() {
                file.strip_suffix(',')?
            } else {
                file
            };
            if !path.to_ascii_lowercase().ends_with(".ini") || path.chars().any(char::is_control) {
                return None;
            }
            count += 1;
        }
        count
    };
    Some(DiagnosticResult::Ini {
        loaded: !loaded.is_empty() && loaded != "(none)",
        scan_directory: !scan.is_empty() && scan != "(none)",
        scanned_files,
    })
}

fn php_ini_field<'a>(line: &'a str, expected_label: &str) -> Option<&'a str> {
    let (label, value) = line.split_once(':')?;
    (label.trim_end() == expected_label).then_some(value.trim())
}

fn find_executable(name: &str) -> Option<PathBuf> {
    find_executable_with_policy(name, false)
}

fn find_executable_with_policy(name: &str, direct_only: bool) -> Option<PathBuf> {
    resolve_executable(name, direct_only).map(|(path, _, _)| path)
}

fn resolve_executable(name: &str, direct_only: bool) -> Option<(PathBuf, usize, PathBuf)> {
    let deadline = Instant::now() + PROBE_TIMEOUT;
    let path = std::env::var_os("PATH")?;
    #[cfg(windows)]
    let suffixes: Vec<String> = std::env::var("PATHEXT")
        .unwrap_or_else(|_| ".EXE;.CMD;.BAT".into())
        .split(';')
        .map(str::to_owned)
        .collect();
    for (index, directory) in std::env::split_paths(&path).enumerate() {
        let search_directory = if directory.as_os_str().is_empty() {
            Path::new(".")
        } else {
            &directory
        };
        #[cfg(windows)]
        for suffix in &suffixes {
            if direct_only && Instant::now() >= deadline {
                return None;
            }
            if direct_only && !suffix.eq_ignore_ascii_case(".exe") {
                continue;
            }
            let candidate = search_directory.join(format!("{name}{suffix}"));
            let Ok(metadata) = candidate.metadata() else {
                continue;
            };
            if !metadata.is_file() {
                continue;
            }
            return Some((candidate, index, directory));
        }
        #[cfg(not(windows))]
        {
            if direct_only && Instant::now() >= deadline {
                return None;
            }
            let candidate = search_directory.join(name);
            let Ok(metadata) = candidate.metadata() else {
                continue;
            };
            if !metadata.is_file() {
                continue;
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if metadata.permissions().mode() & 0o111 == 0 {
                    continue;
                }
            }
            return Some((candidate, index, directory));
        }
    }
    None
}

#[cfg(all(test, unix))]
fn run_bounded(program: &Path, args: &[&str], timeout: Duration) -> Option<Vec<u8>> {
    run_bounded_with_git_lock_mode(program, args, timeout, false)
}

fn run_git_bounded(program: &Path, args: &[&str], timeout: Duration) -> Option<Vec<u8>> {
    run_bounded_with_git_lock_mode(program, args, timeout, true)
}

fn run_git_bounded_with_mask(
    program: &Path,
    args: &[&str],
    timeout: Duration,
    child_signal_mask: Option<ProbeChildSignalMask>,
) -> Option<Vec<u8>> {
    match child_signal_mask {
        Some(child_signal_mask) => run_bounded_with_git_lock_mode_and_mask(
            program,
            args,
            timeout,
            true,
            Some(child_signal_mask),
        ),
        None => run_git_bounded(program, args, timeout),
    }
}

fn run_bounded_with_git_lock_mode(
    program: &Path,
    args: &[&str],
    timeout: Duration,
    disable_git_optional_locks: bool,
) -> Option<Vec<u8>> {
    run_bounded_with_git_lock_mode_and_mask(
        program,
        args,
        timeout,
        disable_git_optional_locks,
        None,
    )
}

fn run_bounded_with_mask(
    program: &Path,
    args: &[&str],
    timeout: Duration,
    child_signal_mask: Option<ProbeChildSignalMask>,
) -> Option<Vec<u8>> {
    run_bounded_with_git_lock_mode_and_mask(program, args, timeout, false, child_signal_mask)
}

fn run_bounded_with_git_lock_mode_and_mask(
    program: &Path,
    args: &[&str],
    timeout: Duration,
    disable_git_optional_locks: bool,
    child_signal_mask: Option<ProbeChildSignalMask>,
) -> Option<Vec<u8>> {
    run_bounded_with_stdin_and_mask(
        program,
        args,
        timeout,
        Stdio::null(),
        disable_git_optional_locks,
        child_signal_mask,
    )
}

fn run_bounded_with_stdin_and_mask(
    program: &Path,
    args: &[&str],
    timeout: Duration,
    stdin: Stdio,
    disable_git_optional_locks: bool,
    child_signal_mask: Option<ProbeChildSignalMask>,
) -> Option<Vec<u8>> {
    let (mut stdout, stderr) = run_probe_output(
        program,
        args,
        timeout,
        stdin,
        disable_git_optional_locks,
        child_signal_mask,
    )?;
    if let Some(stderr) = stderr {
        stdout.extend(stderr);
    }
    Some(stdout)
}

fn run_probe_output(
    program: &Path,
    args: &[&str],
    timeout: Duration,
    stdin: Stdio,
    disable_git_optional_locks: bool,
    child_signal_mask: Option<ProbeChildSignalMask>,
) -> Option<(Vec<u8>, Option<Vec<u8>>)> {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(stdin)
        .stdout(Stdio::piped())
        .stderr(if disable_git_optional_locks {
            Stdio::null()
        } else {
            Stdio::piped()
        });
    if disable_git_optional_locks {
        command.env("GIT_OPTIONAL_LOCKS", "0");
    }
    #[cfg(unix)]
    if let Some(child_signal_mask) = child_signal_mask {
        use std::os::unix::process::CommandExt;
        unsafe {
            command.pre_exec(move || {
                let result = libc::pthread_sigmask(
                    libc::SIG_SETMASK,
                    &child_signal_mask.0,
                    std::ptr::null_mut(),
                );
                if result == 0 {
                    Ok(())
                } else {
                    Err(std::io::Error::from_raw_os_error(result))
                }
            });
        }
    }
    #[cfg(not(unix))]
    let _ = child_signal_mask;
    let mut child = {
        // macOS sets close-on-exec after creating the pipes. A simultaneous
        // spawn can inherit a pipe and delay an unrelated probe's EOF.
        #[cfg(target_os = "macos")]
        static SPAWN_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        #[cfg(target_os = "macos")]
        let _guard = SPAWN_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        command.spawn().ok()?
    };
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
    let mut record_reader = |is_stdout: bool, result: std::io::Result<(Vec<u8>, bool)>| match result
    {
        Ok((bytes, exceeded_limit)) => {
            overflow |= exceeded_limit;
            if is_stdout {
                stdout_output = Some(bytes);
            } else {
                stderr_output = Some(bytes);
            }
        }
        Err(_) => read_error = true,
    };
    loop {
        while let Ok((is_stdout, result)) = receiver.try_recv() {
            readers_remaining -= 1;
            record_reader(is_stdout, result);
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
        let Some(remaining) = timeout.checked_sub(started.elapsed()) else {
            stop_probe(&mut child);
            return None;
        };
        if remaining.is_zero() {
            stop_probe(&mut child);
            return None;
        }
        if readers_remaining > 0 {
            match receiver.recv_timeout(remaining) {
                Ok((is_stdout, result)) => {
                    readers_remaining -= 1;
                    record_reader(is_stdout, result);
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    stop_probe(&mut child);
                    return None;
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    readers_remaining = 0;
                }
            }
        } else {
            thread::sleep(remaining.min(Duration::from_millis(1)));
        }
    }
    if !status?.success() || overflow || read_error {
        return None;
    }
    Some((stdout_output?, stderr_output))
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

#[cfg(unix)]
fn open_root_dir(root: &Path) -> std::io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;

    let mut root_options = OpenOptions::new();
    root_options
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
    root_options.open(root)
}

#[cfg(unix)]
fn open_relative_without_following_symlinks(
    root_dir: &File,
    relative: &Path,
) -> std::io::Result<File> {
    use std::{
        ffi::CString,
        os::{
            fd::{AsRawFd, FromRawFd},
            unix::ffi::OsStrExt,
        },
        path::Component,
    };

    let mut owned_dir: Option<File> = None;
    let mut components = relative.components().peekable();
    loop {
        let Some(Component::Normal(name)) = components.next() else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "project file path is not relative",
            ));
        };
        let name = CString::new(name.as_bytes()).map_err(|_| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "path contains NUL")
        })?;
        let is_directory = components.peek().is_some();
        let mut flags = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC;
        if is_directory {
            flags |= libc::O_DIRECTORY;
        }
        let current_fd = owned_dir.as_ref().unwrap_or(root_dir).as_raw_fd();
        let descriptor = unsafe { libc::openat(current_fd, name.as_ptr(), flags) };
        if descriptor < 0 {
            return Err(std::io::Error::last_os_error());
        }
        let opened = unsafe { File::from_raw_fd(descriptor) };
        if !is_directory {
            return Ok(opened);
        }
        owned_dir = Some(opened);
    }
}

fn open_project_file_without_following_symlinks(
    root: &Path,
    relative: &Path,
) -> std::io::Result<File> {
    #[cfg(unix)]
    {
        let root_dir = open_root_dir(root)?;
        open_relative_without_following_symlinks(&root_dir, relative)
    }

    #[cfg(windows)]
    open_windows_project_file(
        root,
        relative,
        &mut BTreeMap::new(),
        Instant::now() + PROBE_TIMEOUT,
    )
}

#[cfg(windows)]
type WindowsDirectoryNames =
    BTreeMap<PathBuf, Option<BTreeMap<std::ffi::OsString, Vec<std::ffi::OsString>>>>;

#[cfg(windows)]
fn open_windows_project_file(
    root: &Path,
    relative: &Path,
    directory_names: &mut WindowsDirectoryNames,
    deadline: Instant,
) -> std::io::Result<File> {
    use std::{os::windows::fs::MetadataExt, path::Component};

    let components: Vec<_> = relative.components().collect();
    if components.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "project file path is empty",
        ));
    }
    let mut path = fs::canonicalize(root)?;
    for (index, component) in components.iter().enumerate() {
        let Component::Normal(name) = component else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "project file path is not relative",
            ));
        };
        let entry_name = windows_entry_name(&path, name, directory_names, deadline)?;
        // The requested spelling must also resolve on this filesystem.
        if entry_name != *name {
            fs::symlink_metadata(path.join(name))?;
        }
        path.push(entry_name);
        let metadata = fs::symlink_metadata(&path)?;
        if metadata.file_attributes() & 0x400 != 0
            || (index + 1 < components.len() && !metadata.is_dir())
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "project file path contains a link or non-directory",
            ));
        }
    }

    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_OPEN_REPARSE_POINT prevents following a final Windows reparse point.
        options.custom_flags(0x0020_0000);
    }
    let file = options.open(&path)?;
    if file.metadata()?.file_attributes() & 0x400 != 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "project file is a link",
        ));
    }
    // Revalidate the opened handle after the final open. This detects a
    // parent directory replaced by a symlink or junction between the
    // component checks above and opening the file.
    if windows_final_path(&file)?.as_os_str() != path.as_os_str() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "project file resolved through a link",
        ));
    }
    Ok(file)
}

#[cfg(windows)]
fn windows_entry_name(
    parent: &Path,
    requested: &std::ffi::OsStr,
    directory_names: &mut WindowsDirectoryNames,
    deadline: Instant,
) -> std::io::Result<std::ffi::OsString> {
    use std::io::{Error, ErrorKind};

    let check_deadline = || {
        if Instant::now() >= deadline {
            Err(Error::new(
                ErrorKind::TimedOut,
                "project file lookup timed out",
            ))
        } else {
            Ok(())
        }
    };
    check_deadline()?;
    let names = directory_names
        .entry(parent.to_path_buf())
        .or_insert_with(|| {
            let mut names = BTreeMap::<_, Vec<_>>::new();
            for entry in fs::read_dir(parent).ok()? {
                check_deadline().ok()?;
                let name = entry.ok()?.file_name();
                names
                    .entry(name.to_ascii_lowercase())
                    .or_default()
                    .push(name);
            }
            Some(names)
        });
    check_deadline()?;

    // A directory can permit opening a known name while denying listing.
    // The retained handle must still match the exact path in that case.
    let Some(names) = names else {
        return Ok(requested.to_os_string());
    };
    match names
        .get(&requested.to_ascii_lowercase())
        .map(Vec::as_slice)
    {
        Some(names) if names.iter().any(|name| name == requested) => Ok(requested.to_os_string()),
        Some([name]) => Ok(name.clone()),
        Some(_) => Err(Error::new(
            ErrorKind::PermissionDenied,
            "ambiguous project filename",
        )),
        None => Err(Error::new(
            ErrorKind::NotFound,
            "project filename not found",
        )),
    }
}

#[cfg(windows)]
fn windows_final_path(file: &File) -> std::io::Result<PathBuf> {
    use std::{
        ffi::OsString,
        os::windows::{ffi::OsStringExt, io::AsRawHandle},
    };
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFinalPathNameByHandleW(
            handle: *mut std::ffi::c_void,
            path: *mut u16,
            size: u32,
            flags: u32,
        ) -> u32;
    }
    let mut buffer = vec![0u16; 32768];
    let length = unsafe {
        GetFinalPathNameByHandleW(
            file.as_raw_handle() as _,
            buffer.as_mut_ptr(),
            buffer.len() as u32,
            0,
        )
    };
    if length == 0 || length as usize >= buffer.len() {
        return Err(std::io::Error::last_os_error());
    }
    Ok(PathBuf::from(OsString::from_wide(
        &buffer[..length as usize],
    )))
}

fn git_state_with_mask(
    root: &Path,
    key: &[u8; 32],
    child_signal_mask: Option<ProbeChildSignalMask>,
) -> Option<GitState> {
    if !crate::project::has_git_metadata(root) {
        return None;
    }
    let git = find_executable("git")?;
    let config_keys = run_bounded_with_mask(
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
        child_signal_mask,
    )?;
    git_state_with_config_and_mask(root, key, &git, &config_keys, child_signal_mask)
}

#[cfg(test)]
fn git_state_with_config(
    root: &Path,
    key: &[u8; 32],
    git: &Path,
    config_keys: &[u8],
) -> Option<GitState> {
    git_state_with_config_and_mask(root, key, git, config_keys, None)
}

fn git_state_with_config_and_mask(
    root: &Path,
    key: &[u8; 32],
    git: &Path,
    config_keys: &[u8],
    child_signal_mask: Option<ProbeChildSignalMask>,
) -> Option<GitState> {
    if has_configured_filter_commands(config_keys) {
        return None;
    }
    let status = run_git_bounded_with_mask(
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
        child_signal_mask,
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
    let mut status_hasher = blake3::Hasher::new_keyed(key);
    status_hasher.update(working_tree.as_bytes());
    let mut content_fingerprints = BTreeMap::new();
    let mut metadata_fingerprints = BTreeMap::new();
    // Hash dirty and untracked file contents as well as status metadata. Porcelain
    // can stay identical across edits to a file that was already modified.
    let mut content_complete = true;
    if !working_tree.is_empty() {
        // Porcelain status filters stat-only differences. With optional locks
        // disabled, its refresh stays in memory.
        let dirty_paths = run_git_bounded_with_mask(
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
                "-z",
                "--untracked-files=no",
                "--ignore-submodules=all",
            ],
            PROBE_TIMEOUT,
            child_signal_mask,
        );
        let mut paths = BTreeSet::new();
        if let Some(output) = dirty_paths {
            let mut records = output.split(|byte| *byte == 0);
            while let Some(record) = records.next() {
                let field_count = match record.first() {
                    Some(b'1') => 9,
                    Some(b'2') => {
                        // Rename records carry a second NUL-delimited source path.
                        records.next();
                        10
                    }
                    Some(b'u') => 11,
                    _ => continue,
                };
                // Index changes are already represented by porcelain status.
                if record
                    .get(3)
                    .is_none_or(|status| matches!(status, b'.' | b'D'))
                {
                    continue;
                }
                match record
                    .splitn(field_count, |byte| *byte == b' ')
                    .nth(field_count - 1)
                {
                    Some(path) if !path.is_empty() => {
                        paths.insert(path.to_vec());
                    }
                    _ => content_complete = false,
                }
            }
        } else {
            content_complete = false;
        }
        let mut untracked_paths = BTreeSet::new();
        if working_tree.lines().any(|line| line.starts_with("? ")) {
            // Keep tracked paths available if enumerating untracked files exceeds a probe limit.
            if let Some(output) = run_git_bounded_with_mask(
                git,
                &[
                    "-c",
                    "core.fsmonitor=false",
                    "-c",
                    "core.untrackedCache=false",
                    "-C",
                    root.to_str()?,
                    "ls-files",
                    "--others",
                    "--exclude-standard",
                    "-z",
                ],
                PROBE_TIMEOUT,
                child_signal_mask,
            ) {
                untracked_paths.extend(
                    output
                        .split(|byte| *byte == 0)
                        .filter(|path| !path.is_empty())
                        .map(<[u8]>::to_vec),
                );
            } else {
                content_complete = false;
            }
        }
        let hash_deadline = Instant::now() + PROBE_TIMEOUT;
        #[cfg(unix)]
        let root_dir = open_root_dir(root);
        #[cfg(windows)]
        let mut directory_names = BTreeMap::new();
        for path in paths.into_iter().chain(untracked_paths) {
            if Instant::now() >= hash_deadline {
                content_complete = false;
                break;
            }
            let mut file_hasher = blake3::Hasher::new_keyed(key);
            hasher.update(&path);
            hasher.update(&[0]);
            #[cfg(unix)]
            let relative = {
                use std::os::unix::ffi::OsStrExt;
                std::ffi::OsStr::from_bytes(&path)
            };
            #[cfg(not(unix))]
            let decoded = String::from_utf8_lossy(&path);
            #[cfg(not(unix))]
            let relative = std::ffi::OsStr::new(decoded.as_ref());
            #[cfg(unix)]
            let opened = match &root_dir {
                Ok(dir) => open_relative_without_following_symlinks(dir, Path::new(relative)),
                Err(_) => Err(std::io::Error::other("project root unavailable")),
            };
            #[cfg(windows)]
            let opened = open_windows_project_file(
                root,
                Path::new(relative),
                &mut directory_names,
                hash_deadline,
            );
            let file = match opened {
                Ok(file) => file,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    content_complete = false;
                    hasher.update(b"missing\0");
                    continue;
                }
                Err(_) => {
                    content_complete = false;
                    hasher.update(b"unavailable");
                    continue;
                }
            };
            let Ok(metadata) = file.metadata() else {
                content_complete = false;
                hasher.update(b"unavailable");
                continue;
            };
            if !metadata.file_type().is_file() {
                content_complete = false;
                hasher.update(b"unreadable-or-nonregular");
                update_file_metadata_fallback(&mut hasher, &metadata);
                continue;
            }
            let remaining = hash_deadline.saturating_duration_since(Instant::now());
            let content_hash = if remaining.is_zero() {
                None
            } else {
                git_hash_open_file(git, root, file, remaining, child_signal_mask)
            };
            match content_hash {
                Some(content_hash) => {
                    hasher.update(b"git-blob-id\0");
                    hasher.update(&content_hash);
                    file_hasher.update(b"git-blob-id\0");
                    file_hasher.update(&content_hash);
                    let path_fingerprint = blake3::keyed_hash(key, &path).to_hex().to_string();
                    content_fingerprints.insert(
                        path_fingerprint,
                        file_hasher.finalize().to_hex().to_string(),
                    );
                }
                None => {
                    content_complete = false;
                    hasher.update(b"content-hash-unavailable\0");
                    update_file_metadata_fallback(&mut hasher, &metadata);
                    update_file_metadata_fallback(&mut file_hasher, &metadata);
                    metadata_fingerprints.insert(
                        blake3::keyed_hash(key, &path).to_hex().to_string(),
                        file_hasher.finalize().to_hex().to_string(),
                    );
                }
            }
        }
    }
    if !content_complete {
        hasher.update(b"content-coverage-incomplete\0");
    }
    Some(GitState {
        commit,
        branch,
        clean: working_tree.is_empty(),
        working_tree_fingerprint: hasher.finalize().to_hex().to_string(),
        working_tree_status_fingerprint: Some(status_hasher.finalize().to_hex().to_string()),
        working_tree_content_fingerprints: content_fingerprints,
        working_tree_metadata_fingerprints: metadata_fingerprints,
        working_tree_content_complete: Some(content_complete),
    })
}

fn git_hash_open_file(
    git: &Path,
    root: &Path,
    file: File,
    timeout: Duration,
    child_signal_mask: Option<ProbeChildSignalMask>,
) -> Option<Vec<u8>> {
    let output = run_bounded_with_stdin_and_mask(
        git,
        &[
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.untrackedCache=false",
            "-C",
            root.to_str()?,
            "hash-object",
            "--no-filters",
            "--stdin",
        ],
        timeout,
        Stdio::from(file),
        true,
        child_signal_mask,
    )?;
    let hash = output
        .split(|byte| byte.is_ascii_whitespace())
        .find(|part| !part.is_empty())?;
    hash.iter()
        .all(|byte| byte.is_ascii_hexdigit())
        .then(|| hash.to_vec())
}

fn update_file_metadata_fallback(hasher: &mut blake3::Hasher, metadata: &fs::Metadata) {
    hasher.update(b"file-metadata-fallback-v1\0");
    hasher.update(&metadata.len().to_le_bytes());
    if let Ok(modified) = metadata.modified() {
        if let Ok(modified) = modified.duration_since(UNIX_EPOCH) {
            hasher.update(&modified.as_secs().to_le_bytes());
            hasher.update(&modified.subsec_nanos().to_le_bytes());
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        hasher.update(&metadata.dev().to_le_bytes());
        hasher.update(&metadata.ino().to_le_bytes());
        hasher.update(&(metadata.ctime() as u64).to_le_bytes());
        hasher.update(&(metadata.ctime_nsec() as u64).to_le_bytes());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        hasher.update(&metadata.last_write_time().to_le_bytes());
    }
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
        #[cfg(unix)]
        std::os::unix::fs::symlink(".env", dir.path().join("Cargo.lock")).unwrap();
        let files = file_fingerprints(dir.path(), &[2u8; 32], &[]);
        assert_eq!(
            files.keys().map(String::as_str).collect::<Vec<_>>(),
            ["Cargo.toml"]
        );
        assert!(!files.values().any(|value| value.contains("not-to-read")));
    }

    #[cfg(unix)]
    #[test]
    fn configured_snapshot_files_and_input_config_do_not_follow_links() {
        use std::os::unix::fs::symlink;

        let project = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let root = project.path();
        let config = root.join(".whychanged/snapshot.json");
        let external_config = outside.path().join("snapshot.json");
        let contents = r#"{"files":["build.cfg","linked.cfg","linked-dir/settings","too-large","../outside","/absolute","C:/absolute"]}"#;
        fs::write(&external_config, contents).unwrap();
        symlink(outside.path(), root.join(".whychanged")).unwrap();
        assert!(SnapshotInputs::load(root).files.is_empty());
        fs::remove_file(root.join(".whychanged")).unwrap();
        fs::create_dir(root.join(".whychanged")).unwrap();
        symlink(&external_config, &config).unwrap();
        assert!(SnapshotInputs::load(root).files.is_empty());
        fs::remove_file(&config).unwrap();
        fs::write(&config, contents).unwrap();

        fs::write(root.join("build.cfg"), "fixture").unwrap();
        fs::write(outside.path().join("settings"), "external fixture").unwrap();
        symlink(outside.path().join("settings"), root.join("linked.cfg")).unwrap();
        symlink(outside.path(), root.join("linked-dir")).unwrap();
        File::create(root.join("too-large"))
            .unwrap()
            .set_len(MAX_CONFIG_BYTES + 1)
            .unwrap();

        let inputs = SnapshotInputs::load(root);
        assert_eq!(
            inputs.files,
            [
                "build.cfg",
                "linked.cfg",
                "linked-dir/settings",
                "too-large"
            ]
        );
        let files = file_fingerprints(root, &[1; 32], &inputs.files);
        assert_eq!(
            files.keys().map(String::as_str).collect::<Vec<_>>(),
            ["build.cfg"]
        );
    }

    #[test]
    fn config_file_fingerprints_are_repeatable_and_content_based() {
        let dir = tempfile::tempdir().unwrap();
        let manifest = dir.path().join("Cargo.toml");
        let lockfile = dir.path().join("Cargo.lock");
        std::fs::write(&manifest, "[package]\nname='a'\n").unwrap();
        std::fs::write(&lockfile, "version = 4\n").unwrap();
        let key = [12u8; 32];

        let first = file_fingerprints(dir.path(), &key, &[]);
        let second = file_fingerprints(dir.path(), &key, &[]);
        assert_eq!(first, second);

        // Rewriting identical bytes does not change the fingerprint.
        std::fs::write(&manifest, "[package]\nname='a'\n").unwrap();
        assert_eq!(first, file_fingerprints(dir.path(), &key, &[]));

        // A real content change must remain visible.
        std::fs::write(&lockfile, "version = 5\n").unwrap();
        let changed = file_fingerprints(dir.path(), &key, &[]);
        assert_eq!(first["Cargo.toml"], changed["Cargo.toml"]);
        assert_ne!(first["Cargo.lock"], changed["Cargo.lock"]);
    }

    #[test]
    fn runtime_probes_are_selected_from_project_markers() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("package.json"), "{}").unwrap();
        let files = file_fingerprints(dir.path(), &[3u8; 32], &[]);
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

    #[cfg(unix)]
    #[test]
    fn bounded_probe_restores_the_original_signal_mask_before_exec() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("signal-mask-probe");
        fs::write(
            &program,
            "#!/bin/sh\ntrap 'printf interrupted; exit 23' INT\nkill -INT $$\nexit 0\n",
        )
        .unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();

        let mut original_mask: libc::sigset_t = unsafe { std::mem::zeroed() };
        assert_eq!(
            unsafe {
                libc::pthread_sigmask(libc::SIG_SETMASK, std::ptr::null(), &mut original_mask)
            },
            0
        );
        let mut blocked_mask = original_mask;
        unsafe {
            libc::sigaddset(&mut blocked_mask, libc::SIGINT);
        }
        assert_eq!(
            unsafe {
                libc::pthread_sigmask(libc::SIG_SETMASK, &blocked_mask, std::ptr::null_mut())
            },
            0
        );

        let output = run_bounded_with_mask(
            &program,
            &[],
            Duration::from_secs(2),
            Some(ProbeChildSignalMask(original_mask)),
        );
        assert_eq!(
            unsafe {
                libc::pthread_sigmask(libc::SIG_SETMASK, &original_mask, std::ptr::null_mut())
            },
            0
        );
        assert!(
            output.is_none(),
            "probe did not handle its unblocked SIGINT"
        );
    }

    #[cfg(unix)]
    #[test]
    fn untracked_file_probe_restores_the_original_signal_mask_before_exec() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        fs::create_dir(&root).unwrap();
        let real_git = find_executable("git").unwrap();
        assert!(
            Command::new(&real_git)
                .current_dir(&root)
                .args(["init", "-q", "--template="])
                .status()
                .unwrap()
                .success()
        );
        fs::write(root.join("untracked.txt"), "fixture\n").unwrap();

        let wrapper = dir.path().join("git-wrapper");
        let quoted_git = format!("'{}'", real_git.to_string_lossy().replace('\'', "'\\''"));
        fs::write(
            &wrapper,
            format!(
                "#!/bin/sh\nfor arg do\n  if [ \"$arg\" = ls-files ]; then\n    trap 'exit 23' INT\n    kill -INT $$\n  fi\ndone\nexec {quoted_git} \"$@\"\n"
            ),
        )
        .unwrap();
        fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o700)).unwrap();

        let mut original_mask: libc::sigset_t = unsafe { std::mem::zeroed() };
        assert_eq!(
            unsafe {
                libc::pthread_sigmask(libc::SIG_SETMASK, std::ptr::null(), &mut original_mask)
            },
            0
        );
        let mut blocked_mask = original_mask;
        unsafe {
            libc::sigaddset(&mut blocked_mask, libc::SIGINT);
        }
        assert_eq!(
            unsafe {
                libc::pthread_sigmask(libc::SIG_SETMASK, &blocked_mask, std::ptr::null_mut())
            },
            0
        );

        let snapshot = git_state_with_config_and_mask(
            &root,
            &[14; 32],
            &wrapper,
            b"",
            Some(ProbeChildSignalMask(original_mask)),
        );
        assert_eq!(
            unsafe {
                libc::pthread_sigmask(libc::SIG_SETMASK, &original_mask, std::ptr::null_mut())
            },
            0
        );

        assert_eq!(
            snapshot.unwrap().working_tree_content_complete,
            Some(false),
            "ls-files did not receive the caller's unblocked SIGINT mask"
        );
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
        fs::write(root.join("unchanged.txt"), "same\n").unwrap();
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
        git(&["add", "tracked.txt", "unchanged.txt"]);
        git(&["-c", "commit.gpgsign=false", "commit", "-qm", "fixture"]);

        let git_program = find_executable("git").unwrap();
        let config_keys = config_keys(&git_program, &root, &global_config);
        let clean = git_state_with_config(&root, &[5u8; 32], &git_program, &config_keys).unwrap();
        assert!(clean.commit.is_some());
        assert!(clean.branch.is_some());
        assert!(clean.clean);

        std::fs::write(root.join("tracked.txt"), "after\n").unwrap();
        fs::remove_file(root.join("unchanged.txt")).unwrap();
        fs::write(root.join("unchanged.txt"), "same\n").unwrap();
        let index_path = root.join(".git/index");
        let index_modified = std::fs::metadata(&index_path).unwrap().modified().unwrap();
        let dirty = git_state_with_config(&root, &[5u8; 32], &git_program, &config_keys).unwrap();
        assert!(!dirty.clean);
        assert_eq!(dirty.working_tree_content_fingerprints.len(), 1);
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
        git(&["add", "tracked.txt"]);
        let staged = git_state_with_config(&root, &[5u8; 32], &git_program, &config_keys).unwrap();
        std::fs::write(root.join("tracked.txt"), "staged edit one\n").unwrap();
        git(&["add", "tracked.txt"]);
        let staged_first =
            git_state_with_config(&root, &[5u8; 32], &git_program, &config_keys).unwrap();
        assert_ne!(
            staged.working_tree_fingerprint,
            staged_first.working_tree_fingerprint
        );
        std::fs::write(root.join("tracked.txt"), "staged edit two\n").unwrap();
        git(&["add", "tracked.txt"]);
        let staged_second =
            git_state_with_config(&root, &[5u8; 32], &git_program, &config_keys).unwrap();
        assert_ne!(
            staged_first.working_tree_fingerprint,
            staged_second.working_tree_fingerprint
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
        let same = git_state_with_config(&root, &[9; 32], &git, &keys).unwrap();
        assert_eq!(
            first.working_tree_fingerprint,
            same.working_tree_fingerprint
        );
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
    fn dirty_file_paths_do_not_follow_symlinked_parent_directories() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        let outside = dir.path().join("outside");
        let global = dir.path().join("global-config");
        let template = dir.path().join("template");
        fs::create_dir(&root).unwrap();
        fs::create_dir(root.join("nested")).unwrap();
        fs::create_dir(&outside).unwrap();
        fs::create_dir(&template).unwrap();
        fs::write(&global, "").unwrap();
        fs::write(root.join("nested/tracked.txt"), "inside\n").unwrap();

        let git = |args: &[&str]| {
            let output = Command::new("git")
                .args(["-C", root.to_str().unwrap()])
                .args(args)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", &global)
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
        git(&["add", "nested/tracked.txt"]);
        git(&["-c", "commit.gpgsign=false", "commit", "-qm", "fixture"]);
        let git_program = find_executable("git").unwrap();
        let config_keys = config_keys(&git_program, &root, &global);

        fs::write(outside.join("tracked.txt"), "outside a\n").unwrap();
        fs::rename(root.join("nested"), root.join("real-nested")).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("nested")).unwrap();
        assert!(
            open_project_file_without_following_symlinks(&root, Path::new("nested/tracked.txt"))
                .is_err()
        );
        let first = git_state_with_config(&root, &[10; 32], &git_program, &config_keys).unwrap();
        fs::write(outside.join("tracked.txt"), "outside b\n").unwrap();
        let second = git_state_with_config(&root, &[10; 32], &git_program, &config_keys).unwrap();
        assert_eq!(
            first.working_tree_fingerprint, second.working_tree_fingerprint,
            "outside symlink target contents must not affect the snapshot"
        );
    }

    #[cfg(unix)]
    #[test]
    fn dirty_fifo_is_rejected_without_blocking() {
        use std::os::unix::ffi::OsStrExt;

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        let global = dir.path().join("global-config");
        let template = dir.path().join("template");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&template).unwrap();
        fs::write(&global, "").unwrap();
        fs::write(root.join("tracked.txt"), "before\n").unwrap();
        let git = |args: &[&str]| {
            let output = Command::new("git")
                .args(["-C", root.to_str().unwrap()])
                .args(args)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", &global)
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
        fs::remove_file(root.join("tracked.txt")).unwrap();
        let fifo = root.join("tracked.txt");
        let fifo_path = std::ffi::CString::new(fifo.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(fifo_path.as_ptr(), 0o600) }, 0);

        let git_program = find_executable("git").unwrap();
        let config_keys = config_keys(&git_program, &root, &global);
        let started = Instant::now();
        let state = git_state_with_config(&root, &[11; 32], &git_program, &config_keys);
        assert!(state.is_some());
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[cfg(unix)]
    #[test]
    fn failed_dirty_path_probe_keeps_git_metadata_and_marks_content_incomplete() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        let global = dir.path().join("global-config");
        let template = dir.path().join("template");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&template).unwrap();
        fs::write(&global, "").unwrap();
        fs::write(root.join("tracked.txt"), "before\n").unwrap();

        let git = |args: &[&str]| {
            let output = Command::new("git")
                .args(["-C", root.to_str().unwrap()])
                .args(args)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", &global)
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
        fs::write(root.join("tracked.txt"), "after!\n").unwrap();

        let real_git = find_executable("git").unwrap();
        let quoted_git = format!("'{}'", real_git.to_string_lossy().replace('\'', "'\\''"));
        let wrapper = dir.path().join("git-wrapper");
        fs::write(
            &wrapper,
            format!(
                "#!/bin/sh\nfor arg do\n  if [ \"$arg\" = -z ]; then exit 1; fi\ndone\nexec {quoted_git} \"$@\"\n"
            ),
        )
        .unwrap();
        fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o700)).unwrap();
        let config_keys = config_keys(&real_git, &root, &global);

        let first = git_state_with_config(&root, &[13; 32], &wrapper, &config_keys).unwrap();
        let second = git_state_with_config(&root, &[13; 32], &wrapper, &config_keys).unwrap();
        assert!(first.commit.is_some());
        assert_eq!(first.branch, second.branch);
        assert!(!first.clean);
        assert_eq!(first.working_tree_content_complete, Some(false));
        assert_eq!(
            first.working_tree_fingerprint, second.working_tree_fingerprint,
            "repeated unavailable content probes must have a stable marker"
        );
    }

    #[cfg(unix)]
    #[test]
    fn untracked_probe_does_not_run_configured_fsmonitor_hook() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        fs::create_dir(&root).unwrap();
        let git = find_executable("git").unwrap();
        let git_in_repo = |args: &[&str]| {
            assert!(
                Command::new(&git)
                    .current_dir(&root)
                    .args(args)
                    .status()
                    .unwrap()
                    .success()
            );
        };
        git_in_repo(&["init", "-q", "--template="]);
        fs::write(root.join("tracked.txt"), "tracked\n").unwrap();
        git_in_repo(&["add", "tracked.txt"]);
        let hook = root.join(".git/fsmonitor-hook");
        fs::write(
            &hook,
            "#!/bin/sh\ntouch .git/fsmonitor-ran\nprintf 'token\\000'\n",
        )
        .unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o700)).unwrap();
        git_in_repo(&["config", "core.fsmonitor", ".git/fsmonitor-hook"]);
        git_in_repo(&["config", "core.untrackedCache", "true"]);
        git_in_repo(&["update-index", "--fsmonitor"]);
        let marker = root.join(".git/fsmonitor-ran");
        fs::remove_file(&marker).unwrap();
        fs::write(root.join("untracked.txt"), "untracked\n").unwrap();

        let key = [13; 32];
        let snapshot = git_state_with_config(&root, &key, &git, b"").unwrap();
        let untracked_key = blake3::keyed_hash(&key, b"untracked.txt")
            .to_hex()
            .to_string();
        assert!(
            snapshot
                .working_tree_content_fingerprints
                .contains_key(&untracked_key)
        );
        assert_eq!(snapshot.working_tree_content_complete, Some(true));
        assert!(!marker.exists());
    }

    #[cfg(unix)]
    #[test]
    fn oversized_untracked_probe_preserves_tracked_content_fingerprints() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        fs::create_dir(&root).unwrap();
        let git = find_executable("git").unwrap();
        let git_in_repo = |args: &[&str]| {
            assert!(
                Command::new(&git)
                    .current_dir(&root)
                    .args(args)
                    .status()
                    .unwrap()
                    .success()
            );
        };
        git_in_repo(&["init", "-q", "--template="]);
        let tracked = root.join("tracked.txt");
        fs::write(&tracked, "index\n").unwrap();
        git_in_repo(&["add", "tracked.txt"]);
        fs::write(&tracked, "first\n").unwrap();
        fs::write(root.join("untracked.txt"), "untracked\n").unwrap();

        let wrapper = dir.path().join("git-wrapper");
        let quoted_git = git.to_string_lossy().replace('\'', "'\\''");
        let output_bytes = MAX_PROBE_OUTPUT_BYTES + 1;
        fs::write(
            &wrapper,
            format!(
                "#!/bin/sh\nfor arg do\n  case \"$arg\" in\n    --others|--untracked-files=all) exec /usr/bin/head -c {output_bytes} /dev/zero ;;\n  esac\ndone\nexec '{quoted_git}' \"$@\"\n"
            ),
        )
        .unwrap();
        fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o700)).unwrap();

        let key = [13; 32];
        let first = git_state_with_config(&root, &key, &wrapper, b"").unwrap();
        fs::write(&tracked, "later\n").unwrap();
        let second = git_state_with_config(&root, &key, &wrapper, b"").unwrap();
        let tracked_key = blake3::keyed_hash(&key, b"tracked.txt")
            .to_hex()
            .to_string();
        assert_eq!(
            first.working_tree_status_fingerprint,
            second.working_tree_status_fingerprint
        );
        assert_eq!(first.working_tree_content_complete, Some(false));
        assert_eq!(second.working_tree_content_complete, Some(false));
        assert_ne!(
            first.working_tree_content_fingerprints[&tracked_key],
            second.working_tree_content_fingerprints[&tracked_key]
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
