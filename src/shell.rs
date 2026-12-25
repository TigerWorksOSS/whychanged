use crate::{
    Result, WhyChangedError, privacy, project, snapshot,
    storage::{NewExecution, Storage},
};
use serde::{Deserialize, Serialize};
use std::{fmt::Write as _, io::Read};

#[derive(Serialize, Deserialize)]
struct Pending {
    #[serde(default)]
    key_check: Option<String>,
    project: project::Project,
    command_key: String,
    command_label: String,
    cwd_key: String,
    state: snapshot::SnapshotState,
    started_at: i64,
    started_ms: u128,
}

fn executable(text: &str) -> std::result::Result<&str, &'static str> {
    if text.contains(['\n', '\r', ';', '|', '`'])
        || text.contains("&&")
        || text.contains("||")
        || text.contains("$(")
        || text.contains('>')
        || text.contains('<')
        || text.contains('&')
    {
        return Err("command contains unsupported shell syntax");
    }
    // Zsh's preexec hook receives the command line as typed, including any
    // leading whitespace. Strip quotes before taking the path basename so a
    // quoted absolute executable ("/usr/bin/git") resolves like git.
    let mut words = text.split_whitespace();
    let mut first = words.next().ok_or("no command provided")?;
    if first == "command" {
        first = words.next().ok_or("command wrapper has no executable")?;
    }
    if first
        .split_once('=')
        .is_some_and(|(prefix, _)| !prefix.contains('/'))
    {
        return Err("leading variable assignments are unsupported");
    }
    let first = first.trim_matches(['\'', '"']);
    Ok(first
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .trim_matches(['\'', '"']))
}

pub fn begin() -> Result<String> {
    begin_with_validation(executable)
}

pub fn begin_fish() -> Result<String> {
    begin_with_validation(fish_executable)
}

fn fish_executable(text: &str) -> std::result::Result<&str, &'static str> {
    if !text.bytes().all(|byte| {
        byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'_' | b'.' | b'/' | b':' | b'=' | b'+' | b',' | b'-' | b' ' | b'\t'
            )
    }) {
        return Err("Fish tracking requires a literal simple command");
    }
    let word = text
        .split_ascii_whitespace()
        .next()
        .ok_or("no command provided")?;
    if word.contains('=') {
        return Err("leading variable assignments are unsupported");
    }
    Ok(word.rsplit('/').next().unwrap_or_default())
}

fn require_allowed(name: &str, commands: &[String]) -> Result<()> {
    if commands.iter().any(|command| command == name) {
        return Ok(());
    }
    Err(WhyChangedError::Message(
        "command executable is outside the tracking allowlist".into(),
    ))
}

type Validate = fn(&str) -> std::result::Result<&str, &'static str>;

fn read_command() -> Result<String> {
    let mut bytes = Vec::new();
    std::io::stdin().take(65_537).read_to_end(&mut bytes)?;
    if bytes.len() > 65_536 {
        return Err(WhyChangedError::Message(
            "shell command exceeds tracking limit".into(),
        ));
    }
    String::from_utf8(bytes)
        .map_err(|_| WhyChangedError::Message("shell command must be UTF-8".into()))
}

fn tracking_project(name: &str) -> Result<project::Project> {
    let cwd = std::env::current_dir()?;
    let p = project::discover(&cwd)?;
    require_allowed(name, &project::tracking_commands(&p.root)?)?;
    if !project::automatic_enabled(&p.root) {
        return Err(WhyChangedError::Message(
            "automatic tracking disabled".into(),
        ));
    }
    Ok(p)
}

pub fn check(fish: bool) -> Result<()> {
    let text = read_command()?;
    let validate = if fish { fish_executable } else { executable };
    let name = validate(&text).map_err(|reason| WhyChangedError::Message(reason.into()))?;
    tracking_project(name)?;
    Ok(())
}

fn begin_with_validation(validate: Validate) -> Result<String> {
    let text = read_command()?;
    let label = validate(&text).map_err(|reason| WhyChangedError::Message(reason.into()))?;
    let p = tracking_project(label)?;
    let storage = Storage::open_default()?;
    let key = privacy::fingerprint(storage.key(), text.as_bytes());
    let cwd_key = privacy::cwd_fingerprint(storage.key(), &p.relative_cwd);
    let state = snapshot::capture(&p, storage.key());
    let dir = storage.data_dir().join("pending");
    crate::platform::secure_dir(&dir)?;
    // A shell killed before precmd leaves no usable result; discard stale records.
    if let Ok(entries) = std::fs::read_dir(&dir) {
        let cutoff = std::time::SystemTime::now() - std::time::Duration::from_secs(7 * 24 * 3600);
        for entry in entries.flatten() {
            if entry
                .metadata()
                .is_ok_and(|m| m.modified().is_ok_and(|t| t < cutoff))
            {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    let mut id = [0u8; 24];
    getrandom::fill(&mut id).map_err(|e| WhyChangedError::Message(e.to_string()))?;
    let mut encoded_id = String::with_capacity(id.len() * 2);
    for byte in id {
        write!(&mut encoded_id, "{byte:02x}").expect("writing to a String cannot fail");
    }
    let id = encoded_id;
    let started_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let pending = Pending {
        key_check: Some(crate::key_store::key_check(storage.key())),
        project: p,
        command_key: key,
        command_label: label.to_owned(),
        cwd_key,
        state,
        started_at: snapshot::now_epoch_seconds(),
        started_ms,
    };
    let path = dir.join(&id);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = options.open(path)?;
    serde_json::to_writer(&mut file, &pending)?;
    file.sync_all()?;
    Ok(id)
}

pub fn finish(id: &str, exit: i32) -> Result<()> {
    if id.len() != 48 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(WhyChangedError::Message(
            "invalid pending execution id".into(),
        ));
    }
    let path = crate::platform::data_dir()?.join("pending").join(id);
    // Claim the pending record before reading or saving it. `rename` is atomic
    // within the pending directory, so only one concurrent finish can claim
    // the source path.
    let claimed_path = path.with_extension("finishing");
    std::fs::rename(&path, &claimed_path)?;
    let result = finish_claimed(&claimed_path, exit);
    match result {
        Ok(()) => {
            // The execution is durable at this point. A failed cleanup must
            // not invite a retry that would record it a second time.
            let _ = std::fs::remove_file(claimed_path);
            Ok(())
        }
        Err(error) => {
            // Preserve retryability for failures before the execution was
            // committed. If another record now occupies the original name,
            // leave the claimed record for manual recovery rather than
            // replacing it.
            let _ = std::fs::rename(claimed_path, path);
            Err(error)
        }
    }
}

fn finish_claimed(path: &std::path::Path, exit: i32) -> Result<()> {
    let meta = std::fs::symlink_metadata(&path)?;
    if !meta.file_type().is_file() {
        return Err(WhyChangedError::Message(
            "unsafe pending execution record".into(),
        ));
    }
    let mut pending_file = std::fs::OpenOptions::new();
    pending_file.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        pending_file.custom_flags(libc::O_NOFOLLOW);
    }
    let pending: Pending = serde_json::from_reader(pending_file.open(path)?)?;
    let mut storage = match Storage::open_default() {
        Ok(storage) => storage,
        Err(error @ WhyChangedError::Key(_)) => {
            return Err(error);
        }
        Err(error) => return Err(error),
    };
    // A changed credential must not mix two keys in one snapshot record.
    if pending.key_check.as_deref() != Some(&crate::key_store::key_check(storage.key())) {
        return Err(WhyChangedError::Key(
            "pending capture belongs to a different key or older hook",
        ));
    }
    let duration = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    storage.save_execution(
        &pending.project,
        NewExecution {
            command_key: &pending.command_key,
            command_label: &pending.command_label,
            cwd_key: &pending.cwd_key,
            state: &pending.state,
            duration_ms: duration.saturating_sub(pending.started_ms) as u64,
            exit_code: Some(exit),
            started_at: pending.started_at,
        },
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn label(text: &str) -> Result<String> {
        let name = executable(text).map_err(|reason| WhyChangedError::Message(reason.into()))?;
        require_allowed(name, &project::default_tracking_commands())?;
        Ok(name.to_owned())
    }

    #[test]
    fn allowlist_uses_only_the_leading_simple_command() {
        assert_eq!(label("  git --version").unwrap(), "git");
        assert_eq!(label("\t/usr/bin/git --version").unwrap(), "git");
        assert_eq!(label("\"/usr/bin/git\" --version").unwrap(), "git");
        assert_eq!(label("'/usr/bin/git' --version").unwrap(), "git");
        assert_eq!(label("cargo test -- --nocapture").unwrap(), "cargo");
        assert_eq!(label("/usr/bin/cargo test").unwrap(), "cargo");
        assert_eq!(label("../tools/cargo test").unwrap(), "cargo");
        assert_eq!(label("command /usr/bin/cargo test").unwrap(), "cargo");
        assert_eq!(label("command  /usr/bin/cargo test").unwrap(), "cargo");
        assert_eq!(label("/usr/bin/'cargo' test").unwrap(), "cargo");
        assert!(label("command cargo & echo x").is_err());
        assert!(label("/usr/bin/curl https://example.test").is_err());
        assert!(label("git status | cat").is_err());
        assert!(label("echo hi; cargo test").is_err());
        assert!(label("env cargo test").is_err());
        assert!(label("FOO=bar cargo test").is_err());
        assert!(label("curl https://example.test").is_err());
    }

    #[test]
    fn fish_identity_accepts_only_literal_simple_command_lines() {
        assert_eq!(fish_executable("cargo test -- --nocapture"), Ok("cargo"));
        assert_eq!(fish_executable("/usr/bin/cargo test"), Ok("cargo"));
        assert_eq!(fish_executable("cargo --config FOO=bar"), Ok("cargo"));
        for unsupported in [
            "FOO=/usr/bin/git status",
            "cargo test | cat",
            "cargo test; false",
            "cargo test && false",
            "cargo test\n-- --nocapture",
            "cargo test $(echo unsafe)",
            "cargo test (echo unsafe)",
            "cargo test $TARGET",
            "cargo test *.rs",
            "cargo 'test suite'",
            "cargo test > output.log",
            "cargo\\ test",
            "cargo test &",
        ] {
            assert!(
                fish_executable(unsupported).is_err(),
                "accepted {unsupported:?}"
            );
        }
    }
}
