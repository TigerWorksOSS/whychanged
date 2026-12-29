//! Preserve console flags even when the caller already changed the default mode.
use std::{
    io,
    sync::atomic::{AtomicBool, Ordering},
};
use windows_sys::Win32::System::Console::{
    CTRL_BREAK_EVENT, CTRL_C_EVENT, GetConsoleMode, GetStdHandle, STD_INPUT_HANDLE,
    STD_OUTPUT_HANDLE, SetConsoleCtrlHandler, SetConsoleMode,
};

pub(super) static INTERRUPTED: AtomicBool = AtomicBool::new(false);

unsafe extern "system" fn interrupt(event: u32) -> i32 {
    if matches!(event, CTRL_C_EVENT | CTRL_BREAK_EVENT) {
        INTERRUPTED.store(true, Ordering::Relaxed);
        return 1;
    }
    0
}

pub(super) struct Console {
    input_handle: std::os::windows::io::RawHandle,
    output_handle: std::os::windows::io::RawHandle,
    input: u32,
    output: u32,
}
impl Console {
    pub(super) fn capture() -> io::Result<Self> {
        // SAFETY: standard handles are borrowed from the current process.
        let (input, output) = unsafe {
            (
                GetStdHandle(STD_INPUT_HANDLE),
                GetStdHandle(STD_OUTPUT_HANDLE),
            )
        };
        Self::capture_handles(input, output)
    }

    fn capture_handles(
        input_handle: std::os::windows::io::RawHandle,
        output_handle: std::os::windows::io::RawHandle,
    ) -> io::Result<Self> {
        // Read both modes before Crossterm enables raw input or VT processing.
        // SAFETY: standard handles are borrowed and both mode pointers are valid.
        let mut input = 0;
        let mut output = 0;
        INTERRUPTED.store(false, Ordering::Relaxed);
        unsafe {
            if GetConsoleMode(input_handle, &mut input) == 0
                || GetConsoleMode(output_handle, &mut output) == 0
                || SetConsoleCtrlHandler(Some(interrupt), 1) == 0
            {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(Self {
            input_handle,
            output_handle,
            input,
            output,
        })
    }
}

impl Drop for Console {
    fn drop(&mut self) {
        // SAFETY: use the same static callback and borrowed console handles.
        unsafe {
            SetConsoleMode(self.input_handle, self.input);
            SetConsoleMode(self.output_handle, self.output);
            SetConsoleCtrlHandler(Some(interrupt), 0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs::OpenOptions,
        os::windows::{io::AsRawHandle, process::CommandExt},
        process::Command,
    };
    use windows_sys::Win32::System::Console::{ENABLE_MOUSE_INPUT, ENABLE_WRAP_AT_EOL_OUTPUT};

    #[test]
    fn restores_console_modes() {
        const CHILD: &str = "WHICHANGED_TEST_CONSOLE_CHILD";
        if std::env::var_os(CHILD).is_none() {
            // CREATE_NEW_CONSOLE gives the child an isolated real console,
            // even when CI redirects the test harness's standard streams.
            let output = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "tui::windows::tests::restores_console_modes",
                    "--nocapture",
                ])
                .env(CHILD, "1")
                .creation_flags(0x10)
                .output()
                .unwrap();
            assert!(
                output.status.success()
                    && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }
        let open = |path| {
            OpenOptions::new()
                .read(true)
                .write(true)
                .open(path)
                .unwrap()
        };
        let input = open("CONIN$");
        let output = open("CONOUT$");
        let mode = |handle| {
            let mut mode = 0;
            // SAFETY: handles remain open and the mode pointer is writable.
            assert_ne!(unsafe { GetConsoleMode(handle, &mut mode) }, 0);
            mode
        };
        let (input_handle, output_handle) = (input.as_raw_handle(), output.as_raw_handle());
        let before = (mode(input_handle), mode(output_handle));
        let guard = Console::capture_handles(input_handle, output_handle).unwrap();
        // SAFETY: handles refer to the child's open input and output buffers.
        unsafe {
            assert_ne!(
                SetConsoleMode(input_handle, before.0 ^ ENABLE_MOUSE_INPUT),
                0
            );
            assert_ne!(
                SetConsoleMode(output_handle, before.1 ^ ENABLE_WRAP_AT_EOL_OUTPUT),
                0
            );
        }
        assert_ne!(mode(input_handle), before.0);
        assert_ne!(mode(output_handle), before.1);
        drop(guard);
        assert_eq!((mode(input_handle), mode(output_handle)), before);
    }
}
