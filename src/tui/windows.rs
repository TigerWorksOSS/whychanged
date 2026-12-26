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
    input: u32,
    output: u32,
}
impl Console {
    pub(super) fn capture() -> io::Result<Self> {
        // Read both modes before Crossterm enables raw input or VT processing.
        // SAFETY: standard handles are borrowed and both mode pointers are valid.
        let mut input = 0;
        let mut output = 0;
        INTERRUPTED.store(false, Ordering::Relaxed);
        unsafe {
            if GetConsoleMode(GetStdHandle(STD_INPUT_HANDLE), &mut input) == 0
                || GetConsoleMode(GetStdHandle(STD_OUTPUT_HANDLE), &mut output) == 0
                || SetConsoleCtrlHandler(Some(interrupt), 1) == 0
            {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(Self { input, output })
    }
}

impl Drop for Console {
    fn drop(&mut self) {
        // SAFETY: use the same static callback and borrowed console handles.
        unsafe {
            SetConsoleMode(GetStdHandle(STD_INPUT_HANDLE), self.input);
            SetConsoleMode(GetStdHandle(STD_OUTPUT_HANDLE), self.output);
            SetConsoleCtrlHandler(Some(interrupt), 0);
        }
    }
}
