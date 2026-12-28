use std::{fmt::Write as _, path::Path};

use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

pub fn fingerprint(key: &[u8; 32], input: &[u8]) -> String {
    blake3::keyed_hash(key, input).to_hex().to_string()
}

pub fn command_fingerprint(key: &[u8; 32], argv: &[std::ffi::OsString]) -> String {
    let mut hasher = blake3::Hasher::new_keyed(key);
    for (index, part) in argv.iter().enumerate() {
        if index != 0 {
            hasher.update(&[0]);
        }
        hasher.update(part.as_encoded_bytes());
    }
    hasher.finalize().to_hex().to_string()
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
    let digest = mac.finalize().into_bytes();
    let mut encoded = String::with_capacity(digest.len() * 2);
    for byte in digest {
        write!(&mut encoded, "{byte:02x}").expect("writing to a String cannot fail");
    }
    format!("hmac-sha256-v1:{encoded}")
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
    const MARKERS: &[&str] = &[
        "SECRET",
        "TOKEN",
        "PASSWORD",
        "PASSWD",
        "CREDENTIAL",
        "PRIVATE_KEY",
        "API_KEY",
    ];
    if name.is_ascii() {
        let bytes = name.as_bytes();
        return MARKERS.iter().any(|marker| {
            let marker = marker.as_bytes();
            bytes
                .windows(marker.len())
                .any(|window| window.eq_ignore_ascii_case(marker))
        });
    }
    let upper = name.to_uppercase();
    MARKERS.iter().any(|marker| upper.contains(marker))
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
        assert!(is_sensitive_name("pa\u{017f}\u{017f}word"));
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
