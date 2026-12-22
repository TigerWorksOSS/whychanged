use std::{ffi::OsString, process::Command, time::Instant};

use crate::{
    comparison, diagnostics, privacy, project, snapshot,
    storage::{ExecutionRecord, NewExecution, Storage},
};

pub fn run_tracked(argv: Vec<OsString>) -> i32 {
    if argv.is_empty() {
        eprintln!("whychanged: expected a command after `--`");
        return 2;
    }

    let executable = &argv[0];
    let command_label = std::path::Path::new(executable)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("command")
        .to_owned();
    let mut context = match project::discover(&std::env::current_dir().unwrap_or_default()) {
        Ok(project) => match Storage::open_default() {
            Ok(storage) => {
                let command_key = privacy::command_fingerprint(&storage.key, &argv);
                let cwd_key = privacy::cwd_fingerprint(&storage.key, &project.relative_cwd);
                let state = snapshot::capture(&project, &storage.key);
                Some((storage, project, command_key, cwd_key, state))
            }
            Err(error) => {
                eprintln!(
                    "whychanged: could not open local history; running command without history: {}",
                    diagnostics::sanitize_text(&error.to_string())
                );
                None
            }
        },
        Err(error) => {
            eprintln!(
                "whychanged: {}; running command without history",
                diagnostics::sanitize_text(&error.to_string())
            );
            None
        }
    };

    let started_at = snapshot::now_epoch_seconds();
    let started = Instant::now();
    let mut command = Command::new(executable);
    command.args(&argv[1..]);
    #[cfg(unix)]
    let status = {
        use std::os::unix::process::CommandExt;
        let mut original_mask: libc::sigset_t = unsafe { std::mem::zeroed() };
        let mut blocked_mask: libc::sigset_t = unsafe { std::mem::zeroed() };
        unsafe {
            libc::sigemptyset(&mut blocked_mask);
            libc::sigaddset(&mut blocked_mask, libc::SIGINT);
            libc::sigaddset(&mut blocked_mask, libc::SIGHUP);
            libc::sigaddset(&mut blocked_mask, libc::SIGTERM);
        }
        let mask_result =
            unsafe { libc::pthread_sigmask(libc::SIG_BLOCK, &blocked_mask, &mut original_mask) };
        let blocked = mask_result == 0;
        let tty = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/tty")
            .ok();
        use std::os::fd::AsRawFd;
        let tty_fd = tty.as_ref().map_or(-1, |file| file.as_raw_fd());
        let terminal = tty_fd >= 0 && unsafe { libc::tcgetpgrp(tty_fd) == libc::getpgrp() };
        if blocked {
            let child_mask = original_mask;
            unsafe {
                command.pre_exec(move || {
                    if terminal {
                        if libc::setpgid(0, 0) != 0 {
                            return Err(std::io::Error::last_os_error());
                        }
                        let mut set: libc::sigset_t = std::mem::zeroed();
                        let mut old: libc::sigset_t = std::mem::zeroed();
                        libc::sigemptyset(&mut set);
                        libc::sigaddset(&mut set, libc::SIGTTOU);
                        let result = libc::pthread_sigmask(libc::SIG_BLOCK, &set, &mut old);
                        if result != 0 {
                            return Err(std::io::Error::from_raw_os_error(result));
                        }
                        let result = libc::tcsetpgrp(tty_fd, libc::getpgrp());
                        let error = if result != 0 {
                            Some(std::io::Error::last_os_error())
                        } else {
                            None
                        };
                        libc::pthread_sigmask(libc::SIG_SETMASK, &old, std::ptr::null_mut());
                        if let Some(error) = error {
                            return Err(error);
                        }
                    }
                    let result =
                        libc::pthread_sigmask(libc::SIG_SETMASK, &child_mask, std::ptr::null_mut());
                    if result == 0 {
                        Ok(())
                    } else {
                        Err(std::io::Error::from_raw_os_error(result))
                    }
                });
            }
        } else {
            return 1;
        }
        // Give the tracked command its own process group so interrupts reach
        // grandchildren as well as the immediate shell/script process.
        if !terminal {
            command.process_group(0);
        }
        let spawn_result = command.spawn();
        if terminal && spawn_result.is_err() {
            unsafe {
                let mut set: libc::sigset_t = std::mem::zeroed();
                let mut old: libc::sigset_t = std::mem::zeroed();
                libc::sigemptyset(&mut set);
                libc::sigaddset(&mut set, libc::SIGTTOU);
                libc::pthread_sigmask(libc::SIG_BLOCK, &set, &mut old);
                libc::tcsetpgrp(tty_fd, libc::getpgrp());
                libc::pthread_sigmask(libc::SIG_SETMASK, &old, std::ptr::null_mut());
            }
        }
        let status = spawn_result.and_then(|child| {
            let mut terminal_owned = terminal;
            let signal_guard = ParentSignalGuard::install(child.id()).ok();
            #[cfg(all(unix, debug_assertions))]
            if signal_guard.is_some() {
                if let Some(path) = std::env::var_os("WHICHANGED_TEST_SIGNAL_READY") {
                    let _ = std::fs::File::create_new(path);
                }
            }
            if blocked {
                unsafe {
                    libc::pthread_sigmask(libc::SIG_SETMASK, &original_mask, std::ptr::null_mut());
                }
            }
            let _signal_guard = signal_guard;
            use std::os::unix::process::ExitStatusExt;
            let result = loop {
                let mut raw = 0;
                let waited = unsafe {
                    libc::waitpid(
                        child.id() as libc::pid_t,
                        &mut raw,
                        libc::WUNTRACED | libc::WNOHANG,
                    )
                };
                if waited == 0 {
                    if tty_fd >= 0
                        && !terminal_owned
                        && unsafe { libc::tcgetpgrp(tty_fd) == libc::getpgrp() }
                    {
                        unsafe {
                            let mut set: libc::sigset_t = std::mem::zeroed();
                            let mut old: libc::sigset_t = std::mem::zeroed();
                            libc::sigemptyset(&mut set);
                            libc::sigaddset(&mut set, libc::SIGTTOU);
                            libc::pthread_sigmask(libc::SIG_BLOCK, &set, &mut old);
                            terminal_owned =
                                libc::tcsetpgrp(tty_fd, child.id() as libc::pid_t) == 0;
                            libc::pthread_sigmask(libc::SIG_SETMASK, &old, std::ptr::null_mut());
                        }
                    }
                    std::thread::sleep(std::time::Duration::from_millis(10));
                    continue;
                }
                if waited < 0 {
                    let error = std::io::Error::last_os_error();
                    if error.kind() == std::io::ErrorKind::Interrupted {
                        continue;
                    }
                    break Err(error);
                }
                if libc::WIFSTOPPED(raw) {
                    // Let the invoking shell observe and manage the wrapper as a job.
                    unsafe {
                        libc::raise(libc::SIGSTOP);
                    }
                    terminal_owned = false;
                    if tty_fd >= 0 {
                        unsafe {
                            let mut set: libc::sigset_t = std::mem::zeroed();
                            let mut old: libc::sigset_t = std::mem::zeroed();
                            libc::sigemptyset(&mut set);
                            libc::sigaddset(&mut set, libc::SIGTTOU);
                            libc::pthread_sigmask(libc::SIG_BLOCK, &set, &mut old);
                            if libc::tcgetpgrp(tty_fd) == libc::getpgrp() {
                                terminal_owned =
                                    libc::tcsetpgrp(tty_fd, child.id() as libc::pid_t) == 0;
                            }
                            libc::pthread_sigmask(libc::SIG_SETMASK, &old, std::ptr::null_mut());
                        }
                    }
                    unsafe {
                        libc::kill(-(child.id() as libc::pid_t), libc::SIGCONT);
                    }
                    continue;
                }
                break Ok(std::process::ExitStatus::from_raw(raw));
            };
            if terminal_owned {
                unsafe {
                    let mut set: libc::sigset_t = std::mem::zeroed();
                    let mut old: libc::sigset_t = std::mem::zeroed();
                    libc::sigemptyset(&mut set);
                    libc::sigaddset(&mut set, libc::SIGTTOU);
                    libc::pthread_sigmask(libc::SIG_BLOCK, &set, &mut old);
                    if libc::tcgetpgrp(tty_fd) == child.id() as libc::pid_t {
                        libc::tcsetpgrp(tty_fd, libc::getpgrp());
                    }
                    libc::pthread_sigmask(libc::SIG_SETMASK, &old, std::ptr::null_mut());
                }
            }
            result
        });
        if blocked {
            unsafe {
                libc::pthread_sigmask(libc::SIG_SETMASK, &original_mask, std::ptr::null_mut());
            }
        }
        status
    };
    #[cfg(not(unix))]
    let status = command.spawn().and_then(|mut child| child.wait());
    let duration_ms = started.elapsed().as_millis().min(u64::MAX as u128) as u64;
    let exit_code = match status {
        Ok(status) => status.code().or({
            #[cfg(unix)]
            {
                use std::os::unix::process::ExitStatusExt;
                status.signal().map(|signal| 128 + signal)
            }
            #[cfg(not(unix))]
            {
                None
            }
        }),
        Err(error) => {
            eprintln!(
                "whychanged: could not start {}: {}",
                diagnostics::shorten(&command_label, 80),
                diagnostics::sanitize_text(&error.to_string())
            );
            Some(127)
        }
    };
    let exit_code = exit_code.unwrap_or(1);

    if let Some((mut storage, project, command_key, cwd_key, state)) = context.take() {
        match storage.save_execution(
            &project,
            NewExecution {
                command_key: &command_key,
                command_label: &command_label,
                cwd_key: &cwd_key,
                state: &state,
                duration_ms,
                exit_code: Some(exit_code),
                started_at,
            },
        ) {
            Ok(id) if exit_code != 0 => {
                let failed = ExecutionRecord {
                    id,
                    snapshot_id: 0,
                    command_key,
                    command_label,
                    cwd_key,
                    started_at,
                    duration_ms,
                    exit_code: Some(exit_code),
                };
                match storage.baseline_for(&failed, &project.id) {
                    Ok(Some(baseline)) => {
                        println!("\nWhyChanged\n");
                        println!(
                            "Command: {}",
                            diagnostics::shorten(&failed.command_label, 80)
                        );
                        println!(
                            "Last successful run: {} ({})",
                            diagnostics::format_time(baseline.execution.started_at),
                            diagnostics::format_age(
                                baseline.execution.started_at,
                                snapshot::now_epoch_seconds()
                            ),
                        );
                        println!("Latest run: failed (exit {exit_code})\n");
                        diagnostics::print_changes(&comparison::compare(
                            &baseline.snapshot.state,
                            &state,
                        ));
                        diagnostics::print_git_coverage_warning(
                            comparison::git_content_coverage_incomplete(
                                &baseline.snapshot.state,
                                &state,
                            ),
                        );
                    }
                    Ok(None) => {
                        eprintln!(
                            "whychanged: this command has no successful baseline in this project directory"
                        );
                    }
                    Err(error) => eprintln!(
                        "whychanged: command ran, but its baseline could not be read: {}",
                        diagnostics::sanitize_text(&error.to_string())
                    ),
                }
            }
            Ok(_) => {}
            Err(error) => eprintln!(
                "whychanged: command ran, but its result could not be stored: {}",
                diagnostics::sanitize_text(&error.to_string())
            ),
        }
    }
    exit_code
}

#[cfg(unix)]
struct ParentSignalGuard {
    old_interrupt: libc::sigaction,
    old_terminate: libc::sigaction,
    old_hangup: libc::sigaction,
}

#[cfg(unix)]
static TRACKED_CHILD_PID: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

#[cfg(unix)]
extern "C" fn forward_signal_to_child(signal: libc::c_int) {
    let child_pid = TRACKED_CHILD_PID.load(std::sync::atomic::Ordering::Relaxed);
    if child_pid > 0 {
        unsafe {
            libc::kill(-child_pid, signal);
        }
    }
}

#[cfg(unix)]
impl ParentSignalGuard {
    fn install(child_pid: u32) -> std::io::Result<Self> {
        TRACKED_CHILD_PID.store(child_pid as i32, std::sync::atomic::Ordering::Relaxed);
        let mut forward: libc::sigaction = unsafe { std::mem::zeroed() };
        forward.sa_sigaction = forward_signal_to_child as *const () as usize;
        forward.sa_flags = 0;
        unsafe {
            libc::sigemptyset(&mut forward.sa_mask);
        }

        let mut old_interrupt: libc::sigaction = unsafe { std::mem::zeroed() };
        if unsafe { libc::sigaction(libc::SIGINT, &forward, &mut old_interrupt) } != 0 {
            TRACKED_CHILD_PID.store(0, std::sync::atomic::Ordering::Relaxed);
            return Err(std::io::Error::last_os_error());
        }
        let mut old_terminate: libc::sigaction = unsafe { std::mem::zeroed() };
        if unsafe { libc::sigaction(libc::SIGTERM, &forward, &mut old_terminate) } != 0 {
            let error = std::io::Error::last_os_error();
            unsafe {
                libc::sigaction(libc::SIGINT, &old_interrupt, std::ptr::null_mut());
            }
            TRACKED_CHILD_PID.store(0, std::sync::atomic::Ordering::Relaxed);
            return Err(error);
        }
        let mut old_hangup: libc::sigaction = unsafe { std::mem::zeroed() };
        if unsafe { libc::sigaction(libc::SIGHUP, &forward, &mut old_hangup) } != 0 {
            let error = std::io::Error::last_os_error();
            unsafe {
                libc::sigaction(libc::SIGINT, &old_interrupt, std::ptr::null_mut());
                libc::sigaction(libc::SIGTERM, &old_terminate, std::ptr::null_mut());
            }
            TRACKED_CHILD_PID.store(0, std::sync::atomic::Ordering::Relaxed);
            return Err(error);
        }
        Ok(Self {
            old_interrupt,
            old_terminate,
            old_hangup,
        })
    }
}

#[cfg(unix)]
impl Drop for ParentSignalGuard {
    fn drop(&mut self) {
        TRACKED_CHILD_PID.store(0, std::sync::atomic::Ordering::Relaxed);
        unsafe {
            libc::sigaction(libc::SIGINT, &self.old_interrupt, std::ptr::null_mut());
            libc::sigaction(libc::SIGTERM, &self.old_terminate, std::ptr::null_mut());
            libc::sigaction(libc::SIGHUP, &self.old_hangup, std::ptr::null_mut());
        }
    }
}
