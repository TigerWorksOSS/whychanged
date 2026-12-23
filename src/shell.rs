use crate::{
    Result, WhyChangedError, privacy, project, snapshot,
    storage::{NewExecution, Storage},
};
use serde::{Deserialize, Serialize};
use std::{fmt::Write as _, io::Read};

#[derive(Serialize, Deserialize)]
struct Pending {
    project: project::Project,
    command_key: String,
    command_label: String,
    cwd_key: String,
    state: snapshot::SnapshotState,
    started_at: i64,
    started_ms: u128,
}

fn label(text: &str) -> Option<String> {
    if text.contains(['\n', '\r', ';', '|', '`'])
        || text.contains("&&")
        || text.contains("||")
        || text.contains("$(")
        || text.contains('>')
        || text.contains('<')
        || text.contains('&')
    {
        return None;
    }
    let mut words = text.split_whitespace();
    let mut first = words.next()?;
    if first == "command" {
        first = words.next()?;
    }
    let name = first.rsplit('/').next()?.trim_matches(['\'', '"']);
    allowed_command(name).then(|| name.to_owned())
}

pub fn begin() -> Result<String> {
    begin_with_validation(label)
}

pub fn begin_fish() -> Result<String> {
    begin_with_validation(fish_label)
}

fn allowed_command(name: &str) -> bool {
    matches!(
        name,
        "cargo"
            | "npm"
            | "pnpm"
            | "yarn"
            | "git"
            | "python"
            | "python3"
            | "go"
            | "make"
            | "cmake"
            | "gradle"
            | "mvn"
            | "pytest"
            | "uv"
            | "bun"
            | "just"
    )
}

fn fish_label(text: &str) -> Option<String> {
    if text.is_empty()
        || !text.bytes().all(|byte| {
            byte.is_ascii_alphanumeric()
                || matches!(
                    byte,
                    b'_' | b'.' | b'/' | b':' | b'=' | b'+' | b',' | b'-' | b' ' | b'\t'
                )
        })
    {
        return None;
    }
    let word = text.split_ascii_whitespace().next()?;
    if word.contains('=') {
        return None;
    }
    let name = word.rsplit('/').next()?;
    allowed_command(name).then(|| name.to_owned())
}

fn begin_with_validation(validate: fn(&str) -> Option<String>) -> Result<String> {
    let mut text = String::new();
    std::io::stdin().take(65_537).read_to_string(&mut text)?;
    if text.len() > 65_536 {
        return Err(WhyChangedError::Message(
            "shell command exceeds tracking limit".into(),
        ));
    }
    let label = validate(&text)
        .ok_or_else(|| WhyChangedError::Message("command is not eligible".into()))?;
    let cwd = std::env::current_dir()?;
    let p = project::discover(&cwd)?;
    if !project::automatic_enabled(&p.root) {
        return Err(WhyChangedError::Message(
            "automatic tracking disabled".into(),
        ));
    }
    let storage = Storage::open_default()?;
    let key = privacy::fingerprint(&storage.key, text.as_bytes());
    let cwd_key = privacy::cwd_fingerprint(&storage.key, &p.relative_cwd);
    let state = snapshot::capture(&p, &storage.key);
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
        project: p,
        command_key: key,
        command_label: label,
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
    let mut storage = Storage::open_default()?;
    let path = storage.data_dir().join("pending").join(id);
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
    let pending: Pending = serde_json::from_reader(pending_file.open(&path)?)?;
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
    std::fs::remove_file(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn allowlist_uses_only_the_leading_simple_command() {
        assert_eq!(label("cargo test -- --nocapture"), Some("cargo".into()));
        assert_eq!(label("/usr/bin/cargo test"), Some("cargo".into()));
        assert_eq!(label("../tools/cargo test"), Some("cargo".into()));
        assert_eq!(label("command /usr/bin/cargo test"), Some("cargo".into()));
        assert_eq!(label("command  /usr/bin/cargo test"), Some("cargo".into()));
        assert_eq!(label("/usr/bin/'cargo' test"), Some("cargo".into()));
        assert_eq!(label("command cargo & echo x"), None);
        assert_eq!(label("/usr/bin/curl https://example.test"), None);
        assert_eq!(label("git status | cat"), None);
        assert_eq!(label("echo hi; cargo test"), None);
        assert_eq!(label("env cargo test"), None);
        assert_eq!(label("FOO=bar cargo test"), None);
        assert_eq!(label("curl https://example.test"), None);
    }

    #[test]
    fn fish_identity_accepts_only_literal_simple_command_lines() {
        assert_eq!(
            fish_label("cargo test -- --nocapture"),
            Some("cargo".into())
        );
        assert_eq!(fish_label("/usr/bin/cargo test"), Some("cargo".into()));
        assert_eq!(fish_label("cargo --config FOO=bar"), Some("cargo".into()));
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
            "function cargo",
        ] {
            assert_eq!(fish_label(unsupported), None, "accepted {unsupported:?}");
        }
    }
}
