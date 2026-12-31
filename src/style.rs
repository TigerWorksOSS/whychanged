use std::{
    fmt::{self, Display, Formatter},
    io::{self, IsTerminal},
};

use clap::builder::styling::{AnsiColor, Style, Styles};

// ANSI cyan is the 16-color equivalent of the WhyChanged teal.
pub(crate) const INFO: Style = AnsiColor::Cyan.on_default();
pub(crate) const SUCCESS: Style = AnsiColor::Green.on_default();
pub(crate) const WARNING: Style = AnsiColor::Yellow.on_default();
pub(crate) const ERROR: Style = AnsiColor::Red.on_default();

pub(crate) const HELP: Styles = Styles::styled()
    .header(INFO.bold())
    .usage(INFO.bold())
    .literal(INFO)
    .placeholder(INFO)
    .valid(SUCCESS)
    .invalid(WARNING)
    .error(ERROR.bold());

pub(crate) fn stdout(text: impl Display, style: Style) -> impl Display {
    styled(text, style, stdout_enabled())
}

pub(crate) fn stderr(text: impl Display, style: Style) -> impl Display {
    styled(text, style, stderr_enabled())
}

pub(crate) fn stdout_enabled() -> bool {
    color_enabled(io::stdout())
}

pub(crate) fn stderr_enabled() -> bool {
    color_enabled(io::stderr())
}

pub(crate) fn styled(text: impl Display, style: Style, enabled: bool) -> impl Display {
    struct Styled<T>(T, Style);

    impl<T: Display> Display for Styled<T> {
        fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
            let Self(text, style) = self;
            write!(f, "{style}{text}{}", style.render_reset())
        }
    }

    Styled(text, if enabled { style } else { Style::new() })
}

fn color_enabled(stream: impl Terminal) -> bool {
    let term = std::env::var("TERM").ok();
    std::env::var_os("NO_COLOR").is_none()
        && term.as_deref().is_none_or(|term| {
            !matches!(term, "" | "dumb" | "unknown" | "vt100" | "vt102" | "vt220")
        })
        && (cfg!(windows) || term.is_some())
        && stream.is_terminal()
        && stream.supports_ansi()
}

// On Windows, opt in to virtual terminal processing for this stream only.
// Leave legacy consoles in plain text when the mode is unavailable.
#[cfg(windows)]
trait Terminal: IsTerminal + std::os::windows::io::AsRawHandle {
    fn supports_ansi(&self) -> bool {
        use windows_sys::Win32::System::Console::{
            ENABLE_VIRTUAL_TERMINAL_PROCESSING, GetConsoleMode, SetConsoleMode,
        };

        let handle = self.as_raw_handle();
        let mut mode = 0;
        // SAFETY: The stream owns a valid handle for this call and mode is writable.
        unsafe {
            GetConsoleMode(handle, &mut mode) != 0
                && (mode & ENABLE_VIRTUAL_TERMINAL_PROCESSING != 0
                    || SetConsoleMode(handle, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING) != 0)
        }
    }
}

#[cfg(not(windows))]
trait Terminal: IsTerminal {
    fn supports_ansi(&self) -> bool {
        true
    }
}

impl Terminal for io::Stdout {}
impl Terminal for io::Stderr {}
