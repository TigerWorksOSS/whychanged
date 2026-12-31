use crate::style::{self, INFO, SUCCESS, WARNING};

use std::{
    fs::{self, File, OpenOptions},
    io::{self, IsTerminal, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use semver::Version;
use serde::{Deserialize, Serialize};

use crate::{Result, WhyChangedError, platform};

const ENDPOINT: &str = "https://api.github.com/repos/TigerWorksOSS/whychanged/releases/latest";
const RELEASES: &str = "https://github.com/TigerWorksOSS/whychanged/releases/tag";
const RELEASE_DOWNLOADS: &str = "https://github.com/TigerWorksOSS/whychanged/releases/download";
const INSTALLED: &str = env!("CARGO_PKG_VERSION");
const DAY: u64 = 86_400;
const RETRY: u64 = 900;
const LEASE: u64 = 60;
const LIMIT: u64 = 128 * 1024;
const TIMEOUT: Duration = Duration::from_secs(3);
const SETTINGS_LOCK_TIMEOUT: Duration = Duration::from_secs(4);

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
const MSI_ARCHITECTURE: Option<&str> = Some("x86_64");
#[cfg(all(target_os = "windows", target_arch = "aarch64"))]
const MSI_ARCHITECTURE: Option<&str> = Some("aarch64");
#[cfg(not(all(
    target_os = "windows",
    any(target_arch = "x86_64", target_arch = "aarch64")
)))]
const MSI_ARCHITECTURE: Option<&str> = None;

#[derive(Debug, clap::Subcommand)]
pub(crate) enum Action {
    /// Check GitHub now, even when automatic checks are disabled.
    Check,
    /// Enable automatic update checks.
    Enable,
    /// Disable automatic update checks.
    Disable,
    /// Show the current setting without contacting GitHub.
    Status,
    #[command(hide = true)]
    Worker { lease: u64 },
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
struct Cache {
    next_auto: u64,
    rate_limit_until: u64,
    lease: Option<u64>,
    failures: u32,
    release: Option<String>,
}

#[derive(Deserialize)]
struct GitHubRelease {
    tag_name: String,
    draft: bool,
    prerelease: bool,
}

#[derive(Debug)]
struct Latest {
    tag: Option<String>,
    rate_limit_until: u64,
}

#[derive(Debug)]
struct Failure {
    message: String,
    rate_limit_until: u64,
}

impl From<&str> for Failure {
    fn from(message: &str) -> Self {
        Self {
            message: message.into(),
            rate_limit_until: 0,
        }
    }
}

pub(crate) fn dispatch(action: Action) -> Result<i32> {
    if let Action::Worker { lease } = action {
        let _ = worker(lease);
        return Ok(0);
    }
    let dir = directory()?;
    match action {
        Action::Status => print_setting(enabled(&dir)?),
        Action::Enable | Action::Disable => {
            let _lock = lock(&dir, SETTINGS_LOCK_TIMEOUT)?;
            let enabled = matches!(action, Action::Enable);
            write_atomic(&dir, "enabled", if enabled { b"true" } else { b"false" })?;
            print_setting(enabled);
        }
        Action::Check => {
            let _lock = lock(&dir, Duration::ZERO).map_err(|error| {
                if lock_busy(&error) {
                    WhyChangedError::Message(
                        "An update check is already in progress. Try again shortly.".into(),
                    )
                } else {
                    error.into()
                }
            })?;
            let mut cache = read_cache(&dir);
            if now() < cache.rate_limit_until {
                return Err(WhyChangedError::Message(
                    "GitHub rate limited update checks. Try again later.".into(),
                ));
            }
            let result = check(&dir, &mut cache, fetch_release)?;
            match result {
                Some(tag) if newer(&tag) => {
                    println!("{}", styled_notification(&tag, style::stdout_enabled()))
                }
                Some(tag) => println!(
                    "{} (installed v{INSTALLED}, latest stable {tag}).",
                    style::stdout("WhyChanged is up to date", SUCCESS)
                ),
                None => {
                    println!(
                        "{} (installed v{INSTALLED}).",
                        style::stdout("No stable WhyChanged release is available", WARNING)
                    )
                }
            }
        }
        Action::Worker { .. } => unreachable!(),
    }
    Ok(0)
}

fn print_setting(enabled: bool) {
    let setting = if enabled { "enabled" } else { "disabled" };
    println!(
        "Automatic update checks are {}.",
        style::stdout(setting, SUCCESS)
    );
}

fn directory() -> Result<PathBuf> {
    Ok(platform::data_dir()?.join("updates"))
}

fn enabled(dir: &Path) -> io::Result<bool> {
    match read_bounded(&dir.join("enabled"), 5) {
        Ok(value) if value == b"true" => Ok(true),
        Ok(value) if value == b"false" => Ok(false),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(true),
        Err(error) => Err(error),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid update setting",
        )),
    }
}

#[derive(Debug)]
struct Lock(File);

impl Drop for Lock {
    fn drop(&mut self) {
        // Release immediately even if another thread is between fork and exec.
        let _ = fs2::FileExt::unlock(&self.0);
    }
}

fn lock(dir: &Path, wait: Duration) -> io::Result<Lock> {
    match fs::symlink_metadata(dir) {
        Ok(metadata) if metadata.is_dir() => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => platform::secure_dir(dir)?,
        Err(error) => return Err(error),
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "expected a regular update directory",
            ));
        }
    }
    let mut options = OpenOptions::new();
    options.create(true).truncate(false).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(dir.join("lock"))?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "expected a regular update lock",
        ));
    }
    let start = Instant::now();
    loop {
        match fs2::FileExt::try_lock_exclusive(&file) {
            Ok(()) => return Ok(Lock(file)),
            Err(error) if !wait.is_zero() && lock_busy(&error) => {
                let remaining = wait.saturating_sub(start.elapsed());
                if remaining.is_zero() {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "Update settings are busy. Try again shortly.",
                    ));
                }
                std::thread::sleep(remaining.min(Duration::from_millis(25)));
            }
            Err(error) => return Err(error),
        }
    }
}

fn lock_busy(error: &io::Error) -> bool {
    error.raw_os_error() == fs2::lock_contended_error().raw_os_error()
}

fn read_bounded(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    if !fs::symlink_metadata(path)?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "expected a regular file",
        ));
    }
    let mut bytes = Vec::new();
    File::open(path)?.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "file exceeds size limit",
        ));
    }
    Ok(bytes)
}

fn write_atomic(dir: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    temp.write_all(bytes)?;
    temp.persist(dir.join(name))?;
    Ok(())
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn read_cache(dir: &Path) -> Cache {
    let mut cache: Cache = read_bounded(&dir.join("cache-v1.json"), LIMIT)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    // A clock correction or corrupt timestamp must not suppress checks indefinitely.
    let now = now();
    if cache.next_auto > now + DAY {
        cache.next_auto = 0;
    }
    if cache.rate_limit_until > now + DAY {
        cache.rate_limit_until = 0;
    }
    if cache.lease.is_some_and(|lease| lease > now + LEASE) {
        cache.lease = None;
    }
    cache
}

fn save_cache(dir: &Path, cache: &Cache) -> Result<()> {
    write_atomic(dir, "cache-v1.json", &serde_json::to_vec(cache)?)?;
    Ok(())
}

fn interactive(terminals: [bool; 3], ci: bool, term: Option<&str>) -> bool {
    terminals.into_iter().all(|tty| tty) && !ci && term != Some("dumb")
}

pub(crate) fn automatic() {
    if interactive(
        [
            io::stdin().is_terminal(),
            io::stdout().is_terminal(),
            io::stderr().is_terminal(),
        ],
        std::env::var_os("CI").is_some() || std::env::var_os("GITHUB_ACTIONS").is_some(),
        std::env::var("TERM").ok().as_deref(),
    ) && !offline()
    {
        let _ = schedule(directory, spawn_worker, |tag| {
            let message = styled_notification(tag, style::stderr_enabled());
            writeln!(io::stderr().lock(), "{message}")
        });
    }
}

fn offline() -> bool {
    std::env::var_os("WHICHANGED_OFFLINE").is_some_and(|value| value == "1")
}

fn schedule(
    directory: impl FnOnce() -> Result<PathBuf>,
    spawn: impl FnOnce(u64) -> io::Result<()>,
    notify: impl FnOnce(&str) -> io::Result<()>,
) -> Result<()> {
    let dir = directory()?;
    if !enabled(&dir)? {
        return Ok(());
    }
    let lock = lock(&dir, Duration::ZERO)?;
    if !enabled(&dir)? {
        return Ok(());
    }
    let mut cache = read_cache(&dir);
    if let Some(tag) = cache.release.as_deref().filter(|tag| newer(tag)) {
        // A marker is keyed by a validated tag and survives cache recovery and rollbacks.
        let marker = dir.join(format!("notified-{tag}"));
        if OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&marker)
            .is_ok()
            && notify(tag).is_err()
        {
            let _ = fs::remove_file(marker);
        }
    }
    let now = now();
    if !due(&cache, now) {
        return Ok(());
    }
    let lease = now + LEASE;
    cache.lease = Some(lease);
    save_cache(&dir, &cache)?;
    drop(lock);
    spawn(lease)?;
    Ok(())
}

fn due(cache: &Cache, now: u64) -> bool {
    now >= cache.next_auto && now >= cache.rate_limit_until && now >= cache.lease.unwrap_or(0)
}

fn spawn_worker(lease: u64) -> io::Result<()> {
    let mut command = Command::new(std::env::current_exe()?);
    command
        .args(["update", "worker", &lease.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Isolate the worker from the terminal's foreground process group.
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() == -1 {
                    Err(io::Error::last_os_error())
                } else {
                    Ok(())
                }
            });
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }
    // Each caller is a short-lived CLI process. The worker writes only to the cache.
    command.spawn()?;
    Ok(())
}

fn worker(lease: u64) -> Result<()> {
    if offline() {
        return Ok(());
    }
    run_scheduled(&directory()?, lease, fetch_release)
}

fn run_scheduled(
    dir: &Path,
    lease: u64,
    fetch: impl FnOnce() -> std::result::Result<Latest, Failure>,
) -> Result<()> {
    let _lock = lock(dir, Duration::ZERO)?;
    let mut cache = read_cache(dir);
    let now = now();
    if cache.lease == Some(lease)
        && now < lease
        && now >= cache.next_auto
        && now >= cache.rate_limit_until
        && enabled(dir)?
    {
        check(dir, &mut cache, fetch)?;
    }
    Ok(())
}

fn check(
    dir: &Path,
    cache: &mut Cache,
    fetch: impl FnOnce() -> std::result::Result<Latest, Failure>,
) -> Result<Option<String>> {
    // Record the attempt before I/O so interruption still leaves a cooldown.
    cache.lease = None;
    cache.next_auto = now() + RETRY;
    save_cache(dir, cache)?;
    let result = fetch();
    let now = now();
    match &result {
        Ok(latest) => {
            cache.release.clone_from(&latest.tag);
            cache.failures = 0;
            cache.rate_limit_until = latest.rate_limit_until;
            cache.next_auto = now + DAY;
        }
        Err(error) => {
            cache.next_auto = now + (RETRY << cache.failures.min(7)).min(DAY);
            cache.failures = cache.failures.saturating_add(1);
            cache.rate_limit_until = error.rate_limit_until;
        }
    }
    save_cache(dir, cache)?;
    result
        .map(|latest| latest.tag)
        .map_err(|error| WhyChangedError::Message(error.message))
}

fn fetch_release() -> std::result::Result<Latest, Failure> {
    // Use ring for standard TLS with a small, cross-platform build.
    #[allow(
        deprecated,
        reason = "The ring provider uses classical TLS key exchange"
    )]
    let provider = rustls::crypto::ring::default_provider();
    let tls = ureq::tls::TlsConfig::builder()
        .unversioned_rustls_crypto_provider(std::sync::Arc::new(provider))
        .build();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .https_only(true)
        .tls_config(tls)
        .proxy(None)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_global(Some(TIMEOUT))
        .user_agent("WhyChanged")
        .build()
        .into();
    request(&agent, ENDPOINT)
}

fn request(agent: &ureq::Agent, endpoint: &str) -> std::result::Result<Latest, Failure> {
    let mut response = agent
        .get(endpoint)
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|error| match error {
            ureq::Error::Timeout(_) => Failure::from("GitHub update check timed out."),
            ureq::Error::HostNotFound => {
                Failure::from("Could not resolve GitHub for the update check.")
            }
            _ => Failure::from("Could not reach GitHub for the update check."),
        })?;
    let status = response.status().as_u16();
    let rate_limit_until = rate_limit(status, response.headers(), now());
    match status {
        200 => {
            let release = response
                .body_mut()
                .with_config()
                .limit(LIMIT)
                .read_to_vec()
                .map_err(|_| Failure::from("Could not read GitHub release metadata."))
                .and_then(|body| parse_release(&body))
                .map_err(|error| Failure {
                    rate_limit_until,
                    ..error
                })?;
            Ok(Latest {
                tag: release,
                rate_limit_until,
            })
        }
        404 => Ok(Latest {
            tag: None,
            rate_limit_until,
        }),
        _ => Err(Failure {
            message: format!("GitHub update check failed (HTTP {status})."),
            rate_limit_until,
        }),
    }
}

fn rate_limit(status: u16, headers: &ureq::http::HeaderMap, now: u64) -> u64 {
    let header = |name| headers.get(name).and_then(|value| value.to_str().ok());
    let retry = header("retry-after").and_then(|value| {
        value
            .parse::<u64>()
            .ok()
            .map(|seconds| now.saturating_add(seconds))
            .or_else(|| {
                httpdate::parse_http_date(value)
                    .ok()?
                    .duration_since(UNIX_EPOCH)
                    .ok()
                    .map(|d| d.as_secs())
            })
    });
    let exhausted = header("x-ratelimit-remaining") == Some("0");
    let reset = if exhausted {
        header("x-ratelimit-reset").and_then(|value| value.parse::<u64>().ok())
    } else {
        None
    };
    if retry.is_some() || exhausted || matches!(status, 403 | 429) {
        retry
            .into_iter()
            .chain(reset)
            .max()
            .unwrap_or(now + RETRY)
            .clamp(now + 1, now + DAY)
    } else {
        0
    }
}

fn parse_release(body: &[u8]) -> std::result::Result<Option<String>, Failure> {
    let release: GitHubRelease = serde_json::from_slice(body)
        .map_err(|_| Failure::from("GitHub returned invalid release metadata."))?;
    if release.draft || release.prerelease {
        return Ok(None);
    }
    if stable_version(&release.tag_name).is_none() {
        return Err(Failure::from(
            "GitHub returned an invalid stable release tag.",
        ));
    }
    Ok(Some(release.tag_name))
}

fn stable_version(tag: &str) -> Option<Version> {
    let version = Version::parse(tag.strip_prefix('v')?).ok()?;
    // The official release workflow permits only vMAJOR.MINOR.PATCH.
    (version.pre.is_empty() && version.build.is_empty()).then_some(version)
}

fn newer(tag: &str) -> bool {
    stable_version(tag).is_some_and(|version| {
        version
            .cmp_precedence(&Version::parse(INSTALLED).expect("Cargo package version"))
            .is_gt()
    })
}

fn styled_notification(tag: &str, color: bool) -> String {
    let message = notification(tag);
    let (heading, guidance) = message
        .split_once('\n')
        .expect("notification includes guidance");
    format!("{}\n{guidance}", style::styled(heading, INFO, color))
}

fn notification(tag: &str) -> String {
    let executable = std::env::current_exe().and_then(fs::canonicalize).ok();
    if let Some(architecture) = executable.as_deref().and_then(msi_architecture) {
        return msi_notification(tag, architecture);
    }
    let cargo_home = std::env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            let home = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
            std::env::var_os(home).map(|home| PathBuf::from(home).join(".cargo"))
        });
    let guidance = upgrade_guidance(executable.as_deref(), cargo_home.as_deref());
    format!(
        "WhyChanged update available: v{INSTALLED} → {tag}\nRelease: {RELEASES}/{tag}\nUpgrade: {guidance}"
    )
}

fn msi_notification(tag: &str, architecture: &str) -> String {
    format!(
        "WhyChanged update available: v{INSTALLED} → {tag}\nDownload and run the Windows installer: {RELEASE_DOWNLOADS}/{tag}/whychanged-{tag}-windows-{architecture}.msi"
    )
}

#[derive(Deserialize)]
struct InstallerMarker {
    method: String,
    architecture: String,
}

fn msi_architecture(executable: &Path) -> Option<&'static str> {
    let architecture = MSI_ARCHITECTURE?;
    let marker = executable.parent()?.join("whychanged.install.json");
    let metadata: InstallerMarker =
        serde_json::from_slice(&read_bounded(&marker, 256).ok()?).ok()?;
    (metadata.method == "msi" && metadata.architecture == architecture).then_some(architecture)
}

fn upgrade_guidance(executable: Option<&Path>, cargo_home: Option<&Path>) -> &'static str {
    if let Some(executable) = executable {
        if let Some(keg) = executable.parent().and_then(Path::parent)
            && keg.parent().is_some_and(|formula| {
                formula.ends_with("Cellar/whychanged")
                    && keg.file_name().is_some_and(|name| name == INSTALLED)
                    && executable.ends_with("bin/whychanged")
                    && keg.join("INSTALL_RECEIPT.json").is_file()
            })
        {
            return "brew upgrade whychanged";
        }
        if let Some(home) = cargo_home.and_then(|path| fs::canonicalize(path).ok()) {
            let bin = if cfg!(windows) {
                "whychanged.exe"
            } else {
                "whychanged"
            };
            if executable == home.join("bin").join(bin) {
                let receipt = read_bounded(&home.join(".crates2.json"), 1024 * 1024)
                    .ok()
                    .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok());
                let package = format!(
                    "whychanged {INSTALLED} (registry+https://github.com/rust-lang/crates.io-index)"
                );
                if receipt
                    .as_ref()
                    .and_then(|receipt| receipt["installs"][package]["bins"].as_array())
                    .is_some_and(|bins| bins.iter().any(|value| value == bin))
                {
                    return "cargo install whychanged --locked";
                }
            }
        }
    }
    "Use your original installation method. For a standalone binary, see the release assets."
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        cell::Cell,
        net::TcpListener,
        sync::{Arc, Barrier},
        thread,
    };

    const RELEASE: &str = r#"{"tag_name":"v10.2.0","draft":false,"prerelease":false}"#;

    #[test]
    fn validates_release_tags_and_uses_semantic_ordering() {
        assert!(newer("v10.2.0"));
        assert!(!newer(&format!("v{INSTALLED}")));
        assert!(!newer("v0.0.0"));
        assert!(stable_version("v0.10.0") > stable_version("v0.9.99"));
        for tag in [
            "v0.01.0",
            "2.0.0",
            "v2.0.0-rc.1",
            "v2.0.0+build",
            "v2.0.0/x",
            "v2.0.0\n",
        ] {
            assert!(stable_version(tag).is_none(), "{tag:?}");
        }
        assert_eq!(
            parse_release(RELEASE.as_bytes()).unwrap().as_deref(),
            Some("v10.2.0")
        );
        for flag in ["draft", "prerelease"] {
            let body = RELEASE.replace(&format!(r#""{flag}":false"#), &format!(r#""{flag}":true"#));
            assert_eq!(parse_release(body.as_bytes()).unwrap(), None);
        }
        for body in [
            "{}",
            "{",
            r#"{"tag_name":"invalid","draft":false,"prerelease":false}"#,
        ] {
            assert!(parse_release(body.as_bytes()).is_err());
        }
    }

    #[test]
    fn retries_failed_checks_and_reuses_successful_metadata() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let mut cache = Cache::default();
        fs::write(dir.join("cache-v1.json"), "{broken").unwrap();
        assert!(due(&read_cache(dir), now()));
        for delay in [RETRY, RETRY * 2, RETRY * 4] {
            let before = now();
            assert!(check(dir, &mut cache, || Err("offline".into())).is_err());
            let next = read_cache(dir).next_auto;
            assert!((before + delay..=now() + delay).contains(&next));
            assert!(!due(&cache, next - 1));
            assert!(due(&cache, next));
        }
        let tag = check(dir, &mut cache, || {
            Ok(Latest {
                tag: Some("v10.2.0".into()),
                rate_limit_until: 0,
            })
        })
        .unwrap();
        let persisted = read_cache(dir);
        assert_eq!(persisted.release, tag);
        assert_eq!(persisted.failures, 0);
        assert!(persisted.next_auto >= now() + DAY - 1);
        assert!(!due(&persisted, persisted.next_auto - 1));
        assert!(due(&persisted, persisted.next_auto));
        assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
    }

    #[test]
    fn disabled_check_never_schedules_or_runs_a_pending_request() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let lease = now() + LEASE;
        save_cache(
            dir,
            &Cache {
                lease: Some(lease),
                ..Cache::default()
            },
        )
        .unwrap();
        write_atomic(dir, "enabled", b"false").unwrap();
        schedule(
            || Ok(dir.into()),
            |_| panic!("worker spawned"),
            |_| panic!("notice emitted"),
        )
        .unwrap();
        run_scheduled(dir, lease, || panic!("request made")).unwrap();

        let mut cache = read_cache(dir);
        assert!(
            check(dir, &mut cache, || Ok(Latest {
                tag: None,
                rate_limit_until: 0
            }))
            .is_ok()
        );
        assert!(!enabled(dir).unwrap());
    }

    #[test]
    fn concurrent_schedulers_and_workers_reserve_only_one_request() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let barrier = Arc::new(Barrier::new(8));
        let leases = std::sync::Mutex::new(Vec::new());
        thread::scope(|scope| {
            for _ in 0..8 {
                let barrier = &barrier;
                let leases = &leases;
                scope.spawn(move || {
                    barrier.wait();
                    let result = schedule(
                        || Ok(dir.into()),
                        |lease| {
                            leases.lock().unwrap().push(lease);
                            Ok(())
                        },
                        |_| panic!("unexpected notice"),
                    );
                    if let Err(WhyChangedError::Io(error)) = result {
                        assert_eq!(
                            error.raw_os_error(),
                            fs2::lock_contended_error().raw_os_error()
                        );
                    } else {
                        result.unwrap();
                    }
                });
            }
        });
        let leases = leases.into_inner().unwrap();
        assert_eq!(leases.len(), 1);
        let lease = leases[0];
        let calls = Cell::new(0);
        run_scheduled(dir, lease, || {
            calls.set(calls.get() + 1);
            let error = lock(dir, Duration::ZERO).unwrap_err();
            assert_eq!(
                error.raw_os_error(),
                fs2::lock_contended_error().raw_os_error()
            );
            Ok(Latest {
                tag: None,
                rate_limit_until: 0,
            })
        })
        .unwrap();
        run_scheduled(dir, lease, || panic!("duplicate request")).unwrap();
        assert_eq!(calls.get(), 1);
    }

    #[test]
    fn settings_lock_expires_while_another_check_holds_it() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let held = lock(dir, Duration::ZERO).unwrap();
        let result = lock(dir, Duration::from_millis(30));
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);
        drop(held);
        assert!(lock(dir, Duration::ZERO).is_ok());
    }

    #[test]
    fn failed_notice_write_allows_retry() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let tag = "v10.2.0";
        save_cache(
            dir,
            &Cache {
                next_auto: now() + DAY,
                release: Some(tag.into()),
                ..Cache::default()
            },
        )
        .unwrap();
        schedule(
            || Ok(dir.into()),
            |_| panic!("cache is fresh"),
            |_| Err(io::ErrorKind::BrokenPipe.into()),
        )
        .unwrap();
        let marker = dir.join(format!("notified-{tag}"));
        assert!(!marker.exists());

        let retried = Cell::new(false);
        schedule(
            || Ok(dir.into()),
            |_| panic!("cache is fresh"),
            |retried_tag| {
                assert_eq!(retried_tag, tag);
                retried.set(true);
                Ok(())
            },
        )
        .unwrap();
        assert!(retried.get());
        assert!(marker.is_file());
    }

    #[test]
    fn notifies_once_per_validated_release() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let mut notified = Vec::new();
        for tag in [
            "v10.2.0",
            "v10.2.0",
            "v10.3.0",
            "v10.2.0",
            "v100.0.0/invalid",
        ] {
            save_cache(
                dir,
                &Cache {
                    next_auto: now() + DAY,
                    release: Some(tag.into()),
                    ..Cache::default()
                },
            )
            .unwrap();
            schedule(
                || Ok(dir.into()),
                |_| panic!("cache is fresh"),
                |tag| {
                    notified.push(tag.to_owned());
                    Ok(())
                },
            )
            .unwrap();
        }
        assert_eq!(notified, ["v10.2.0", "v10.3.0"]);
        let message = notification("v10.2.0");
        assert!(message.contains(&format!("v{INSTALLED} → v10.2.0")));
        assert!(
            message.contains("https://github.com/TigerWorksOSS/whychanged/releases/tag/v10.2.0")
        );
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn msi_marker_selects_the_matching_official_installer_download() {
        let temp = tempfile::tempdir().unwrap();
        let executable = temp.path().join("whychanged.exe");
        fs::write(&executable, b"fixture").unwrap();
        let marker = temp.path().join("whychanged.install.json");
        fs::write(
            &marker,
            format!(
                r#"{{"method":"msi","architecture":"{}"}}"#,
                MSI_ARCHITECTURE.unwrap()
            ),
        )
        .unwrap();

        let architecture = msi_architecture(&executable).unwrap();
        assert_eq!(architecture, MSI_ARCHITECTURE.unwrap());
        let message = msi_notification("v10.2.0", architecture);
        assert!(message.contains(&format!("v{INSTALLED} → v10.2.0")));
        assert!(message.contains(&format!("whychanged-v10.2.0-windows-{architecture}.msi")));

        fs::write(marker, r#"{"method":"portable","architecture":"x86_64"}"#).unwrap();
        assert!(msi_architecture(&executable).is_none());
    }

    #[test]
    fn suppresses_notices_when_any_stream_is_redirected_or_in_ci() {
        assert!(interactive([true; 3], false, None));
        assert!(!interactive([true; 3], true, None));
        assert!(!interactive([true; 3], false, Some("dumb")));
        for index in 0..3 {
            let mut ttys = [true; 3];
            ttys[index] = false;
            assert!(!interactive(ttys, false, None));
        }
    }

    #[test]
    fn detects_packaged_installs_with_receipts() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().canonicalize().unwrap();
        let keg = home.join("Cellar/whychanged").join(INSTALLED);
        let brew = keg.join("bin/whychanged");
        let executable = if cfg!(windows) {
            "whychanged.exe"
        } else {
            "whychanged"
        };
        let cargo = home.join("bin").join(executable);
        for binary in [&brew, &cargo] {
            fs::create_dir_all(binary.parent().unwrap()).unwrap();
            fs::write(binary, "").unwrap();
            assert!(upgrade_guidance(Some(binary), Some(&home)).contains("standalone"));
        }
        fs::write(keg.join("INSTALL_RECEIPT.json"), "{}").unwrap();
        let package = format!(
            "whychanged {INSTALLED} (registry+https://github.com/rust-lang/crates.io-index)"
        );
        fs::write(
            home.join(".crates2.json"),
            serde_json::json!({
                "installs": { package: { "bins": [executable] } }
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(
            upgrade_guidance(Some(&brew), None),
            "brew upgrade whychanged"
        );
        assert_eq!(
            upgrade_guidance(Some(&cargo), Some(&home)),
            "cargo install whychanged --locked"
        );
        assert!(upgrade_guidance(None, None).contains("standalone"));
    }

    fn test_agent(timeout: Duration) -> ureq::Agent {
        ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(timeout))
            .user_agent("WhyChanged")
            .build()
            .into()
    }

    fn local_request(response: Option<(&str, &str, &str)>) -> std::result::Result<Latest, Failure> {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}/releases/latest", listener.local_addr().unwrap());
        thread::scope(|scope| {
            let (done, completed) = std::sync::mpsc::channel();
            scope.spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                socket.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
                let mut bytes = Vec::new();
                while !bytes.ends_with(b"\r\n\r\n") {
                    let mut byte = [0];
                    socket.read_exact(&mut byte).unwrap();
                    bytes.push(byte[0]);
                }
                let headers = String::from_utf8(bytes).unwrap().to_ascii_lowercase();
                assert!(headers.contains("user-agent: whychanged"));
                assert!(!headers.contains("authorization:"));
                assert!(!headers.contains("cookie:"));
                if let Some((status, headers, body)) = response {
                    write!(socket, "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\n{headers}\r\n{body}", body.len()).unwrap();
                } else {
                    // Hold the connection open until the client times out.
                    completed.recv_timeout(Duration::from_secs(3)).unwrap();
                }
            });
            let timeout = Duration::from_millis(if response.is_some() { 2000 } else { 150 });
            let result = request(&test_agent(timeout), &endpoint);
            let _ = done.send(());
            result
        })
    }

    #[test]
    fn handles_http_responses_and_a_stalled_connection() {
        let response =
            local_request(Some(("200 OK", "X-RateLimit-Remaining: 0\r\n", RELEASE))).unwrap();
        assert_eq!(response.tag.as_deref(), Some("v10.2.0"));
        assert!(response.rate_limit_until > now());
        assert_eq!(
            local_request(Some(("404 Not Found", "", ""))).unwrap().tag,
            None
        );
        assert!(local_request(Some(("200 OK", "", "{"))).is_err());
        for status in ["500 Internal Server Error", "302 Found"] {
            assert!(
                local_request(Some((status, "Location: http://127.0.0.1:1/\r\n", ""))).is_err()
            );
        }
        let error = local_request(Some(("429 Too Many Requests", "Retry-After: 1800\r\n", "")))
            .unwrap_err();
        assert!(error.rate_limit_until >= now() + 1799);
        assert!(
            local_request(None)
                .unwrap_err()
                .message
                .contains("timed out")
        );
    }

    #[test]
    fn reports_resolution_and_connection_failures() {
        use ureq::unversioned::{
            resolver::{ResolvedSocketAddrs, Resolver},
            transport::NextTimeout,
        };
        #[derive(Debug)]
        struct FailedDns;
        impl Resolver for FailedDns {
            fn resolve(
                &self,
                _: &ureq::http::Uri,
                _: &ureq::config::Config,
                _: NextTimeout,
            ) -> std::result::Result<ResolvedSocketAddrs, ureq::Error> {
                Err(ureq::Error::HostNotFound)
            }
        }
        let config = ureq::Agent::config_builder().proxy(None).build();
        let agent = ureq::Agent::with_parts(
            config,
            ureq::unversioned::transport::DefaultConnector::default(),
            FailedDns,
        );
        assert!(
            request(&agent, ENDPOINT)
                .unwrap_err()
                .message
                .contains("resolve")
        );

        let socket = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = socket.local_addr().unwrap();
        drop(socket);
        assert!(
            request(
                &test_agent(Duration::from_secs(1)),
                &format!("http://{address}/")
            )
            .is_err()
        );
    }
}
