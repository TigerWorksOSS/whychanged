use std::path::Path;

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
                environment_value_fingerprint(key, &value),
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
                entry.insert(environment_value_fingerprint(key, &value));
            }
        }
    }
    fingerprints
}

fn environment_value_fingerprint(key: &[u8; 32], value: &std::ffi::OsStr) -> String {
    fingerprint(key, value.as_encoded_bytes())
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

    #[cfg(unix)]
    #[test]
    fn environment_value_fingerprints_distinguish_non_utf8_values() {
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

        let key = [10u8; 32];
        let first = OsStr::from_bytes(b"/opt/tool-\x80");
        let second = OsStr::from_bytes(b"/opt/tool-\x81");
        assert_ne!(
            environment_value_fingerprint(&key, first),
            environment_value_fingerprint(&key, second)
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
}
