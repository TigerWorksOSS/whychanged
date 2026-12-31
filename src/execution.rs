use std::{ffi::OsString, process::Command, time::Instant};

use crate::{
    comparison, diagnostics, privacy, project, snapshot,
    storage::{ExecutionRecord, NewExecution, Storage},
    style::{self, ERROR, INFO, WARNING},
};

pub fn run_tracked(argv: Vec<OsString>) -> i32 {
    if argv.is_empty() {
        eprintln!(
            "{} expected a command after `--`",
            style::stderr("whychanged:", ERROR)
        );
        return 2;
    }

    #[cfg(unix)]
    let original_mask = {
        let mut original: libc::sigset_t = unsafe { std::mem::zeroed() };
        let mut blocked: libc::sigset_t = unsafe { std::mem::zeroed() };
        unsafe {
            libc::sigemptyset(&mut blocked);
            libc::sigaddset(&mut blocked, libc::SIGINT);
            libc::sigaddset(&mut blocked, libc::SIGHUP);
            libc::sigaddset(&mut blocked, libc::SIGTERM);
        }
        let result = unsafe { libc::pthread_sigmask(libc::SIG_BLOCK, &blocked, &mut original) };
        if result != 0 {
            return 1;
        }
        original
    };

    let executable = &argv[0];
    let command_label = std::path::Path::new(executable)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("command")
        .to_owned();
    let mut context = match project::discover(&std::env::current_dir().unwrap_or_default()) {
        Ok(project) => match Storage::open_default().and_then(|storage| {
            let generation = storage.capture_generation(&project)?;
            Ok((storage, generation))
        }) {
            Ok((storage, generation)) => {
                let command_key = privacy::command_fingerprint(storage.key(), &argv);
                let cwd_key = privacy::cwd_fingerprint(storage.key(), &project.relative_cwd);
                #[cfg(unix)]
                let state = snapshot::capture_with_probe_signal_mask(
                    &project,
                    storage.key(),
                    original_mask,
                );
                #[cfg(not(unix))]
                let state = snapshot::capture(&project, storage.key());
                Some((storage, project, command_key, cwd_key, state, generation))
            }
            Err(error @ crate::WhyChangedError::Key(_)) => {
                if let Ok(data_dir) = crate::platform::data_dir() {
                    let _ = crate::recording_status::record_key_failure(&data_dir, &error);
                }
                eprintln!(
                    "{} capture not recorded: {error}",
                    style::stderr("whychanged:", WARNING)
                );
                None
            }
            Err(error) => {
                if let Ok(data_dir) = crate::platform::data_dir() {
                    let _ = crate::recording_status::record_failure(&data_dir);
                }
                eprintln!(
                    "{} could not open local history; running command without history: {}",
                    style::stderr("whychanged:", WARNING),
                    diagnostics::sanitize_text(&error.to_string())
                );
                None
            }
        },
        Err(error) => {
            if let Ok(data_dir) = crate::platform::data_dir() {
                let _ = crate::recording_status::record_failure(&data_dir);
            }
            eprintln!(
                "{} {}; running command without history",
                style::stderr("whychanged:", WARNING),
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
        let tty = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/tty")
            .ok();
        use std::os::fd::AsRawFd;
        let tty_fd = tty.as_ref().map_or(-1, |file| file.as_raw_fd());
        let has_tty = tty_fd >= 0;
        let child_mask = original_mask;
        unsafe {
            command.pre_exec(move || {
                let result =
                    libc::pthread_sigmask(libc::SIG_SETMASK, &child_mask, std::ptr::null_mut());
                if result == 0 {
                    Ok(())
                } else {
                    Err(std::io::Error::from_raw_os_error(result))
                }
            });
        }
        // Keep terminal-backed runs in the shell's job group. This preserves
        // access for pipeline siblings and lets the shell manage the whole job.
        // Without a controlling terminal, isolate the child group so forwarded
        // signals also reach its descendants.
        if !has_tty {
            command.process_group(0);
        }
        let spawn_result = command.spawn();
        let status = spawn_result.and_then(|mut child| {
            let signal_guard = match ParentSignalGuard::install(child.id(), !has_tty, has_tty) {
                Ok(guard) => guard,
                Err(error) => {
                    unsafe {
                        let target = if has_tty {
                            child.id() as libc::pid_t
                        } else {
                            -(child.id() as libc::pid_t)
                        };
                        libc::kill(target, libc::SIGKILL);
                    }
                    let _ = child.wait();
                    return Err(error);
                }
            };
            #[cfg(debug_assertions)]
            {
                if let Some(path) = std::env::var_os("WHICHANGED_TEST_SIGNAL_READY") {
                    let _ = std::fs::File::create_new(path);
                }
            }
            unsafe {
                libc::pthread_sigmask(libc::SIG_SETMASK, &original_mask, std::ptr::null_mut());
            }
            let _signal_guard = signal_guard;
            #[cfg(debug_assertions)]
            let mut signal_forward_hold =
                std::env::var_os("WHICHANGED_TEST_SIGNAL_HOLD").map(std::path::PathBuf::from);
            #[cfg(debug_assertions)]
            let mut signal_forward_captured =
                std::env::var_os("WHICHANGED_TEST_SIGNAL_CAPTURED").map(std::path::PathBuf::from);
            use std::os::unix::process::ExitStatusExt;
            loop {
                #[cfg(debug_assertions)]
                if let Some(path) = signal_forward_hold.take() {
                    while !path.exists() {
                        if PENDING_WRAPPER_SIGNALS.load(std::sync::atomic::Ordering::Relaxed) != 0
                            && let Some(captured_path) = signal_forward_captured.take()
                        {
                            let _ = std::fs::write(captured_path, b"captured");
                        }
                        std::thread::sleep(std::time::Duration::from_millis(1));
                    }
                }
                if has_tty {
                    forward_pending_wrapper_signals(child.id() as libc::pid_t);
                }
                let mut raw = 0;
                let options = libc::WUNTRACED | if has_tty { libc::WNOHANG } else { 0 };
                let waited = unsafe { libc::waitpid(child.id() as libc::pid_t, &mut raw, options) };
                if waited == 0 {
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
                    // Let the invoking shell observe and manage the wrapper as
                    // a job. In a terminal-backed run, the shell resumes the
                    // shared job group; otherwise resume the isolated child.
                    unsafe {
                        libc::raise(libc::SIGSTOP);
                    }
                    if !has_tty {
                        unsafe {
                            libc::kill(-(child.id() as libc::pid_t), libc::SIGCONT);
                        }
                    }
                    continue;
                }
                break Ok(std::process::ExitStatus::from_raw(raw));
            }
        });
        unsafe {
            libc::pthread_sigmask(libc::SIG_SETMASK, &original_mask, std::ptr::null_mut());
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
                "{} could not start {}: {}",
                style::stderr("whychanged:", ERROR),
                diagnostics::shorten(&command_label, 80),
                diagnostics::sanitize_text(&error.to_string())
            );
            #[cfg(unix)]
            {
                Some(if error.kind() == std::io::ErrorKind::PermissionDenied {
                    126
                } else {
                    127
                })
            }
            #[cfg(not(unix))]
            {
                Some(127)
            }
        }
    };
    let exit_code = exit_code.unwrap_or(1);

    if let Some((mut storage, project, command_key, cwd_key, state, generation)) = context.take() {
        let execution = NewExecution {
            command_key: &command_key,
            command_label: &command_label,
            cwd_key: &cwd_key,
            state: &state,
            duration_ms,
            exit_code: Some(exit_code),
            started_at,
        };
        #[cfg(all(debug_assertions, feature = "test-key-store"))]
        let save_result = if std::env::var_os("WHICHANGED_TEST_SAVE_FAILURE").is_some() {
            Err(crate::WhyChangedError::Message(
                "injected test save failure".into(),
            ))
        } else {
            storage.save_captured_execution(&project, execution, None, generation)
        };
        #[cfg(not(all(debug_assertions, feature = "test-key-store")))]
        let save_result = storage.save_captured_execution(&project, execution, None, generation);

        match save_result {
            Ok(id) if exit_code != 0 => {
                if let Ok(data_dir) = storage.data_dir().canonicalize() {
                    let _ = crate::recording_status::record_success(&data_dir);
                }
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
                        println!("\n{}\n", style::stdout("WhyChanged", INFO.bold()));
                        println!(
                            "Command: {}",
                            diagnostics::shorten(&failed.command_label, 80)
                        );
                        println!(
                            "Last successful run #{}: {} ({})",
                            baseline.execution.id,
                            diagnostics::format_time(baseline.execution.started_at),
                            diagnostics::format_age(
                                baseline.execution.started_at,
                                snapshot::now_epoch_seconds()
                            ),
                        );
                        println!(
                            "Latest run: {} (exit {exit_code}) [run #{id}]\n",
                            style::stdout("failed", ERROR)
                        );
                        diagnostics::print_changes(&comparison::compare(
                            &baseline.snapshot.state,
                            &state,
                        ));
                        diagnostics::print_environment_format_warning(
                            comparison::environment_fingerprint_formats_differ(
                                &baseline.snapshot.state,
                                &state,
                            ),
                        );
                        diagnostics::print_git_coverage_warning(
                            comparison::git_content_coverage_incomplete(
                                &baseline.snapshot.state,
                                &state,
                            ),
                        );
                    }
                    Ok(None) => {
                        eprintln!(
                            "{} this command has no successful baseline in this project directory",
                            style::stderr("whychanged:", WARNING)
                        );
                    }
                    Err(error) => eprintln!(
                        "{} command ran, but its baseline could not be read: {}",
                        style::stderr("whychanged:", WARNING),
                        diagnostics::sanitize_text(&error.to_string())
                    ),
                }
            }
            Ok(_) => {
                if let Ok(data_dir) = storage.data_dir().canonicalize() {
                    let _ = crate::recording_status::record_success(&data_dir);
                }
            }
            Err(error) => {
                let _ = crate::recording_status::record_failure(storage.data_dir());
                eprintln!(
                    "{} command ran, but its result could not be stored: {}",
                    style::stderr("whychanged:", WARNING),
                    diagnostics::sanitize_text(&error.to_string())
                );
            }
        }
    }
    exit_code
}

#[cfg(unix)]
struct ParentSignalGuard {
    old_actions: Vec<(libc::c_int, libc::sigaction)>,
}

#[cfg(unix)]
static TRACKED_CHILD_PID: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);
#[cfg(unix)]
static FORWARD_SIGNALS_TO_CHILD_GROUP: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
#[cfg(unix)]
static PENDING_WRAPPER_SIGNALS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);
#[cfg(all(unix, target_vendor = "apple"))]
static WRAPPER_SESSION_ID: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

#[cfg(unix)]
extern "C" fn forward_signal_to_child(
    signal: libc::c_int,
    info: *mut libc::siginfo_t,
    _context: *mut libc::c_void,
) {
    let child_pid = TRACKED_CHILD_PID.load(std::sync::atomic::Ordering::Relaxed);
    if child_pid > 0 {
        let forward_group =
            FORWARD_SIGNALS_TO_CHILD_GROUP.load(std::sync::atomic::Ordering::Relaxed);
        let is_process_directed = if info.is_null() {
            false
        } else {
            #[cfg(target_vendor = "apple")]
            {
                let sender_pid = unsafe { (*info).si_pid() };
                if sender_pid <= 0 {
                    false
                } else if signal == libc::SIGINT {
                    // Darwin can report a nonzero si_pid for a terminal-generated
                    // signal. Capture the sender's session here, while its PID is
                    // still queryable, rather than delaying the lookup until the
                    // wait loop processes the pending signal.
                    let sender_session = unsafe { libc::getsid(sender_pid) };
                    let wrapper_session =
                        WRAPPER_SESSION_ID.load(std::sync::atomic::Ordering::Relaxed);
                    sender_session > 0 && sender_session == wrapper_session
                } else {
                    true
                }
            }
            #[cfg(not(target_vendor = "apple"))]
            {
                unsafe { (*info).si_code <= 0 }
            }
        };
        if forward_group {
            unsafe {
                libc::kill(-child_pid, signal);
            }
        } else if is_process_directed {
            if matches!(signal, libc::SIGTSTP | libc::SIGTTIN | libc::SIGTTOU) {
                let mut default_action: libc::sigaction = unsafe { std::mem::zeroed() };
                default_action.sa_sigaction = libc::SIG_DFL;
                unsafe {
                    libc::sigemptyset(&mut default_action.sa_mask);
                    libc::sigaction(signal, &default_action, std::ptr::null_mut());
                    libc::raise(signal);
                }
                return;
            }
            // The child shares the shell's job group when a tty is present.
            // Kernel-generated tty signals already reach it; forward only
            // process-directed signals sent to the wrapper itself. Defer this
            // work until the wait loop can find the child's descendants.
            let bit = match signal {
                libc::SIGINT => 1,
                libc::SIGTERM => 2,
                libc::SIGHUP => 4,
                _ => 0,
            };
            PENDING_WRAPPER_SIGNALS.fetch_or(bit, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

#[cfg(unix)]
fn forward_pending_wrapper_signals(child_pid: libc::pid_t) {
    let pending = PENDING_WRAPPER_SIGNALS.swap(0, std::sync::atomic::Ordering::Relaxed);
    for (signal, bit) in [(libc::SIGINT, 1), (libc::SIGTERM, 2), (libc::SIGHUP, 4)] {
        if pending & bit != 0 {
            forward_signal_to_process_tree(child_pid, signal);
        }
    }
}

#[cfg(unix)]
fn forward_signal_to_process_tree(root_pid: libc::pid_t, signal: libc::c_int) {
    let mut signal_process = |pid, signal| {
        let result = unsafe { libc::kill(pid, signal) };
        if result == 0 {
            Ok(())
        } else {
            let error = std::io::Error::last_os_error();
            if error.raw_os_error() == Some(libc::ESRCH) {
                Ok(())
            } else {
                Err(error)
            }
        }
    };
    if let Err(error) = forward_signal_to_process_tree_with(
        root_pid,
        signal,
        &mut process_snapshot,
        &mut signal_process,
    ) {
        eprintln!(
            "{} could not forward a signal to every tracked descendant: {}",
            style::stderr("whychanged:", WARNING),
            diagnostics::sanitize_text(&error.to_string())
        );
    }
}

#[cfg(unix)]
fn process_snapshot() -> std::io::Result<Vec<(libc::pid_t, libc::pid_t)>> {
    let output = Command::new("/bin/ps")
        .args(["-A", "-o", "pid=", "-o", "ppid="])
        .output()?;
    if !output.status.success() {
        return Err(std::io::Error::other(format!(
            "/bin/ps exited with {}",
            output.status
        )));
    }

    let mut processes = Vec::new();
    for line in output.stdout.split(|byte| *byte == b'\n') {
        let mut columns = line
            .split(|byte| byte.is_ascii_whitespace())
            .filter(|column| !column.is_empty());
        let (Some(pid), Some(parent_pid)) = (columns.next(), columns.next()) else {
            continue;
        };
        let (Ok(pid), Ok(parent_pid)) = (
            std::str::from_utf8(pid)
                .unwrap_or_default()
                .parse::<libc::pid_t>(),
            std::str::from_utf8(parent_pid)
                .unwrap_or_default()
                .parse::<libc::pid_t>(),
        ) else {
            continue;
        };
        processes.push((pid, parent_pid));
    }
    Ok(processes)
}

#[cfg(unix)]
fn forward_signal_to_process_tree_with(
    root_pid: libc::pid_t,
    signal: libc::c_int,
    snapshot: &mut impl FnMut() -> std::io::Result<Vec<(libc::pid_t, libc::pid_t)>>,
    send_signal: &mut impl FnMut(libc::pid_t, libc::c_int) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let mut signaled = std::collections::HashSet::new();
    let before_root = signal_new_descendants(
        root_pid,
        signal,
        &mut signaled,
        snapshot,
        send_signal,
        3,
        None,
    );

    // Signal the root immediately after one descendant snapshot so its handler
    // can run before already-signaled children exit. Then scan again to catch
    // descendants created by that handler while the root is still alive.
    let root_result = send_signal(root_pid, signal);
    let after_root = signal_new_descendants(
        root_pid,
        signal,
        &mut signaled,
        snapshot,
        send_signal,
        8,
        Some(2),
    );

    before_root.and(root_result).and(after_root)
}

#[cfg(unix)]
fn signal_new_descendants(
    root_pid: libc::pid_t,
    signal: libc::c_int,
    signaled: &mut std::collections::HashSet<libc::pid_t>,
    snapshot: &mut impl FnMut() -> std::io::Result<Vec<(libc::pid_t, libc::pid_t)>>,
    send_signal: &mut impl FnMut(libc::pid_t, libc::c_int) -> std::io::Result<()>,
    max_snapshots: usize,
    required_stable_snapshots: Option<usize>,
) -> std::io::Result<()> {
    let mut stable_snapshots = 0;
    let mut first_signal_error = None;
    let mut last_snapshot_error = None;

    for _ in 0..max_snapshots {
        let processes = match snapshot() {
            Ok(processes) => {
                last_snapshot_error = None;
                processes
            }
            Err(error) => {
                stable_snapshots = 0;
                last_snapshot_error = Some(error);
                std::thread::sleep(std::time::Duration::from_millis(2));
                continue;
            }
        };

        let new_descendants = new_descendants(root_pid, processes, signaled);
        if new_descendants.is_empty() {
            stable_snapshots += 1;
            if required_stable_snapshots.is_some_and(|required| stable_snapshots >= required) {
                return match first_signal_error {
                    Some(error) => Err(error),
                    None => Ok(()),
                };
            }
        } else {
            stable_snapshots = 0;
            for (pid, _) in new_descendants {
                signaled.insert(pid);
                if let Err(error) = send_signal(pid, signal)
                    && first_signal_error.is_none()
                {
                    first_signal_error = Some(error);
                }
            }
        }
        if required_stable_snapshots.is_none() {
            return match first_signal_error {
                Some(error) => Err(error),
                None => Ok(()),
            };
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }

    match last_snapshot_error.or(first_signal_error) {
        Some(error) => Err(error),
        None => Err(std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            "tracked process tree kept changing while forwarding a signal",
        )),
    }
}

#[cfg(unix)]
fn new_descendants(
    root_pid: libc::pid_t,
    processes: Vec<(libc::pid_t, libc::pid_t)>,
    signaled: &std::collections::HashSet<libc::pid_t>,
) -> Vec<(libc::pid_t, usize)> {
    let mut children_by_parent: std::collections::HashMap<libc::pid_t, Vec<libc::pid_t>> =
        std::collections::HashMap::new();
    for (pid, parent_pid) in processes {
        children_by_parent.entry(parent_pid).or_default().push(pid);
    }

    let mut descendants = Vec::new();
    let mut visited = std::collections::HashSet::new();
    let mut pending = vec![(root_pid, 0usize)];
    while let Some((parent_pid, depth)) = pending.pop() {
        if let Some(children) = children_by_parent.remove(&parent_pid) {
            for child_pid in children {
                if child_pid != root_pid && visited.insert(child_pid) {
                    descendants.push((child_pid, depth + 1));
                    pending.push((child_pid, depth + 1));
                }
            }
        }
    }

    let mut new_descendants: Vec<_> = descendants
        .into_iter()
        .filter(|(pid, _)| !signaled.contains(pid))
        .collect();
    new_descendants.sort_by_key(|entry| std::cmp::Reverse(entry.1));
    new_descendants
}

#[cfg(unix)]
impl ParentSignalGuard {
    fn install(
        child_pid: u32,
        forward_group: bool,
        handle_job_control: bool,
    ) -> std::io::Result<Self> {
        PENDING_WRAPPER_SIGNALS.store(0, std::sync::atomic::Ordering::Relaxed);
        #[cfg(target_vendor = "apple")]
        {
            let wrapper_session = unsafe { libc::getsid(0) };
            if wrapper_session <= 0 {
                return Err(std::io::Error::last_os_error());
            }
            WRAPPER_SESSION_ID.store(wrapper_session, std::sync::atomic::Ordering::Relaxed);
        }
        TRACKED_CHILD_PID.store(child_pid as i32, std::sync::atomic::Ordering::Relaxed);
        FORWARD_SIGNALS_TO_CHILD_GROUP.store(forward_group, std::sync::atomic::Ordering::Relaxed);
        let mut forward: libc::sigaction = unsafe { std::mem::zeroed() };
        forward.sa_sigaction = forward_signal_to_child as *const () as usize;
        forward.sa_flags = libc::SA_SIGINFO;
        unsafe {
            libc::sigemptyset(&mut forward.sa_mask);
        }

        let mut signals = vec![libc::SIGINT, libc::SIGTERM, libc::SIGHUP];
        if handle_job_control {
            signals.extend([libc::SIGTSTP, libc::SIGTTIN, libc::SIGTTOU]);
        }
        let mut old_actions = Vec::with_capacity(signals.len());
        for signal in signals {
            let mut old_action: libc::sigaction = unsafe { std::mem::zeroed() };
            if unsafe { libc::sigaction(signal, &forward, &mut old_action) } != 0 {
                let error = std::io::Error::last_os_error();
                unsafe {
                    for (installed_signal, installed_action) in old_actions.iter().rev() {
                        libc::sigaction(*installed_signal, installed_action, std::ptr::null_mut());
                    }
                }
                TRACKED_CHILD_PID.store(0, std::sync::atomic::Ordering::Relaxed);
                FORWARD_SIGNALS_TO_CHILD_GROUP.store(false, std::sync::atomic::Ordering::Relaxed);
                #[cfg(target_vendor = "apple")]
                WRAPPER_SESSION_ID.store(0, std::sync::atomic::Ordering::Relaxed);
                return Err(error);
            }
            old_actions.push((signal, old_action));
        }
        Ok(Self { old_actions })
    }
}

#[cfg(unix)]
impl Drop for ParentSignalGuard {
    fn drop(&mut self) {
        TRACKED_CHILD_PID.store(0, std::sync::atomic::Ordering::Relaxed);
        FORWARD_SIGNALS_TO_CHILD_GROUP.store(false, std::sync::atomic::Ordering::Relaxed);
        PENDING_WRAPPER_SIGNALS.store(0, std::sync::atomic::Ordering::Relaxed);
        #[cfg(target_vendor = "apple")]
        WRAPPER_SESSION_ID.store(0, std::sync::atomic::Ordering::Relaxed);
        unsafe {
            for (signal, old_action) in self.old_actions.iter().rev() {
                libc::sigaction(*signal, old_action, std::ptr::null_mut());
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::forward_signal_to_process_tree_with;
    use std::{collections::VecDeque, io};

    #[test]
    fn forwards_descendants_found_in_later_snapshots_before_and_after_root() {
        let root_pid = 100;
        let first_child = 101;
        let later_grandchild = 102;
        let signal_handler_child = 103;
        let stable_tree = vec![
            (root_pid, 1),
            (first_child, root_pid),
            (later_grandchild, first_child),
        ];
        let mut snapshots = VecDeque::from([
            vec![(root_pid, 1), (first_child, root_pid)],
            stable_tree.clone(),
            {
                let mut tree = stable_tree.clone();
                tree.push((signal_handler_child, root_pid));
                tree
            },
            {
                let mut tree = stable_tree.clone();
                tree.push((signal_handler_child, root_pid));
                tree
            },
            {
                let mut tree = stable_tree.clone();
                tree.push((signal_handler_child, root_pid));
                tree
            },
            {
                let mut tree = stable_tree.clone();
                tree.push((signal_handler_child, root_pid));
                tree
            },
        ]);
        let mut sent = Vec::new();
        let mut snapshot = || Ok(snapshots.pop_front().unwrap_or_else(|| stable_tree.clone()));
        let mut send_signal = |pid, signal| {
            sent.push((pid, signal));
            Ok(())
        };

        forward_signal_to_process_tree_with(
            root_pid,
            libc::SIGTERM,
            &mut snapshot,
            &mut send_signal,
        )
        .unwrap();

        assert_eq!(
            sent,
            [
                (first_child, libc::SIGTERM),
                (root_pid, libc::SIGTERM),
                (later_grandchild, libc::SIGTERM),
                (signal_handler_child, libc::SIGTERM),
            ]
        );
    }

    #[test]
    fn still_signals_root_when_process_discovery_fails() {
        let root_pid = 200;
        let mut sent = Vec::new();
        let mut snapshot = || {
            Err(io::Error::new(
                io::ErrorKind::NotFound,
                "simulated process snapshot failure",
            ))
        };
        let mut send_signal = |pid, signal| {
            sent.push((pid, signal));
            Ok(())
        };

        assert!(
            forward_signal_to_process_tree_with(
                root_pid,
                libc::SIGTERM,
                &mut snapshot,
                &mut send_signal,
            )
            .is_err()
        );
        assert_eq!(sent, [(root_pid, libc::SIGTERM)]);
    }
}
