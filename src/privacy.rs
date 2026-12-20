use std::{io::Read, path::Path};

use crate::{Result, WhyChangedError, platform};

pub const KEY_FILE: &str = "fingerprint.key";

pub fn load_or_create_key(data_dir: &Path) -> Result<[u8; 32]> {
    platform::secure_dir(data_dir)?;
    let path = data_dir.join(KEY_FILE);
    match read_key(&path) {
        Ok(bytes) => {
            platform::secure_file(&path)?;
            decode_key(bytes).map_err(|_| {
                WhyChangedError::Message(format!(
                    "fingerprint key at {} has an invalid length; move it aside and run doctor",
                    path.display()
                ))
            })
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let mut key = [0u8; 32];
            getrandom::fill(&mut key).map_err(|error| {
                WhyChangedError::Message(format!("secure random key generation failed: {error}"))
            })?;
            let nonce = blake3::hash(&key).to_hex().to_string();
            let temporary_path = data_dir.join(format!(
                ".fingerprint.key.{}.{}.tmp",
                std::process::id(),
                &nonce[..12]
            ));
            let result = (|| -> Result<[u8; 32]> {
                let mut options = std::fs::OpenOptions::new();
                options.write(true).create_new(true);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt;
                    options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
                }
                let mut file = options.open(&temporary_path)?;
                use std::io::Write;
                file.write_all(&key)?;
                file.sync_all()?;
                platform::secure_file(&temporary_path)?;
                match std::fs::hard_link(&temporary_path, &path) {
                    Ok(()) => Ok(key),
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                        let bytes = read_key(&path)?;
                        platform::secure_file(&path)?;
                        decode_key(bytes)
                    }
                    Err(error) => Err(error.into()),
                }
            })();
            let _ = std::fs::remove_file(temporary_path);
            result
        }
        Err(error) => Err(error.into()),
    }
}

fn read_key(path: &Path) -> std::io::Result<Vec<u8>> {
    let metadata = std::fs::symlink_metadata(path)?;
    if !metadata.file_type().is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "fingerprint key is not a regular file",
        ));
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = options.open(path)?;
    let mut bytes = Vec::with_capacity(32);
    file.by_ref().take(33).read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn decode_key(bytes: Vec<u8>) -> Result<[u8; 32]> {
    bytes
        .try_into()
        .map_err(|_| WhyChangedError::Message("fingerprint key has an invalid length".into()))
}

pub fn fingerprint(key: &[u8; 32], input: &[u8]) -> String {
    blake3::keyed_hash(key, input).to_hex().to_string()
}

pub fn command_fingerprint(key: &[u8; 32], argv: &[std::ffi::OsString]) -> String {
    let mut bytes = Vec::new();
    for (index, part) in argv.iter().enumerate() {
        if index != 0 {
            bytes.push(0);
        }
        bytes.extend_from_slice(part.as_encoded_bytes());
    }
    fingerprint(key, &bytes)
}

pub fn cwd_fingerprint(key: &[u8; 32], relative_path: &Path) -> String {
    fingerprint(key, relative_path.to_string_lossy().as_bytes())
}

pub fn selected_env_fingerprints(key: &[u8; 32]) -> std::collections::BTreeMap<String, String> {
    const TRACKED: &[&str] = &[
        "PATH",
        "SHELL",
        "LANG",
        "LC_ALL",
        "LC_CTYPE",
        "VIRTUAL_ENV",
        "CONDA_DEFAULT_ENV",
        "PYENV_VERSION",
        "NVM_DIR",
        "PNPM_HOME",
        "CARGO_HOME",
        "RUSTUP_TOOLCHAIN",
        "GOPATH",
        "GOROOT",
        "JAVA_HOME",
        "NODE_ENV",
        "COREPACK_HOME",
        "BUNDLE_GEMFILE",
    ];
    std::env::vars_os()
        .filter_map(|(name, value)| {
            let name = name.to_str()?;
            if !TRACKED.contains(&name) || is_sensitive_name(name) {
                return None;
            }
            Some((
                name.to_owned(),
                fingerprint(key, value.to_string_lossy().as_bytes()),
            ))
        })
        .collect()
}

pub fn is_sensitive_name(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    [
        "SECRET",
        "TOKEN",
        "PASSWORD",
        "PASSWD",
        "CREDENTIAL",
        "PRIVATE_KEY",
        "API_KEY",
    ]
    .iter()
    .any(|marker| upper.contains(marker))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyed_fingerprints_hide_values_and_are_stable() {
        let key = [7u8; 32];
        assert_eq!(fingerprint(&key, b"value"), fingerprint(&key, b"value"));
        assert_ne!(fingerprint(&key, b"value"), fingerprint(&key, b"other"));
        assert_ne!(
            fingerprint(&[8u8; 32], b"value"),
            fingerprint(&key, b"value")
        );
    }

    #[test]
    fn sensitive_environment_names_are_excluded() {
        assert!(is_sensitive_name("DATABASE_PASSWORD"));
        assert!(is_sensitive_name("AWS_SECRET_ACCESS_KEY"));
        assert!(!is_sensitive_name("LANG"));
    }

    #[test]
    fn key_is_created_with_expected_length() {
        let dir = tempfile::tempdir().unwrap();
        let key = load_or_create_key(dir.path()).unwrap();
        assert_eq!(key.len(), 32);
        assert_eq!(load_or_create_key(dir.path()).unwrap(), key);
    }

    #[cfg(unix)]
    #[test]
    fn fingerprint_key_is_private_at_creation() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        load_or_create_key(dir.path()).unwrap();
        assert_eq!(
            std::fs::metadata(dir.path().join(KEY_FILE))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }

    #[cfg(unix)]
    #[test]
    fn fingerprint_key_symlink_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("target");
        std::fs::write(&target, [0u8; 32]).unwrap();
        std::os::unix::fs::symlink(&target, dir.path().join(KEY_FILE)).unwrap();
        assert!(load_or_create_key(dir.path()).is_err());
    }
}
