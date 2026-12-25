use std::{
    fs::{self, OpenOptions},
    io::{ErrorKind, Read, Write},
    path::Path,
    sync::mpsc,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};

use crate::{Result, WhyChangedError, platform};

#[cfg(target_os = "macos")]
#[path = "key_store/macos.rs"]
mod native;
#[cfg(windows)]
#[path = "key_store/windows.rs"]
mod native;
#[cfg(target_os = "linux")]
#[path = "key_store/linux.rs"]
mod native;
#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
mod native {
    use super::*;
    pub fn read(_: &str) -> Result<Option<Key>> {
        Err(WhyChangedError::Key(
            "this platform has no supported credential store",
        ))
    }
    pub fn create(_: &str, _: &Key) -> Result<()> {
        Err(WhyChangedError::Key(
            "this platform has no supported credential store",
        ))
    }
}

pub(crate) type Key = [u8; 32];
pub(crate) const KEY_FILE: &str = "fingerprint.key";
const NATIVE_MARKER: &str = "fingerprint.native";
const DEADLINE: Duration = Duration::from_millis(900);
const SERVICE: &str = "org.tigerworksoss.whychanged";
const CHECK_MESSAGE: &[u8] = b"WhyChanged native key identity v1";

#[derive(Serialize, Deserialize)]
struct NativeKey {
    account: String,
    check: String,
}

trait NativeStore: Send + 'static {
    fn read(&self, account: &str) -> Result<Option<Key>>;
    fn create(&self, account: &str, key: &Key) -> Result<()>;
}

struct SystemStore;

impl NativeStore for SystemStore {
    fn read(&self, account: &str) -> Result<Option<Key>> {
        native::read(account)
    }

    fn create(&self, account: &str, key: &Key) -> Result<()> {
        native::create(account, key)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Operation {
    Load { select_file: bool },
    Migrate,
    RestoreFile,
}

pub(crate) fn load(dir: &Path) -> Result<Key> {
    let select_file = match std::env::var_os("WHICHANGED_KEY_BACKEND").as_deref() {
        None => false,
        Some(value) if value == "file" => true,
        Some(_) => {
            return Err(WhyChangedError::Key(
                "WHICHANGED_KEY_BACKEND must be file or unset",
            ));
        }
    };
    access(dir, Operation::Load { select_file })
}

pub(crate) fn migrate(dir: &Path) -> Result<()> {
    access(dir, Operation::Migrate).map(|_| ())
}

pub(crate) fn restore_file(dir: &Path) -> Result<()> {
    access(dir, Operation::RestoreFile).map(|_| ())
}

fn access(dir: &Path, operation: Operation) -> Result<Key> {
    // Opt-in test builds allow end-to-end fixtures without talking to the user's credential store.
    #[cfg(all(debug_assertions, feature = "test-key-store"))]
    if let Ok(fixture) = std::env::var("WHICHANGED_TEST_KEY_STORE") {
        return bounded(dir, operation, Fixture(fixture));
    }
    bounded(dir, operation, SystemStore)
}

fn bounded(dir: &Path, operation: Operation, store: impl NativeStore) -> Result<Key> {
    let dir = dir.to_owned();
    let deadline = Instant::now() + DEADLINE;
    let (send, receive) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("whychanged-key-store".into())
        .spawn(move || {
            let result = access_locked(&dir, operation, &store, deadline);
            let _ = send.send(result.map_err(|error| match error {
                WhyChangedError::Key(_) => error,
                _ => WhyChangedError::Key("could not access fingerprint key storage"),
            }));
        })
        .map_err(|_| WhyChangedError::Key("could not start secure key access"))?;
    receive
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .map_err(|_| WhyChangedError::Key("secure key access timed out"))?
}

fn check_deadline(deadline: Instant) -> Result<()> {
    if Instant::now() >= deadline {
        return Err(WhyChangedError::Key("secure key access timed out"));
    }
    Ok(())
}

fn access_locked(
    dir: &Path,
    operation: Operation,
    store: &impl NativeStore,
    deadline: Instant,
) -> Result<Key> {
    platform::secure_dir(dir)?;
    let dir = dir.canonicalize()?;
    let lock = private_open(true).open(dir.join("fingerprint.lock"))?;
    loop {
        match fs2::FileExt::try_lock_exclusive(&lock) {
            Ok(()) => break,
            Err(error) if error.raw_os_error() == fs2::lock_contended_error().raw_os_error() => {
                check_deadline(deadline)?;
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => return Err(error.into()),
        }
    }
    check_deadline(deadline)?;

    let marker_path = dir.join(NATIVE_MARKER);
    let file_path = dir.join(KEY_FILE);
    if let Some(bytes) = read_private(&marker_path, 512)? {
        let marker: NativeKey = serde_json::from_slice(&bytes)?;
        let key = store.read(&marker.account)?.ok_or(WhyChangedError::Key(
            "the installed credential is missing; restore it to resume capture",
        ))?;
        if marker.check != key_check(&key) {
            return Err(WhyChangedError::Key(
                "the installed credential has changed; restore the original key",
            ));
        }
        match operation {
            Operation::Migrate => finish_migration(&dir, &file_path, &key, deadline)?,
            Operation::RestoreFile => {
                if !matching_file(&file_path, &key)? {
                    check_deadline(deadline)?;
                    persist_private(&file_path, &key, deadline)?;
                }
            }
            Operation::Load { .. } => {}
        }
        return Ok(key);
    }

    let file_key = read_private(&file_path, 32)?.map(decode_key).transpose()?;
    let source = match (file_key, operation) {
        (Some(key), Operation::Load { .. }) => return Ok(key),
        (Some(key), Operation::Migrate) => Some(key),
        (None, Operation::Load { .. }) => None,
        (None, Operation::Migrate) => {
            return Err(WhyChangedError::Key("no private file key to migrate"));
        }
        (_, Operation::RestoreFile) => {
            return Err(WhyChangedError::Key(
                "no installed native credential to copy",
            ));
        }
    };

    if source.is_none() && contains_history(&dir)? {
        return Err(WhyChangedError::Key(
            "the original key is missing; restore it before recording again",
        ));
    }
    let select_file = operation == (Operation::Load { select_file: true })
        || (matches!(operation, Operation::Load { .. })
            && !cfg!(any(target_os = "macos", target_os = "linux", windows)));
    if select_file {
        let key = random_key()?;
        check_deadline(deadline)?;
        persist_private(&file_path, &key, deadline)?;
        return Ok(key);
    }

    // A stable account lets a retry find a credential written before a crash.
    let account = blake3::hash(dir.as_os_str().as_encoded_bytes())
        .to_hex()
        .to_string();
    let key = match store.read(&account)? {
        Some(key) => key,
        None => {
            let key = match source {
                Some(key) => key,
                None => random_key()?,
            };
            check_deadline(deadline)?;
            store.create(&account, &key)?;
            key
        }
    };
    if source.is_some_and(|original| original != key) || store.read(&account)? != Some(key) {
        return Err(WhyChangedError::Key(
            "native credential verification failed",
        ));
    }

    check_deadline(deadline)?;
    let marker = NativeKey {
        account,
        check: key_check(&key),
    };
    persist_private(&marker_path, &serde_json::to_vec(&marker)?, deadline)?;
    if operation == Operation::Migrate {
        finish_migration(&dir, &file_path, &key, deadline)?;
    }
    Ok(key)
}

fn finish_migration(dir: &Path, file_path: &Path, key: &Key, deadline: Instant) -> Result<()> {
    // Sync the committed marker before removing the rollback copy, including on a retry.
    sync_directory(dir)?;
    if matching_file(file_path, key)? {
        check_deadline(deadline)?;
        fs::remove_file(file_path)?;
        sync_directory(dir)?;
    }
    Ok(())
}

fn matching_file(path: &Path, key: &Key) -> Result<bool> {
    match read_private(path, 32)?.map(decode_key).transpose()? {
        None => Ok(false),
        Some(existing) if existing == *key => Ok(true),
        Some(_) => Err(WhyChangedError::Key(
            "the remaining file has a different key",
        )),
    }
}

fn contains_history(dir: &Path) -> Result<bool> {
    let path = dir.join("whychanged.sqlite3");
    match fs::symlink_metadata(&path) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
        result => {
            result?;
        }
    }
    let conn = rusqlite::Connection::open_with_flags(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    let has_executions: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='executions' AND type='table')",
        [],
        |row| row.get(0),
    )?;
    Ok(has_executions
        && conn.query_row("SELECT EXISTS(SELECT 1 FROM executions)", [], |row| {
            row.get(0)
        })?)
}

fn random_key() -> Result<Key> {
    let mut key = [0; 32];
    getrandom::fill(&mut key)
        .map_err(|_| WhyChangedError::Key("secure random generation failed"))?;
    Ok(key)
}

fn decode_key(bytes: Vec<u8>) -> Result<Key> {
    bytes
        .try_into()
        .map_err(|_| WhyChangedError::Key("fingerprint key has an invalid length"))
}

pub(crate) fn key_check(key: &Key) -> String {
    blake3::keyed_hash(key, CHECK_MESSAGE).to_hex().to_string()
}

fn private_open(create: bool) -> OpenOptions {
    let mut options = OpenOptions::new();
    options.read(true).write(create).create(create);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_OPEN_REPARSE_POINT
        options.custom_flags(0x0020_0000);
    }
    options
}

fn read_private(path: &Path, max: usize) -> Result<Option<Vec<u8>>> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => {}
        Ok(_) => return Err(WhyChangedError::Key("key storage is not a regular file")),
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    }
    let file = private_open(false).open(path)?;
    if !file.metadata()?.is_file() {
        return Err(WhyChangedError::Key("key storage is not a regular file"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    let mut bytes = Vec::with_capacity(max);
    file.take(max as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > max {
        return Err(WhyChangedError::Key("invalid fingerprint key storage"));
    }
    Ok(Some(bytes))
}

fn persist_private(path: &Path, bytes: &[u8], deadline: Instant) -> Result<()> {
    let dir = path.parent().expect("key path has a parent");
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    check_deadline(deadline)?;
    #[cfg(not(windows))]
    temp.persist_noclobber(path).map_err(|error| error.error)?;
    #[cfg(windows)]
    native::persist_file(temp, path)?;
    sync_directory(dir)
}

fn sync_directory(_dir: &Path) -> Result<()> {
    #[cfg(unix)]
    fs::File::open(_dir)?.sync_all()?;
    Ok(())
}

#[cfg(all(debug_assertions, feature = "test-key-store"))]
struct Fixture(String);

#[cfg(all(debug_assertions, feature = "test-key-store"))]
impl NativeStore for Fixture {
    fn read(&self, _: &str) -> Result<Option<Key>> {
        match self.0.as_str() {
            "ready" => Ok(Some([42; 32])),
            "unavailable" => Err(WhyChangedError::Key("credential store unavailable")),
            "denied" => Err(WhyChangedError::Key("credential access denied")),
            "cancelled" => Err(WhyChangedError::Key("credential access cancelled")),
            "interaction" => Err(WhyChangedError::Key(
                "credential store is locked or requires interaction",
            )),
            "timeout" => {
                std::thread::sleep(Duration::from_secs(10));
                Ok(Some([42; 32]))
            }
            _ => Err(WhyChangedError::Key("unknown test credential store")),
        }
    }

    fn create(&self, _: &str, _: &Key) -> Result<()> {
        panic!("fixture must never create a replacement credential");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Default)]
    struct FakeStore(Arc<Mutex<FakeState>>);

    #[derive(Default)]
    struct FakeState {
        key: Option<Key>,
        writes: usize,
        deny_after_write: bool,
    }

    impl NativeStore for FakeStore {
        fn read(&self, _: &str) -> Result<Option<Key>> {
            let state = self.0.lock().unwrap();
            if state.writes > 0 && state.deny_after_write {
                return Err(WhyChangedError::Key("credential access denied"));
            }
            Ok(state.key)
        }

        fn create(&self, _: &str, key: &Key) -> Result<()> {
            let mut state = self.0.lock().unwrap();
            assert!(state.key.replace(*key).is_none());
            state.writes += 1;
            Ok(())
        }
    }

    #[test]
    fn new_native_identity_is_sticky_and_rejects_missing_or_changed_credentials() {
        let dir = tempfile::tempdir().unwrap();
        let store = FakeStore::default();
        let key = bounded(
            dir.path(),
            Operation::Load { select_file: false },
            store.clone(),
        )
        .unwrap();
        assert_eq!(
            bounded(
                dir.path(),
                Operation::Load { select_file: true },
                store.clone()
            )
            .unwrap(),
            key
        );
        assert!(!dir.path().join(KEY_FILE).exists());
        for credential in [None, Some([3; 32])] {
            store.0.lock().unwrap().key = credential;
            assert!(
                bounded(
                    dir.path(),
                    Operation::Load { select_file: true },
                    store.clone()
                )
                .is_err()
            );
            assert!(!dir.path().join(KEY_FILE).exists());
        }
        assert_eq!(store.0.lock().unwrap().writes, 1);
    }

    #[test]
    fn migration_reuses_legacy_key_and_recovers_on_either_side_of_commit() {
        let dir = tempfile::tempdir().unwrap();
        let store = FakeStore::default();
        let key = [42; 32];
        let file = dir.path().join(KEY_FILE);
        fs::write(&file, key).unwrap();
        store.0.lock().unwrap().deny_after_write = true;

        assert!(bounded(dir.path(), Operation::Migrate, store.clone()).is_err());
        assert!(!dir.path().join(NATIVE_MARKER).exists());
        assert_eq!(
            bounded(
                dir.path(),
                Operation::Load { select_file: false },
                store.clone()
            )
            .unwrap(),
            key
        );
        assert_eq!(fs::read(&file).unwrap(), key);

        store.0.lock().unwrap().deny_after_write = false;
        assert_eq!(
            bounded(dir.path(), Operation::Migrate, store.clone()).unwrap(),
            key
        );
        assert!(dir.path().join(NATIVE_MARKER).is_file());
        assert!(!file.exists());

        // Prepare a downgrade. The old version can open the same key, and the new
        // version must still use native storage if both copies are present.
        bounded(dir.path(), Operation::RestoreFile, store.clone()).unwrap();
        assert_eq!(fs::read(&file).unwrap(), key);

        // Both files also describe a crash after commit and before unlink.
        store.0.lock().unwrap().deny_after_write = true;
        assert!(
            bounded(
                dir.path(),
                Operation::Load { select_file: true },
                store.clone()
            )
            .is_err()
        );
        assert_eq!(fs::read(&file).unwrap(), key);
        store.0.lock().unwrap().deny_after_write = false;
        assert_eq!(
            bounded(dir.path(), Operation::Migrate, store.clone()).unwrap(),
            key
        );
        assert!(!file.exists());
        assert_eq!(store.0.lock().unwrap().writes, 1);
    }

    #[test]
    fn explicitly_selected_file_backend_publishes_one_private_key() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("history");
        let store = FakeStore::default();
        let key = bounded(&dir, Operation::Load { select_file: true }, store.clone()).unwrap();
        assert_eq!(fs::read(dir.join(KEY_FILE)).unwrap(), key);
        assert_eq!(
            bounded(&dir, Operation::Load { select_file: false }, store.clone()).unwrap(),
            key
        );
        assert_eq!(store.0.lock().unwrap().writes, 0);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
                0o700
            );
            assert_eq!(
                fs::metadata(dir.join(KEY_FILE))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn file_backend_refuses_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("target");
        fs::write(&target, [0u8; 32]).unwrap();
        std::os::unix::fs::symlink(&target, dir.path().join(KEY_FILE)).unwrap();
        assert!(
            bounded(
                dir.path(),
                Operation::Load { select_file: true },
                FakeStore::default()
            )
            .is_err()
        );
    }
}
