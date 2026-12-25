use std::{ffi::c_void, ptr, sync::Mutex};

use super::*;

#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    fn SecKeychainGetUserInteractionAllowed(state: *mut u8) -> i32;
    fn SecKeychainSetUserInteractionAllowed(state: u8) -> i32;
    fn SecKeychainFindGenericPassword(
        keychains: *const c_void,
        service_len: u32,
        service: *const u8,
        account_len: u32,
        account: *const u8,
        password_len: *mut u32,
        password: *mut *mut c_void,
        item: *mut *const c_void,
    ) -> i32;
    fn SecKeychainAddGenericPassword(
        keychain: *const c_void,
        service_len: u32,
        service: *const u8,
        account_len: u32,
        account: *const u8,
        password_len: u32,
        password: *const u8,
        item: *mut *const c_void,
    ) -> i32;
    fn SecKeychainItemFreeContent(attributes: *const c_void, data: *mut c_void) -> i32;
}

const ITEM_NOT_FOUND: i32 = -25300;

fn status_error(status: i32) -> WhyChangedError {
    WhyChangedError::Key(match status {
        -128 => "Keychain access cancelled",
        -25293 => "Keychain access denied",
        -25308 | -25315 => "Keychain is locked or requires interaction",
        -25299 => "Keychain credential already exists",
        _ => "Keychain unavailable",
    })
}

fn without_interaction<T>(operation: impl FnOnce() -> Result<T>) -> Result<T> {
    // Security.framework's interaction switch is process-wide.
    static LOCK: Mutex<()> = Mutex::new(());
    let _lock = LOCK
        .lock()
        .map_err(|_| WhyChangedError::Key("Keychain unavailable"))?;
    let mut previous = 0;
    // These APIs use an unsigned one-byte Boolean.
    let status = unsafe { SecKeychainGetUserInteractionAllowed(&mut previous) };
    if status != 0 {
        return Err(status_error(status));
    }
    let status = unsafe { SecKeychainSetUserInteractionAllowed(0) };
    if status != 0 {
        return Err(status_error(status));
    }
    struct Restore(u8);
    impl Drop for Restore {
        fn drop(&mut self) {
            unsafe { SecKeychainSetUserInteractionAllowed(self.0) };
        }
    }
    let _restore = Restore(previous);
    operation()
}

pub(super) fn read(account: &str) -> Result<Option<Key>> {
    without_interaction(|| {
        let mut size = 0;
        let mut password = ptr::null_mut();
        let status = unsafe {
            SecKeychainFindGenericPassword(
                ptr::null(),
                SERVICE.len() as u32,
                SERVICE.as_ptr(),
                account.len() as u32,
                account.as_ptr(),
                &mut size,
                &mut password,
                ptr::null_mut(),
            )
        };
        if status == ITEM_NOT_FOUND {
            return Ok(None);
        }
        if status != 0 {
            return Err(status_error(status));
        }
        let key = if size == 32 && !password.is_null() {
            // The returned buffer remains valid until freed below.
            Some(unsafe { password.cast::<Key>().read() })
        } else {
            None
        };
        unsafe { SecKeychainItemFreeContent(ptr::null(), password) };
        key.map(Some)
            .ok_or(WhyChangedError::Key("invalid Keychain credential"))
    })
}

pub(super) fn create(account: &str, key: &Key) -> Result<()> {
    without_interaction(|| {
        let status = unsafe {
            SecKeychainAddGenericPassword(
                ptr::null(),
                SERVICE.len() as u32,
                SERVICE.as_ptr(),
                account.len() as u32,
                account.as_ptr(),
                key.len() as u32,
                key.as_ptr(),
                ptr::null_mut(),
            )
        };
        if status == 0 {
            Ok(())
        } else {
            Err(status_error(status))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keychain_noninteractive_scope_and_error_codes() {
        without_interaction(|| {
            let mut allowed = 1;
            assert_eq!(
                unsafe { SecKeychainGetUserInteractionAllowed(&mut allowed) },
                0
            );
            assert_eq!(allowed, 0);
            Ok(())
        })
        .unwrap();
        assert!(status_error(-128).to_string().contains("cancelled"));
        assert!(status_error(-25293).to_string().contains("denied"));
        assert!(
            status_error(-25308)
                .to_string()
                .contains("requires interaction")
        );
    }
}
