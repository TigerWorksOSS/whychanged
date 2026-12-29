use super::*;
use std::{os::windows::ffi::OsStrExt, ptr};
use windows_sys::Win32::{
    Foundation::{
        ERROR_ACCESS_DENIED, ERROR_CANCELLED, ERROR_NO_SUCH_LOGON_SESSION, ERROR_NOT_FOUND,
    },
    Security::Credentials::{
        CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredFree, CredReadW, CredWriteW,
    },
    Storage::FileSystem::{
        FILE_ATTRIBUTE_NORMAL, MOVEFILE_WRITE_THROUGH, MoveFileExW, SetFileAttributesW,
    },
};

fn target(account: &str) -> Vec<u16> {
    format!("{SERVICE}/{account}")
        .encode_utf16()
        .chain([0])
        .collect()
}

fn status_error(code: u32) -> WhyChangedError {
    WhyChangedError::Key(match code {
        ERROR_ACCESS_DENIED => "Credential Manager access denied",
        ERROR_CANCELLED => "Credential Manager access cancelled",
        ERROR_NO_SUCH_LOGON_SESSION => "Credential Manager unavailable in this logon session",
        _ => "Credential Manager unavailable",
    })
}

// These Credential Manager APIs use the current logon session without any UI.
pub(super) fn read(account: &str) -> Result<Option<Key>> {
    let target = target(account);
    let mut credential = ptr::null_mut();
    if unsafe { CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut credential) } == 0 {
        let code = std::io::Error::last_os_error()
            .raw_os_error()
            .unwrap_or_default() as u32;
        return if code == ERROR_NOT_FOUND {
            Ok(None)
        } else {
            Err(status_error(code))
        };
    }
    // A successful call owns the returned allocation until CredFree.
    let key = unsafe { copy_credential_key(credential) };
    if !credential.is_null() {
        unsafe { CredFree(credential.cast()) };
    }
    key.map(Some)
}

// A non-null credential and its blob must remain valid for the duration of this call.
unsafe fn copy_credential_key(credential: *const CREDENTIALW) -> Result<Key> {
    let invalid = || WhyChangedError::Key("invalid Credential Manager credential");
    let entry = unsafe { credential.as_ref() }.ok_or_else(invalid)?;
    if entry.CredentialBlobSize != 32 || entry.CredentialBlob.is_null() {
        return Err(invalid());
    }
    Ok(unsafe { entry.CredentialBlob.cast::<Key>().read() })
}

pub(super) fn create(account: &str, key: &Key) -> Result<()> {
    let mut target = target(account);
    let mut bytes = *key;
    let entry = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: target.as_mut_ptr(),
        CredentialBlobSize: bytes.len() as u32,
        CredentialBlob: bytes.as_mut_ptr(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        ..Default::default()
    };
    if unsafe { CredWriteW(&entry, 0) } == 0 {
        let code = std::io::Error::last_os_error()
            .raw_os_error()
            .unwrap_or_default() as u32;
        return Err(status_error(code));
    }
    Ok(())
}

pub(super) fn persist_file(temp: tempfile::NamedTempFile, path: &Path) -> Result<()> {
    let temp = temp.into_temp_path();
    let wide = |path: &Path| {
        path.as_os_str()
            .encode_wide()
            .chain([0])
            .collect::<Vec<_>>()
    };
    let original = wide(&temp);
    let destination = wide(path);
    // Clear the temporary attribute and commit the rename without replacing an
    // existing key or marker. Write-through is needed before deleting a legacy key.
    if unsafe { SetFileAttributesW(original.as_ptr(), FILE_ATTRIBUTE_NORMAL) } == 0
        || unsafe {
            MoveFileExW(
                original.as_ptr(),
                destination.as_ptr(),
                MOVEFILE_WRITE_THROUGH,
            )
        } == 0
    {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credential_key_rejects_null_result_and_invalid_blobs() {
        assert!(unsafe { copy_credential_key(ptr::null()) }.is_err());

        let mut entry = CREDENTIALW {
            CredentialBlobSize: 32,
            ..Default::default()
        };
        assert!(unsafe { copy_credential_key(&entry) }.is_err());

        let mut bytes = [0x5a; 32];
        entry.CredentialBlob = bytes.as_mut_ptr();
        entry.CredentialBlobSize = 31;
        assert!(unsafe { copy_credential_key(&entry) }.is_err());

        entry.CredentialBlobSize = 32;
        assert_eq!(unsafe { copy_credential_key(&entry) }.unwrap(), bytes);
    }

    #[test]
    fn credential_manager_uses_local_targets_and_reports_cancellation() {
        assert_eq!(
            String::from_utf16_lossy(&target("test")),
            format!("{SERVICE}/test\0")
        );
        assert!(
            status_error(ERROR_CANCELLED)
                .to_string()
                .contains("cancelled")
        );
        assert!(
            status_error(ERROR_ACCESS_DENIED)
                .to_string()
                .contains("denied")
        );
    }
}
