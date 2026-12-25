use std::{io::Read, path::Path};

use hmac::{Hmac, Mac};
use sha2::Sha256;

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
    fingerprint(key, relative_path.as_os_str().as_encoded_bytes())
}

pub fn selected_env_fingerprints(key: &[u8; 32]) -> std::collections::BTreeMap<String, String> {
    std::env::vars_os()
        .filter_map(|(name, value)| {
            let name = name.to_str()?;
            let canonical = tracked_env_name(name)?;
            if is_sensitive_name(name) {
                return None;
            }
            Some((
                canonical.to_owned(),
                environment_fingerprint(key, canonical, &value),
            ))
        })
        .collect()
}

pub(crate) fn selected_env_fingerprints_with_inputs(
    key: &[u8; 32],
    additional: &[String],
) -> std::collections::BTreeMap<String, String> {
    let mut fingerprints = selected_env_fingerprints(key);
    for name in additional.iter().filter(|name| !is_sensitive_name(name)) {
        let canonical = if cfg!(windows) {
            name.to_ascii_uppercase()
        } else {
            name.clone()
        };
        if let std::collections::btree_map::Entry::Vacant(entry) = fingerprints.entry(canonical) {
            if let Some(value) = std::env::var_os(name) {
                let digest = environment_fingerprint(key, entry.key(), &value);
                entry.insert(digest);
            }
        }
    }
    fingerprints
}

const ENVIRONMENT_DOMAIN: &[u8] = b"WhyChanged/environment/v1\0";

fn environment_fingerprint(key: &[u8; 32], name: &str, value: &std::ffi::OsStr) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC accepts a 32-byte key");
    encode_environment(name, value.as_encoded_bytes(), |bytes| mac.update(bytes));
    format!("hmac-sha256-v1:{:x}", mac.finalize().into_bytes())
}

fn encode_environment(name: &str, value: &[u8], mut write: impl FnMut(&[u8])) {
    write(ENVIRONMENT_DOMAIN);
    for field in [name.as_bytes(), value] {
        write(&(field.len() as u64).to_be_bytes());
        write(field);
    }
}

pub(crate) fn environment_fingerprint_format(fingerprint: &str) -> &str {
    fingerprint
        .split_once(':')
        .map_or("legacy", |(format, _)| format)
}

fn tracked_env_name(name: &str) -> Option<&'static str> {
    tracked_env_name_with_case(name, cfg!(windows))
}

fn tracked_env_name_with_case(name: &str, case_insensitive: bool) -> Option<&'static str> {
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
    TRACKED.iter().copied().find(|tracked| {
        if case_insensitive {
            tracked.eq_ignore_ascii_case(name)
        } else {
            *tracked == name
        }
    })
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

    #[cfg(unix)]
    #[test]
    fn working_directory_fingerprints_distinguish_non_utf8_paths() {
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

        let key = [9u8; 32];
        let first = Path::new(OsStr::from_bytes(b"src/\x80"));
        let second = Path::new(OsStr::from_bytes(b"src/\x81"));
        assert_ne!(cwd_fingerprint(&key, first), cwd_fingerprint(&key, second));
    }

    #[test]
    fn environment_encoding_has_versioned_domain_and_unambiguous_lengths() {
        let encode = |name, value: &[u8]| {
            let mut bytes = Vec::new();
            encode_environment(name, value, |field| bytes.extend_from_slice(field));
            bytes
        };
        assert_eq!(
            encode("AB", b"C"),
            b"WhyChanged/environment/v1\0\0\0\0\0\0\0\0\x02AB\0\0\0\0\0\0\0\x01C"
        );
        assert_ne!(encode("AB", b"C"), encode("A", b"BC"));
        assert_ne!(encode("A", b""), encode("A", b"\0"));
        assert_ne!(encode("A", b"B\0C"), encode("AB", b"\0C"));
        assert!(encode("A", b"\x80").ends_with(b"\x01\x80"));
    }

    #[cfg(unix)]
    #[test]
    fn environment_value_fingerprints_distinguish_non_utf8_values() {
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

        let key = [10u8; 32];
        let first = OsStr::from_bytes(b"/opt/tool-\x80");
        let second = OsStr::from_bytes(b"/opt/tool-\x81");
        assert_ne!(
            environment_fingerprint(&key, "PATH", first),
            environment_fingerprint(&key, "PATH", second)
        );
    }

    #[test]
    fn sensitive_environment_names_are_excluded() {
        assert!(is_sensitive_name("DATABASE_PASSWORD"));
        assert!(is_sensitive_name("AWS_SECRET_ACCESS_KEY"));
        assert!(!is_sensitive_name("LANG"));
    }

    #[test]
    fn selected_environment_fingerprints_are_repeatable_for_unchanged_environment() {
        let key = [11u8; 32];

        let first = selected_env_fingerprints(&key);
        let second = selected_env_fingerprints(&key);

        assert_eq!(first, second);
    }

    #[test]
    fn tracked_environment_names_are_canonicalized_case_insensitively() {
        assert_eq!(tracked_env_name_with_case("Path", true), Some("PATH"));
        assert_eq!(
            tracked_env_name_with_case("java_home", true),
            Some("JAVA_HOME")
        );
        assert_eq!(tracked_env_name_with_case("PATH", false), Some("PATH"));
        assert_eq!(tracked_env_name_with_case("Path", false), None);
        assert_eq!(tracked_env_name_with_case("user_profile", true), None);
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
